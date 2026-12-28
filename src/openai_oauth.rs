//! OpenAI / ChatGPT OAuth 2.1 sign-in (`3a`) using PKCE S256 or Device Code flow.
//!
//! Reuses Kestrel's hardened OAuth 2.1 primitives in [`crate::mcp::oauth`] and stores token
//! bundles in the OS credential store (with owner-only file fallback), automatically refreshing
//! expiring access tokens before API requests.

use crate::credentials::{self, SavedKey};
use crate::llm::transport::{DefaultHttpTransport, HttpTransport};
use crate::mcp::oauth::{
    build_authorization_url, exchange_authorization_code, generate_pkce_s256, generate_state,
    now_epoch_secs, open_browser, refresh_access_token, wait_for_loopback_callback,
    OAuthTokenBundle, DEFAULT_CALLBACK_TIMEOUT,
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
pub const DEFAULT_CLIENT_ID: &str = "app_EMoamEEZ73f0CkXaXp7hrann";
pub const DEFAULT_SCOPE: &str = "openid profile email offline_access";
const PREFERRED_CALLBACK_PORT: u16 = 1455;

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

fn parse_bundle(raw: Option<String>) -> Result<Option<OAuthTokenBundle>> {
    let Some(raw) = raw else {
        return Ok(None);
    };
    let bundle: OAuthTokenBundle = serde_json::from_str(&raw).context(
        "saved ChatGPT OAuth session is damaged; run `kestrel auth login openai --oauth` again",
    )?;
    bundle.register_secrets();
    Ok(Some(bundle))
}

fn save_bundle(base_url: &str, bundle: &OAuthTokenBundle) -> Result<SavedKey> {
    bundle.register_secrets();
    let json = serde_json::to_string(bundle)?;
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

/// Loads the saved ChatGPT OAuth access token for `base_url`, silently refreshing it if expired
/// or nearing expiration.
pub fn load_access_token(base_url: &str, transport: &dyn HttpTransport) -> Result<Option<String>> {
    let Some(mut bundle) = parse_bundle(credentials::load_for(OPENAI_OAUTH_ACCOUNT, base_url)?)?
    else {
        return Ok(None);
    };
    if bundle.needs_refresh() && bundle.refresh_token.is_some() {
        let _turn = credentials::lock_for(OPENAI_OAUTH_ACCOUNT, base_url)?;
        let saved = parse_bundle(credentials::reload_for(OPENAI_OAUTH_ACCOUNT, base_url)?)?
            .context("ChatGPT OAuth session was removed")?;
        let newer = saved.access_token != bundle.access_token;
        bundle = saved;
        if !(newer && !bundle.needs_refresh()) {
            refresh_access_token(transport, &mut bundle)?;
            save_bundle(base_url, &bundle)
                .context("could not save refreshed ChatGPT OAuth token")?;
        }
    }
    Ok(Some(bundle.access_token))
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
    let redirect_uri = format!("http://127.0.0.1:{port}/auth/callback");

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
    let bundle = exchange_authorization_code(
        transport,
        &cfg.token_url,
        &code,
        &redirect_uri,
        &cfg.client_id,
        None,
        &verifier,
        None,
    )?;
    save_bundle(base_url, &bundle)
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
            String::from_utf8_lossy(&init_resp.body)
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
            return save_bundle(base_url, &bundle);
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
                    .unwrap_or_else(|| std::str::from_utf8(&resp.body).unwrap_or(""))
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
            let addr = redirect_uri
                .strip_prefix("http://")
                .unwrap()
                .split('/')
                .next()
                .unwrap()
                .to_string();
            std::thread::spawn(move || {
                let mut stream = TcpStream::connect(addr).unwrap();
                let req = format!(
                    "GET /auth/callback?code=authcode123&state={state} HTTP/1.1\r\nHost: 127.0.0.1\r\n\r\n"
                );
                stream.write_all(req.as_bytes()).unwrap();
            });
        })
        .unwrap();
        assert_eq!(saved.provider, OPENAI_OAUTH_ACCOUNT);
        assert!(find(base_url).is_some());

        // expires_in=1 is within the 60s refresh margin, so load_access_token silently refreshes!
        let token = load_access_token(base_url, &transport).unwrap().unwrap();
        assert_eq!(token, "tok-refreshed");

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
}
