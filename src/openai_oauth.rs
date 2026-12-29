//! OpenAI / ChatGPT OAuth 2.1 sign-in (`3a`) using PKCE S256 or Device Code flow.
//!
//! Reuses Kestrel's hardened OAuth 2.1 primitives in [`crate::mcp::oauth`] and stores token
//! bundles in the OS credential store (with owner-only file fallback), automatically refreshing
//! expiring access tokens before API requests.

use crate::credentials::{self, SavedKey};
use crate::llm::transport::{DefaultHttpTransport, HttpTransport};
use crate::mcp::oauth::{
    build_authorization_url, generate_pkce_s256, generate_state, now_epoch_secs, open_browser,
    refresh_access_token, wait_for_loopback_callback, OAuthTokenBundle, DEFAULT_CALLBACK_TIMEOUT,
};
use anyhow::{bail, Context, Result};
use serde_json::Value;
use std::net::TcpListener;
use std::time::Duration;

/// Credential-store account name for OpenAI / ChatGPT OAuth token bundles.
pub(crate) const OPENAI_OAUTH_ACCOUNT: &str = "openai-oauth";

/// Default OpenAI OAuth 2.1 endpoints (matching OpenAI's official Codex CLI public PKCE flow).
pub const DEFAULT_AUTHORIZE_URL: &str = "https://auth.openai.com/oauth/authorize";
pub const DEFAULT_TOKEN_URL: &str = "https://auth.openai.com/oauth/token";
pub const DEFAULT_DEVICE_CODE_URL: &str = "https://auth.openai.com/oauth/device/code";
/// Default ChatGPT Codex Responses backend for subscription-backed OAuth tokens (no API org key).
pub const DEFAULT_CHATGPT_CODEX_BASE_URL: &str = "https://chatgpt.com/backend-api/codex";
pub const DEFAULT_CLIENT_ID: &str = "app_EMoamEEZ73f0CkXaXp7hrann";
pub const DEFAULT_SCOPE: &str = "openid profile email offline_access";
const PREFERRED_CALLBACK_PORT: u16 = 1455;
const TOKEN_EXCHANGE_GRANT: &str = "urn:ietf:params:oauth:grant-type:token-exchange";
const ID_TOKEN_TYPE: &str = "urn:ietf:params:oauth:token-type:id_token";

/// Stored OpenAI / ChatGPT OAuth session. Backward-compatible with plain `OAuthTokenBundle` JSON.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
struct OpenAiOAuthSession {
    #[serde(flatten)]
    bundle: OAuthTokenBundle,
    /// OpenAI Platform API key obtained via RFC 8693 token exchange (when the user has an API org).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    exchanged_api_key: Option<String>,
    /// ChatGPT account/workspace ID extracted from OAuth JWT claims for Codex backend routing.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    chatgpt_account_id: Option<String>,
}

/// Resolved credential and routing metadata for an OpenAI / ChatGPT OAuth session.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct ResolvedOpenAiAuth {
    pub token: String,
    /// Present when requests should route to the ChatGPT Codex Responses backend rather than
    /// `https://api.openai.com/v1`.
    pub chatgpt_backend_url: Option<String>,
    /// Present when a `chatgpt-account-id` header should accompany ChatGPT Codex requests.
    pub chatgpt_account_id: Option<String>,
}

fn validate_config_urls(cfg: &OpenAiOAuthConfig) -> Result<()> {
    for (label, url) in [
        ("authorize_url", cfg.authorize_url.as_str()),
        ("token_url", cfg.token_url.as_str()),
        ("device_code_url", cfg.device_code_url.as_str()),
    ] {
        if !crate::mcp::oauth::is_private_url(url) {
            bail!("OpenAI OAuth {label} ({url}) must use https:// (or loopback http://)");
        }
    }
    Ok(())
}

fn chatgpt_codex_base_url() -> Result<String> {
    let url = std::env::var("KESTREL_OPENAI_CODEX_BASE_URL")
        .ok()
        .filter(|v| !v.trim().is_empty())
        .unwrap_or_else(|| DEFAULT_CHATGPT_CODEX_BASE_URL.to_string());
    if !crate::mcp::oauth::is_private_url(&url) {
        bail!("KESTREL_OPENAI_CODEX_BASE_URL ({url}) must use https:// (or loopback http://)");
    }
    Ok(url.trim_end_matches('/').to_string())
}

fn sanitize_error_body(body: &[u8]) -> String {
    let text = String::from_utf8_lossy(&body[..body.len().min(2000)]).into_owned();
    let clean: String = text.chars().filter(|c| !c.is_control()).collect();
    clean.trim().chars().take(300).collect()
}

fn decode_base64url(input: &str) -> Option<Vec<u8>> {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";
    let mut vals = Vec::with_capacity(input.len());
    for b in input.bytes() {
        if b == b'=' {
            break;
        }
        let idx = TABLE.iter().position(|&c| c == b)? as u8;
        vals.push(idx);
    }
    let mut out = Vec::with_capacity(vals.len() * 3 / 4);
    for chunk in vals.chunks(4) {
        match chunk {
            [a, b, c, d] => {
                out.push((a << 2) | (b >> 4));
                out.push((b << 4) | (c >> 2));
                out.push((c << 6) | d);
            }
            [a, b, c] => {
                out.push((a << 2) | (b >> 4));
                out.push((b << 4) | (c >> 2));
            }
            [a, b] => {
                out.push((a << 2) | (b >> 4));
            }
            _ => return None,
        }
    }
    Some(out)
}

fn extract_chatgpt_account_id(jwt: &str) -> Option<String> {
    let payload_b64 = jwt.split('.').nth(1)?;
    let bytes = decode_base64url(payload_b64)?;
    let claims: Value = serde_json::from_slice(&bytes).ok()?;
    claims
        .get("https://api.openai.com/auth")
        .and_then(|auth| auth.get("chatgpt_account_id"))
        .and_then(|v| v.as_str())
        .or_else(|| claims.get("chatgpt_account_id").and_then(|v| v.as_str()))
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToString::to_string)
}

/// Best-effort RFC 8693 token exchange converting an OpenAI `id_token` into a Platform API key.
/// Returns `None` when the user has a ChatGPT subscription without an OpenAI API org.
fn try_exchange_api_key(
    transport: &dyn HttpTransport,
    token_url: &str,
    client_id: &str,
    id_token: &str,
) -> Option<String> {
    let form = format!(
        "grant_type={}&client_id={}&requested_token=openai-api-key&subject_token={}&subject_token_type={}",
        crate::mcp::oauth::percent_encode(TOKEN_EXCHANGE_GRANT),
        crate::mcp::oauth::percent_encode(client_id),
        crate::mcp::oauth::percent_encode(id_token),
        crate::mcp::oauth::percent_encode(ID_TOKEN_TYPE),
    );
    let resp = transport
        .send_raw(
            "POST",
            token_url,
            &[
                ("Content-Type", "application/x-www-form-urlencoded"),
                ("Accept", "application/json"),
            ],
            Some(form.as_bytes()),
            30,
        )
        .ok()?;
    if !(200..300).contains(&resp.status) {
        return None;
    }
    let parsed: Value = serde_json::from_slice(&resp.body).ok()?;
    let key = parsed["access_token"].as_str()?.trim();
    if key.is_empty() {
        return None;
    }
    crate::secrets::register(key);
    Some(key.to_string())
}

/// Endpoint and client configuration for OpenAI OAuth sign-in.
#[derive(Debug, Clone)]
pub struct OpenAiOAuthConfig {
    pub authorize_url: String,
    pub token_url: String,
    pub device_code_url: String,
    pub client_id: String,
    pub scope: String,
    pub callback_timeout: Duration,
    pub no_browser: bool,
    pub callback_port: Option<u16>,
}

impl Default for OpenAiOAuthConfig {
    fn default() -> Self {
        Self {
            authorize_url: std::env::var("KESTREL_OPENAI_OAUTH_AUTHORIZE_URL")
                .ok()
                .filter(|v| !v.trim().is_empty())
                .unwrap_or_else(|| DEFAULT_AUTHORIZE_URL.to_string()),
            token_url: std::env::var("KESTREL_OPENAI_OAUTH_TOKEN_URL")
                .ok()
                .filter(|v| !v.trim().is_empty())
                .unwrap_or_else(|| DEFAULT_TOKEN_URL.to_string()),
            device_code_url: std::env::var("KESTREL_OPENAI_OAUTH_DEVICE_URL")
                .ok()
                .filter(|v| !v.trim().is_empty())
                .unwrap_or_else(|| DEFAULT_DEVICE_CODE_URL.to_string()),
            client_id: std::env::var("KESTREL_OPENAI_OAUTH_CLIENT_ID")
                .ok()
                .filter(|v| !v.trim().is_empty())
                .unwrap_or_else(|| DEFAULT_CLIENT_ID.to_string()),
            scope: DEFAULT_SCOPE.to_string(),
            callback_timeout: DEFAULT_CALLBACK_TIMEOUT,
            no_browser: false,
            callback_port: Some(PREFERRED_CALLBACK_PORT),
        }
    }
}

fn parse_session(raw: Option<String>) -> Result<Option<OpenAiOAuthSession>> {
    let Some(raw) = raw else {
        return Ok(None);
    };
    let session: OpenAiOAuthSession = serde_json::from_str(&raw).context(
        "saved ChatGPT OAuth session is damaged; run `kestrel auth login openai --oauth` again",
    )?;
    session.bundle.register_secrets();
    if let Some(ref key) = session.exchanged_api_key {
        crate::secrets::register(key);
    }
    Ok(Some(session))
}

fn save_session(base_url: &str, session: &OpenAiOAuthSession) -> Result<SavedKey> {
    session.bundle.register_secrets();
    if let Some(ref key) = session.exchanged_api_key {
        crate::secrets::register(key);
    }
    let json = serde_json::to_string(session)?;
    credentials::save_for(OPENAI_OAUTH_ACCOUNT, base_url, &json)
}

/// Returns metadata for a saved ChatGPT OAuth session without opening the OS keychain.
pub fn find(base_url: &str) -> Option<SavedKey> {
    credentials::find_for(OPENAI_OAUTH_ACCOUNT, base_url)
}

/// Removes any saved ChatGPT OAuth session for `base_url` (or all endpoints when `None`).
pub fn logout(base_url: Option<&str>) -> Result<Vec<SavedKey>> {
    credentials::remove_for(OPENAI_OAUTH_ACCOUNT, base_url)
}

/// Loads the saved OpenAI / ChatGPT OAuth session for `base_url`, refreshing expiring tokens and
/// returning the appropriate bearer token plus ChatGPT Codex backend routing metadata when no
/// Platform API key was exchanged.
pub fn load_auth(
    base_url: &str,
    transport: &dyn HttpTransport,
) -> Result<Option<ResolvedOpenAiAuth>> {
    let Some(mut session) = parse_session(credentials::load_for(OPENAI_OAUTH_ACCOUNT, base_url)?)?
    else {
        return Ok(None);
    };
    if let Some(key) = session
        .exchanged_api_key
        .as_ref()
        .filter(|k| !k.trim().is_empty())
    {
        return Ok(Some(ResolvedOpenAiAuth {
            token: key.clone(),
            chatgpt_backend_url: None,
            chatgpt_account_id: None,
        }));
    }
    if session.bundle.needs_refresh() && session.bundle.refresh_token.is_some() {
        let _turn = credentials::lock_for(OPENAI_OAUTH_ACCOUNT, base_url)?;
        let saved = parse_session(credentials::reload_for(OPENAI_OAUTH_ACCOUNT, base_url)?)?
            .context("ChatGPT OAuth session was removed")?;
        let newer = saved.bundle.access_token != session.bundle.access_token;
        session = saved;
        if !(newer && !session.bundle.needs_refresh()) {
            refresh_access_token(transport, &mut session.bundle)?;
            if session.chatgpt_account_id.is_none() {
                session.chatgpt_account_id =
                    extract_chatgpt_account_id(&session.bundle.access_token);
            }
            save_session(base_url, &session)
                .context("could not save refreshed ChatGPT OAuth token")?;
        }
    }
    let uses_default_openai = base_url.trim_end_matches('/') == "https://api.openai.com/v1";
    let chatgpt_backend_url = if uses_default_openai {
        Some(chatgpt_codex_base_url()?)
    } else {
        None
    };
    let chatgpt_account_id = session
        .chatgpt_account_id
        .or_else(|| extract_chatgpt_account_id(&session.bundle.access_token));
    Ok(Some(ResolvedOpenAiAuth {
        token: session.bundle.access_token,
        chatgpt_backend_url,
        chatgpt_account_id,
    }))
}

/// Convenience helper using Kestrel's default HTTP transport.
pub fn load_default_auth(base_url: &str) -> Result<Option<ResolvedOpenAiAuth>> {
    load_auth(base_url, &DefaultHttpTransport)
}

/// Loads the saved ChatGPT OAuth access token for `base_url`, silently refreshing it if expired
/// or nearing expiration.
pub fn load_access_token(base_url: &str, transport: &dyn HttpTransport) -> Result<Option<String>> {
    Ok(load_auth(base_url, transport)?.map(|auth| auth.token))
}

/// Convenience helper using Kestrel's default HTTP transport.
pub fn load_default_access_token(base_url: &str) -> Result<Option<String>> {
    load_access_token(base_url, &DefaultHttpTransport)
}

/// Runs the interactive browser OAuth 2.1 PKCE S256 sign-in flow for OpenAI / ChatGPT, calling
/// `on_authorize_url` with the browser URL before waiting on the loopback callback.
pub fn login_pkce_with_handler<F>(
    base_url: &str,
    cfg: &OpenAiOAuthConfig,
    transport: &dyn HttpTransport,
    on_authorize_url: F,
) -> Result<SavedKey>
where
    F: FnOnce(&str),
{
    validate_config_urls(cfg)?;
    let (verifier, challenge) = generate_pkce_s256()?;
    let state = generate_state()?;
    let listener = match cfg.callback_port {
        Some(port) => {
            TcpListener::bind(("127.0.0.1", port)).or_else(|_| TcpListener::bind(("127.0.0.1", 0)))
        }
        None => TcpListener::bind(("127.0.0.1", 0)),
    }
    .context("failed binding loopback port for OpenAI OAuth callback")?;
    let port = listener.local_addr()?.port();
    // OpenAI's Codex CLI OAuth client registers `http://localhost:<port>/auth/callback`.
    let redirect_uri = format!("http://localhost:{port}/auth/callback");

    let auth_url = build_authorization_url(
        &cfg.authorize_url,
        &cfg.client_id,
        &redirect_uri,
        &challenge,
        &state,
        None,
        Some(&cfg.scope),
    );
    on_authorize_url(&auth_url);

    let code = wait_for_loopback_callback(listener, &state, None, cfg.callback_timeout)?;
    let form = format!(
        "grant_type=authorization_code&code={}&redirect_uri={}&client_id={}&code_verifier={}",
        crate::mcp::oauth::percent_encode(&code),
        crate::mcp::oauth::percent_encode(&redirect_uri),
        crate::mcp::oauth::percent_encode(&cfg.client_id),
        crate::mcp::oauth::percent_encode(&verifier),
    );
    let resp = transport
        .send_raw(
            "POST",
            &cfg.token_url,
            &[
                ("Content-Type", "application/x-www-form-urlencoded"),
                ("Accept", "application/json"),
            ],
            Some(form.as_bytes()),
            30,
        )
        .map_err(|e| anyhow::anyhow!("OpenAI OAuth token exchange request failed: {e}"))?;
    if !(200..300).contains(&resp.status) {
        bail!(
            "OpenAI OAuth token exchange failed (HTTP {}): {}",
            resp.status,
            sanitize_error_body(&resp.body)
        );
    }
    let parsed: Value = serde_json::from_slice(&resp.body)
        .context("invalid JSON from OpenAI OAuth token endpoint")?;
    let access_token = parsed["access_token"]
        .as_str()
        .context("missing access_token in OpenAI OAuth token response")?
        .to_string();
    let refresh_token = parsed["refresh_token"].as_str().map(ToString::to_string);
    let expires_at_epoch_secs = parsed["expires_in"]
        .as_u64()
        .map(|secs| now_epoch_secs().saturating_add(secs));
    let id_token = parsed["id_token"].as_str();
    let chatgpt_account_id = id_token
        .and_then(extract_chatgpt_account_id)
        .or_else(|| extract_chatgpt_account_id(&access_token));
    let exchanged_api_key =
        id_token.and_then(|id| try_exchange_api_key(transport, &cfg.token_url, &cfg.client_id, id));
    let bundle = OAuthTokenBundle {
        access_token,
        refresh_token,
        expires_at_epoch_secs,
        token_type: parsed["token_type"]
            .as_str()
            .map(ToString::to_string)
            .or_else(|| Some("Bearer".to_string())),
        scope: parsed["scope"].as_str().map(ToString::to_string),
        token_endpoint: cfg.token_url.clone(),
        client_id: cfg.client_id.clone(),
        client_secret: None,
        resource: None,
    };
    let session = OpenAiOAuthSession {
        bundle,
        exchanged_api_key,
        chatgpt_account_id,
    };
    save_session(base_url, &session)
}

/// Runs the browser PKCE S256 flow and opens the system browser unless `cfg.no_browser` is true.
pub fn login_pkce(base_url: &str, cfg: &OpenAiOAuthConfig) -> Result<SavedKey> {
    login_pkce_with_handler(base_url, cfg, &DefaultHttpTransport, |url| {
        if cfg.no_browser {
            println!("Open this URL in your browser to sign in with ChatGPT:\n  {url}");
        } else if open_browser(url).is_ok() {
            println!("Opened your browser to sign in with ChatGPT.");
            println!("If it did not open, visit:\n  {url}");
        } else {
            println!("Open this URL in your browser to sign in with ChatGPT:\n  {url}");
        }
        println!("Waiting for sign-in to complete ...");
    })
}

/// Runs the RFC 8628 OAuth Device Authorization Grant flow for headless/SSH environments.
pub fn login_device_code_with_handler<F>(
    base_url: &str,
    cfg: &OpenAiOAuthConfig,
    transport: &dyn HttpTransport,
    on_user_code: F,
) -> Result<SavedKey>
where
    F: FnOnce(&str, &str),
{
    validate_config_urls(cfg)?;
    let req_body = format!(
        "client_id={}&scope={}",
        crate::mcp::oauth::percent_encode(&cfg.client_id),
        crate::mcp::oauth::percent_encode(&cfg.scope),
    );
    let init_resp = transport
        .send_raw(
            "POST",
            &cfg.device_code_url,
            &[
                ("Content-Type", "application/x-www-form-urlencoded"),
                ("Accept", "application/json"),
            ],
            Some(req_body.as_bytes()),
            30,
        )
        .map_err(|e| anyhow::anyhow!("device code request failed: {e}"))?;
    if !(200..300).contains(&init_resp.status) {
        bail!(
            "OpenAI device authorization failed (HTTP {}): {}",
            init_resp.status,
            sanitize_error_body(&init_resp.body)
        );
    }
    let init: Value = serde_json::from_slice(&init_resp.body)
        .context("invalid JSON from device authorization endpoint")?;
    let device_code = init["device_code"]
        .as_str()
        .context("missing device_code in authorization response")?;
    let user_code = init["user_code"]
        .as_str()
        .context("missing user_code in authorization response")?;
    let verification_uri = init["verification_uri_complete"]
        .as_str()
        .or_else(|| init["verification_uri"].as_str())
        .context("missing verification_uri in authorization response")?;
    let expires_in = init["expires_in"].as_u64().unwrap_or(600);
    let mut interval = init["interval"].as_u64().unwrap_or(5).max(1);

    on_user_code(verification_uri, user_code);

    let deadline = std::time::Instant::now() + Duration::from_secs(expires_in);
    let poll_body = format!(
        "grant_type={}&device_code={}&client_id={}",
        crate::mcp::oauth::percent_encode("urn:ietf:params:oauth:grant-type:device_code"),
        crate::mcp::oauth::percent_encode(device_code),
        crate::mcp::oauth::percent_encode(&cfg.client_id),
    );

    loop {
        if std::time::Instant::now() >= deadline {
            bail!("device authorization code expired before sign-in completed");
        }
        std::thread::sleep(Duration::from_secs(interval.min(30)));
        let resp = transport
            .send_raw(
                "POST",
                &cfg.token_url,
                &[
                    ("Content-Type", "application/x-www-form-urlencoded"),
                    ("Accept", "application/json"),
                ],
                Some(poll_body.as_bytes()),
                30,
            )
            .map_err(|e| anyhow::anyhow!("device token polling failed: {e}"))?;
        let parsed: Value = serde_json::from_slice(&resp.body).unwrap_or(Value::Null);
        if (200..300).contains(&resp.status) {
            let access_token = parsed["access_token"]
                .as_str()
                .context("missing access_token in device token response")?
                .to_string();
            let refresh_token = parsed["refresh_token"].as_str().map(ToString::to_string);
            let expires_at_epoch_secs = parsed["expires_in"]
                .as_u64()
                .map(|secs| now_epoch_secs().saturating_add(secs));
            let id_token = parsed["id_token"].as_str();
            let chatgpt_account_id = id_token
                .and_then(extract_chatgpt_account_id)
                .or_else(|| extract_chatgpt_account_id(&access_token));
            let exchanged_api_key = id_token
                .and_then(|id| try_exchange_api_key(transport, &cfg.token_url, &cfg.client_id, id));
            let bundle = OAuthTokenBundle {
                access_token,
                refresh_token,
                expires_at_epoch_secs,
                token_type: parsed["token_type"]
                    .as_str()
                    .map(ToString::to_string)
                    .or_else(|| Some("Bearer".to_string())),
                scope: parsed["scope"].as_str().map(ToString::to_string),
                token_endpoint: cfg.token_url.clone(),
                client_id: cfg.client_id.clone(),
                client_secret: None,
                resource: None,
            };
            let session = OpenAiOAuthSession {
                bundle,
                exchanged_api_key,
                chatgpt_account_id,
            };
            return save_session(base_url, &session);
        }
        match parsed["error"].as_str() {
            Some("authorization_pending") => continue,
            Some("slow_down") => {
                interval = interval.saturating_add(5);
                continue;
            }
            Some("access_denied") => bail!("sign-in was declined"),
            Some("expired_token") => bail!("device code expired; try again"),
            other => bail!(
                "OpenAI device token exchange failed (HTTP {}, {}): {}",
                resp.status,
                other.unwrap_or("unknown"),
                parsed["error_description"]
                    .as_str()
                    .map(|s| sanitize_error_body(s.as_bytes()))
                    .unwrap_or_else(|| sanitize_error_body(&resp.body))
            ),
        }
    }
}

/// Runs the RFC 8628 device code flow interactively on the terminal.
pub fn login_device_code(base_url: &str, cfg: &OpenAiOAuthConfig) -> Result<SavedKey> {
    login_device_code_with_handler(base_url, cfg, &DefaultHttpTransport, |uri, code| {
        println!("To sign in with ChatGPT, open:\n  {uri}");
        println!("And enter code: {code}");
        println!("Waiting for sign-in to complete ...");
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::llm::transport::HttpResponse;
    use std::io::Write;
    use std::net::TcpStream;
    use std::sync::Mutex;

    struct FakeTransport {
        responses: Mutex<Vec<HttpResponse>>,
    }

    impl HttpTransport for FakeTransport {
        fn send_raw(
            &self,
            _method: &str,
            _url: &str,
            _headers: &[(&str, &str)],
            _body: Option<&[u8]>,
            _timeout_secs: u64,
        ) -> std::result::Result<HttpResponse, crate::llm::transport::LlmError> {
            let mut guard = self.responses.lock().unwrap();
            Ok(guard.remove(0))
        }

        fn send_stream(
            &self,
            _method: &str,
            _url: &str,
            _headers: &[(&str, &str)],
            _body: Option<&[u8]>,
            _timeout_secs: u64,
            _on_chunk: &mut dyn FnMut(
                &[u8],
            )
                -> std::result::Result<(), crate::llm::transport::LlmError>,
        ) -> std::result::Result<(u16, Vec<(String, String)>), crate::llm::transport::LlmError>
        {
            unimplemented!()
        }
    }

    #[test]
    fn pkce_login_stores_token_refreshes_and_logs_out() {
        let tmp = tempfile::TempDir::new().unwrap();
        let prev_store = std::env::var_os("KESTREL_CREDENTIAL_STORE");
        let prev_xdg = std::env::var_os("XDG_CONFIG_HOME");
        let prev_home = std::env::var_os("HOME");
        std::env::set_var("KESTREL_CREDENTIAL_STORE", "file");
        std::env::set_var("XDG_CONFIG_HOME", tmp.path());
        std::env::set_var("HOME", tmp.path());

        let base_url = "https://api.openai.com/v1";
        let cfg = OpenAiOAuthConfig {
            authorize_url: "https://auth.openai.com/oauth/authorize".into(),
            token_url: "https://auth.openai.com/oauth/token".into(),
            device_code_url: "https://auth.openai.com/oauth/device/code".into(),
            client_id: "test-client".into(),
            scope: "openid offline_access".into(),
            callback_timeout: Duration::from_secs(5),
            no_browser: true,
            callback_port: None,
        };
        let transport = FakeTransport {
            responses: Mutex::new(vec![
                HttpResponse {
                    status: 200,
                    headers: vec![],
                    body: br#"{"access_token":"tok-initial","refresh_token":"ref-1","expires_in":1,"token_type":"Bearer"}"#.to_vec(),
                },
                HttpResponse {
                    status: 200,
                    headers: vec![],
                    body: br#"{"access_token":"tok-refreshed","refresh_token":"ref-2","expires_in":3600,"token_type":"Bearer"}"#.to_vec(),
                },
            ]),
        };

        let saved = login_pkce_with_handler(base_url, &cfg, &transport, |auth_url| {
            // Parse redirect_uri and state from auth_url and simulate browser redirect.
            let query = auth_url.split_once('?').unwrap().1;
            let mut redirect_uri = String::new();
            let mut state = String::new();
            for pair in query.split('&') {
                if let Some((k, v)) = pair.split_once('=') {
                    let dec = crate::mcp::oauth::percent_decode(v);
                    if k == "redirect_uri" {
                        redirect_uri = dec;
                    } else if k == "state" {
                        state = dec;
                    }
                }
            }
            assert!(
                redirect_uri.starts_with("http://localhost:"),
                "redirect_uri must use localhost, got {redirect_uri}"
            );
            let port = redirect_uri
                .strip_prefix("http://localhost:")
                .unwrap()
                .split('/')
                .next()
                .unwrap()
                .to_string();
            let addr = format!("127.0.0.1:{port}");
            std::thread::spawn(move || {
                let mut stream = TcpStream::connect(addr).unwrap();
                let req = format!(
                    "GET /auth/callback?code=authcode123&state={state} HTTP/1.1\r\nHost: localhost:{port}\r\n\r\n"
                );
                stream.write_all(req.as_bytes()).unwrap();
            });
        })
        .unwrap();
        assert_eq!(saved.provider, OPENAI_OAUTH_ACCOUNT);
        assert!(find(base_url).is_some());

        // expires_in=1 is within the 60s refresh margin, so load_auth silently refreshes and
        // routes subscription-only OAuth tokens to the ChatGPT Codex backend!
        let auth = load_auth(base_url, &transport).unwrap().unwrap();
        assert_eq!(auth.token, "tok-refreshed");
        assert_eq!(
            auth.chatgpt_backend_url.as_deref(),
            Some(DEFAULT_CHATGPT_CODEX_BASE_URL)
        );

        let removed = logout(Some(base_url)).unwrap();
        assert_eq!(removed.len(), 1);
        assert!(find(base_url).is_none());

        if let Some(v) = prev_store {
            std::env::set_var("KESTREL_CREDENTIAL_STORE", v);
        } else {
            std::env::remove_var("KESTREL_CREDENTIAL_STORE");
        }
        if let Some(v) = prev_xdg {
            std::env::set_var("XDG_CONFIG_HOME", v);
        } else {
            std::env::remove_var("XDG_CONFIG_HOME");
        }
        if let Some(v) = prev_home {
            std::env::set_var("HOME", v);
        }
    }

    #[test]
    fn rejects_non_https_oauth_override_urls() {
        let cfg = OpenAiOAuthConfig {
            token_url: "http://evil.example/oauth/token".into(),
            ..Default::default()
        };
        let err = validate_config_urls(&cfg).unwrap_err();
        assert!(err.to_string().contains("https://"));
    }

    #[test]
    fn extracts_chatgpt_account_id_from_jwt_claims() {
        // Base64url of `{"https://api.openai.com/auth":{"chatgpt_account_id":"acct_123"}}`
        let payload = "eyJodHRwczovL2FwaS5vcGVuYWkuY29tL2F1dGgiOnsiY2hhdGdwdF9hY2NvdW50X2lkIjoiYWNjdF8xMjMifX0";
        let jwt = format!("eyJhbGciOiJub25lIn0.{payload}.sig");
        assert_eq!(
            extract_chatgpt_account_id(&jwt).as_deref(),
            Some("acct_123")
        );
    }
}
