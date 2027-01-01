//! The `kestrel auth` commands and the prompts shown when a model has no API key.

use crate::config::HarnessConfig;
use crate::credentials::{self, SavedKey};
use crate::llm::capabilities::{builtin_model_catalog, ProviderKind};
use crate::llm::{
    check_api_key, effective_base_url, get_env_var, key_source, KeyCheck, RemoteModelInfo,
};
use anyhow::{bail, Context, Result};
use crossterm::event::{Event, KeyCode, KeyEventKind, KeyModifiers};
use std::io::{BufRead, IsTerminal, Write};

/// Providers that use an API key, once each.
pub fn keyed_providers() -> impl Iterator<Item = ProviderKind> {
    ProviderKind::all()
        .iter()
        .copied()
        .filter(|p| credentials::account(*p) == Some(p.as_str()))
}

/// Resolves a provider name typed by the user.
pub fn parse_provider(name: &str) -> Result<ProviderKind> {
    let provider = ProviderKind::from_prefix(name).filter(|p| credentials::account(*p).is_some());
    provider.with_context(|| {
        let names: Vec<_> = keyed_providers().map(|p| p.as_str()).collect();
        format!(
            "'{name}' is not a provider that uses an API key; choose from {}",
            names.join(", ")
        )
    })
}

fn both_terminals() -> bool {
    std::io::stdin().is_terminal() && std::io::stdout().is_terminal()
}

/// Reads a line without showing it. `None` means the user pressed Esc or Ctrl-C.
fn read_hidden(prompt: &str) -> Result<Option<String>> {
    struct RawMode;
    impl Drop for RawMode {
        fn drop(&mut self) {
            let _ = crossterm::terminal::disable_raw_mode();
        }
    }
    print!("{prompt}");
    std::io::stdout().flush()?;
    crossterm::terminal::enable_raw_mode()?;
    let raw = RawMode;
    let mut line = String::new();
    let entered = loop {
        match crossterm::event::read()? {
            Event::Paste(text) => line.push_str(&text),
            Event::Key(key) if key.kind != KeyEventKind::Release => match key.code {
                KeyCode::Enter => break true,
                KeyCode::Esc => break false,
                KeyCode::Char('c' | 'd') if key.modifiers.contains(KeyModifiers::CONTROL) => {
                    break false
                }
                KeyCode::Char('u') if key.modifiers.contains(KeyModifiers::CONTROL) => line.clear(),
                KeyCode::Backspace => {
                    line.pop();
                }
                KeyCode::Char(c) => line.push(c),
                _ => {}
            },
            _ => {}
        }
    };
    drop(raw);
    println!();
    Ok(entered.then_some(line))
}

/// Reads a key from a hidden prompt, or from stdin when it is piped in. `None` means cancelled.
pub(crate) fn read_key(prompt: &str) -> Result<Option<String>> {
    if both_terminals() {
        return read_hidden(prompt);
    }
    let mut line = String::new();
    std::io::stdin().lock().read_line(&mut line)?;
    Ok(Some(line))
}

pub fn ask(prompt: &str) -> Result<String> {
    print!("{prompt}");
    std::io::stdout().flush()?;
    let mut line = String::new();
    std::io::stdin().lock().read_line(&mut line)?;
    Ok(line.trim().to_string())
}

/// Notes a variable that will be used instead of a key that was just saved.
pub fn overriding_variable(provider: ProviderKind) -> Option<&'static str> {
    provider
        .env_api_key_vars()
        .iter()
        .copied()
        .find(|v| crate::llm::own_env_var(v).is_some())
}

/// Describes where a key was saved, for the user.
pub fn saved_message(provider: ProviderKind, saved: &SavedKey) -> String {
    let mut msg = format!("Saved the {} key in {}.", saved.provider, saved.location);
    if saved.location.ends_with("credentials.json") {
        msg.push_str(" No system credential store was used; only your user account can read this file, but it is not encrypted.");
    }
    if let Some(var) = overriding_variable(provider) {
        msg.push_str(&format!(" {var} is also set and is used first."));
    }
    msg
}

/// Checks a key and saves it, asking what to do if the provider cannot be reached. Returns the
/// models on offer, or `None` if the user gave up.
fn check_and_save(
    provider: ProviderKind,
    base_url: &str,
    key: &str,
    interactive: bool,
) -> Result<Option<Vec<RemoteModelInfo>>> {
    println!("Checking the key with {base_url} ...");
    let models = match check_api_key(provider, base_url, key, None) {
        KeyCheck::Accepted(models) => {
            println!("The key works.");
            models
        }
        KeyCheck::Rejected(why) => {
            bail!("{provider} rejected this key, so it was not saved: {why}")
        }
        KeyCheck::NotChecked => {
            println!("This endpoint answers without checking keys, so whether the key works will only show when you use it.");
            Vec::new()
        }
        KeyCheck::Failed(why) => {
            if !interactive {
                bail!("could not check the key, so it was not saved: {why}\nUse --no-verify to save it anyway");
            }
            println!("Could not check the key: {why}");
            if !ask("Save it anyway? [y/N] ")?.eq_ignore_ascii_case("y") {
                return Ok(None);
            }
            Vec::new()
        }
    };
    let saved = credentials::save(provider, base_url, key)?;
    println!("{}", saved_message(provider, &saved));
    Ok(Some(models))
}

/// Whether it is known where the user's models are, which differs between users of a cloud.
pub(crate) fn check_address(provider: ProviderKind, base_url: &str) -> Result<()> {
    if provider.is_cloud() && base_url.is_empty() {
        bail!("{}", crate::llm::clouds::address_missing(provider));
    }
    Ok(())
}

/// Leaves out clouds that nothing is known about yet, as few people use them.
fn is_offered(provider: ProviderKind) -> bool {
    provider != ProviderKind::OpenAiCompatible
        && check_address(provider, &effective_base_url(provider, None)).is_ok()
}

/// `kestrel auth login` (API key flow).
pub fn login(name: &str, base_url: Option<&str>, no_verify: bool) -> Result<()> {
    login_with_options(name, base_url, no_verify, false, false, false)
}

/// `kestrel auth login` / `kestrel login` with optional OpenAI/ChatGPT OAuth (`3a`).
pub fn login_with_options(
    name: &str,
    base_url: Option<&str>,
    no_verify: bool,
    oauth: bool,
    device_code: bool,
    no_browser: bool,
) -> Result<()> {
    sign_in(name, base_url, no_verify, oauth, device_code, no_browser).map(|_| ())
}

/// What the user signed in to, and the models that it said it has.
#[non_exhaustive]
pub struct SignedIn {
    pub provider: ProviderKind,
    pub models: Vec<RemoteModelInfo>,
    pub with_chatgpt: bool,
}

/// Like [`login_with_options`]. `None` means that the user gave up.
pub fn sign_in(
    name: &str,
    base_url: Option<&str>,
    no_verify: bool,
    oauth: bool,
    device_code: bool,
    no_browser: bool,
) -> Result<Option<SignedIn>> {
    let wants_chatgpt = name.eq_ignore_ascii_case("chatgpt") || oauth || device_code;
    if wants_chatgpt {
        let is_openai = name.eq_ignore_ascii_case("chatgpt")
            || matches!(
                ProviderKind::from_prefix(name),
                Some(ProviderKind::OpenAi | ProviderKind::OpenAiResponses)
            );
        if !is_openai {
            bail!(
                "OAuth sign-in is only supported for OpenAI / ChatGPT (`kestrel login openai --oauth`). \
                 For {name}, sign in with an API key using `kestrel login {name}`."
            );
        }
        let base_url = effective_base_url(ProviderKind::OpenAi, base_url);
        let cfg = crate::openai_oauth::OpenAiOAuthConfig {
            no_browser,
            ..Default::default()
        };
        let saved = if device_code {
            crate::openai_oauth::login_device_code(&base_url, &cfg)?
        } else {
            crate::openai_oauth::login_pkce(&base_url, &cfg)?
        };
        println!("Signed in with ChatGPT (saved in {}).", saved.location);
        use_chatgpt(&base_url)?;
        return Ok(Some(SignedIn {
            provider: ProviderKind::OpenAi,
            models: Vec::new(),
            with_chatgpt: true,
        }));
    }

    let provider = parse_provider(name)?;
    if provider == ProviderKind::OpenAiCompatible && base_url.is_none() {
        bail!("say which server the key is for with --base-url");
    }
    let base_url = effective_base_url(provider, base_url);
    check_address(provider, &base_url)?;
    let interactive = both_terminals();
    let prompt = format!("Paste the {provider} API key for {base_url} (hidden): ");
    let Some(raw) = read_key(&prompt)? else {
        println!("Cancelled.");
        return Ok(None);
    };
    let key = credentials::clean_key(&raw)?;
    let models = if no_verify {
        let saved = credentials::save(provider, &base_url, &key)?;
        println!("{}", saved_message(provider, &saved));
        Some(Vec::new())
    } else {
        check_and_save(provider, &base_url, &key, interactive)?
    };
    if models.is_none() {
        println!("Nothing was saved.");
    } else if provider == ProviderKind::OpenAi && crate::openai_oauth::find(&base_url).is_some() {
        println!("This key is used from now on, and not ChatGPT. To change that: `kestrel auth use chatgpt`.");
    }
    Ok(models.map(|models| SignedIn {
        provider,
        models,
        with_chatgpt: false,
    }))
}

/// Where an API key for OpenAI comes from, which counts before a sign-in with ChatGPT.
fn used_before_chatgpt(base_url: &str) -> Option<String> {
    key_source(ProviderKind::OpenAi, base_url).filter(|from| !from.starts_with("ChatGPT"))
}

/// From now on, the sign-in with ChatGPT counts, and not a key that was saved before.
fn use_chatgpt(base_url: &str) -> Result<()> {
    if credentials::put_aside(ProviderKind::OpenAi, base_url, true)? {
        println!("ChatGPT is used from now on. Your OpenAI key stays saved. To use it again: `kestrel auth use openai`.");
    }
    if let Some(key) = used_before_chatgpt(base_url) {
        println!("Note: there is also an API key for OpenAI, which is used first: {key}.");
    }
    Ok(())
}

/// `kestrel auth use`.
pub fn use_saved(name: &str, base_url: Option<&str>) -> Result<SignedIn> {
    let with_chatgpt = name.eq_ignore_ascii_case("chatgpt");
    let provider = match with_chatgpt {
        true => ProviderKind::OpenAi,
        false => parse_provider(name)?,
    };
    let base_url = effective_base_url(provider, base_url);
    let is_there = if with_chatgpt {
        crate::openai_oauth::find(&base_url).is_some()
    } else if provider == ProviderKind::OpenAi {
        credentials::put_aside(provider, &base_url, false)?
            || used_before_chatgpt(&base_url).is_some()
    } else {
        key_source(provider, &base_url).is_some()
    };
    if !is_there {
        bail!("you have not signed in to {name} yet. Run `kestrel auth login {name}`");
    }
    if with_chatgpt {
        use_chatgpt(&base_url)?;
    }
    Ok(SignedIn {
        provider,
        models: Vec::new(),
        with_chatgpt,
    })
}

/// What the user can sign in to, as JSON for the menus of editors. It contains no keys.
pub fn sign_ins() -> serde_json::Value {
    let mut all = Vec::new();
    for provider in keyed_providers().filter(|p| is_offered(*p)) {
        let base_url = effective_base_url(provider, None);
        let mut source = key_source(provider, &base_url);
        let mut is_used = source.is_some();
        if provider == ProviderKind::OpenAi {
            let key = used_before_chatgpt(&base_url);
            let saved = crate::openai_oauth::find(&base_url).map(|saved| saved.location);
            is_used = key.is_some();
            all.push(serde_json::json!({
                "id": "chatgpt", "name": "ChatGPT", "isUsed": saved.is_some() && !is_used,
                "source": saved, "usedFirst": overriding_variable(provider),
            }));
            source = key.or_else(|| Some(credentials::find(provider, &base_url)?.location));
        }
        let (name, url) = provider_onboarding_info(provider);
        all.push(serde_json::json!({
            "id": provider.as_str(), "name": name, "keyUrl": url, "source": source,
            "isUsed": is_used, "usedFirst": overriding_variable(provider),
        }));
    }
    serde_json::Value::Array(all)
}

/// Makes a model of a provider the default, for a user who has not chosen one.
pub fn use_first_model(config_path: &std::path::Path, signed_in: &SignedIn) -> Result<()> {
    if let Some(model) = first_model(signed_in.provider, &signed_in.models) {
        choose(config_path, model)?;
    }
    Ok(())
}

/// `kestrel auth logout`.
pub fn logout(name: &str, base_url: Option<&str>) -> Result<()> {
    let provider = if name.eq_ignore_ascii_case("chatgpt") {
        ProviderKind::OpenAi
    } else {
        parse_provider(name)?
    };
    // A key for OpenAI is another sign-in, which the user did not name.
    let mut removed = match name.eq_ignore_ascii_case("chatgpt") {
        true => Vec::new(),
        false => credentials::remove(provider, base_url)?,
    };
    if matches!(
        provider,
        ProviderKind::OpenAi | ProviderKind::OpenAiResponses
    ) {
        removed.extend(crate::openai_oauth::logout(base_url)?);
    }
    if removed.is_empty() {
        println!("No saved key or OAuth session for {provider}.");
    }
    for k in removed {
        println!(
            "Removed the {} credential for {} from {}.",
            k.provider, k.base_url, k.location
        );
    }
    if let Some(var) = overriding_variable(provider) {
        println!("{var} is still set, so kestrel can still use {provider}.");
    }
    Ok(())
}

/// Prints where each provider's key comes from. Used by `kestrel auth list` and `kestrel doctor`.
pub fn print_sources() {
    for provider in keyed_providers() {
        let base_url = effective_base_url(provider, None);
        let mut source = key_source(provider, &base_url).unwrap_or_else(|| {
            match check_address(provider, &base_url) {
                Ok(()) => "no key".into(),
                Err(_) => format!(
                    "not set up (needs {})",
                    crate::llm::clouds::what_to_set(provider)
                ),
            }
        });
        if crate::llm::prefers_chatgpt(provider, &base_url) {
            source.push_str(", and a saved key that is not used now");
        } else if provider == ProviderKind::OpenAi
            && !source.starts_with("ChatGPT")
            && crate::openai_oauth::find(&base_url).is_some()
        {
            source.push_str(", and a sign-in with ChatGPT that is not used now");
        }
        println!("  {:<12} {source}", provider.as_str());
    }
    match credentials::list() {
        Ok(saved) => {
            let elsewhere = saved.iter().filter(|k| {
                let provider = match k.provider.as_str() {
                    crate::openai_oauth::OPENAI_OAUTH_ACCOUNT => Some(ProviderKind::OpenAi),
                    name => ProviderKind::from_prefix(name),
                };
                provider
                    .is_none_or(|p| effective_base_url(p, None).trim_end_matches('/') != k.base_url)
            });
            for k in elsewhere {
                println!(
                    "  {:<12} {} (only for {})",
                    k.provider, k.location, k.base_url
                );
            }
        }
        Err(e) => println!("  [error] {e:#}"),
    }
    if get_env_var("KESTREL_API_KEY").is_some() {
        println!(
            "  {:<12} KESTREL_API_KEY (used before the above)",
            "main model"
        );
    }
}

/// Asks for the key a model needs before the session starts. Returns true if one was saved.
pub fn prompt_for_key(provider: ProviderKind, base_url: Option<&str>) -> Result<bool> {
    let base_url = effective_base_url(provider, base_url);
    if let Err(why) = check_address(provider, &base_url) {
        println!("{why:#}");
        return Ok(false);
    }
    println!("There is no API key for {provider} yet. Input is hidden; press Esc to continue without one.");
    Ok(prompt_until_saved(provider, &base_url)?.is_some())
}

fn prompt_until_saved(
    provider: ProviderKind,
    base_url: &str,
) -> Result<Option<Vec<RemoteModelInfo>>> {
    loop {
        let Some(raw) = read_hidden(&format!("Paste your {provider} API key: "))? else {
            return Ok(None);
        };
        let outcome = credentials::clean_key(&raw)
            .and_then(|key| check_and_save(provider, base_url, &key, true));
        match outcome {
            Ok(Some(models)) => return Ok(Some(models)),
            Ok(None) => {}
            Err(e) => println!("{e:#}"),
        }
    }
}

/// What to do when no model is chosen yet, with a model for a key that is already there.
pub fn no_model_message() -> String {
    let ready = keyed_providers()
        .filter(|p| is_offered(*p))
        .find(|p| key_source(*p, &effective_base_url(*p, None)).is_some())
        .and_then(|p| first_model(p, &[]));
    match ready {
        Some(model) => format!(
            "No model is chosen yet. You have a key for {model}: add `--model {model}`, or put `default_model = \"{model}\"` in kestrel.toml"
        ),
        None => "No model is chosen yet. Start `kestrel` to choose one, or save a key with `kestrel auth login <provider>` and add `--model <provider>/<model>`. `kestrel models` lists them".into(),
    }
}

/// Friendly display name and API key creation URL shown in first-run onboarding (`6f`).
fn provider_onboarding_info(provider: ProviderKind) -> (&'static str, &'static str) {
    match provider.as_str() {
        "anthropic" => (
            "Anthropic (Claude)",
            "https://console.anthropic.com/settings/keys",
        ),
        "openai" => ("OpenAI (GPT)", "https://platform.openai.com/api-keys"),
        "gemini" => ("Google Gemini", "https://aistudio.google.com/apikey"),
        "deepseek" => ("DeepSeek", "https://platform.deepseek.com/api_keys"),
        "openrouter" => ("OpenRouter", "https://openrouter.ai/keys"),
        "grok" | "xai" => ("xAI (Grok)", "https://console.x.ai"),
        "nvidia" => ("NVIDIA NIM", "https://build.nvidia.com"),
        "meta" => ("Meta Llama", "https://llama.developer.meta.com"),
        other => (other, ""),
    }
}

/// First run: lets the user pick a provider, takes its key and makes one of its models the
/// default. Returns that model, or `None` to run the isolated offline demo.
pub fn first_run_setup(config_path: &std::path::Path) -> Result<Option<String>> {
    println!("Welcome to Kestrel. No model is set up yet. Which provider do you want to use?\n");
    let providers: Vec<ProviderKind> = keyed_providers().filter(|p| is_offered(*p)).collect();
    for (i, p) in providers.iter().enumerate() {
        let (label, url) = provider_onboarding_info(*p);
        let found = key_source(*p, &effective_base_url(*p, None))
            .map(|s| format!("  [key ready: {s}]"))
            .unwrap_or_else(|| {
                if url.is_empty() {
                    String::new()
                } else {
                    format!("  — get a key at {url}")
                }
            });
        println!("  {}. {:<20}{found}", i + 1, label);
    }
    let local = providers.len() + 1;
    println!("  {local}. Ollama (local)       — run models on this computer, no API key needed");
    let provider = loop {
        let prompt =
            format!("\nChoose 1–{local} (or press Enter to run the isolated offline demo): ");
        let answer = ask(&prompt)?;
        if answer.is_empty() {
            return Ok(None);
        }
        let by_number = answer
            .parse::<usize>()
            .ok()
            .and_then(|n| providers.get(n.checked_sub(1)?).copied());
        if answer == local.to_string() || answer.eq_ignore_ascii_case("ollama") {
            match local_model() {
                Ok(model) => return choose(config_path, model).map(Some),
                Err(why) => println!("{why}"),
            }
            continue;
        }
        match by_number.or_else(|| parse_provider(&answer).ok()) {
            Some(p) if providers.contains(&p) => break p,
            _ => println!("Please type a number from 1 to {local}, or press Enter for the demo."),
        }
    };
    let base_url = effective_base_url(provider, None);
    let live = if key_source(provider, &base_url).is_some() {
        Vec::new()
    } else if provider == ProviderKind::OpenAi {
        println!("\nHow would you like to connect OpenAI?");
        println!("  1. Sign in with ChatGPT (browser OAuth)");
        println!("  2. Sign in with ChatGPT (device code — SSH / headless)");
        println!("  3. Paste an OpenAI API key (https://platform.openai.com/api-keys)");
        let method = ask("Choose 1–3 [1]: ")?;
        match method.trim() {
            "" | "1" => {
                let cfg = crate::openai_oauth::OpenAiOAuthConfig::default();
                let saved = crate::openai_oauth::login_pkce(&base_url, &cfg)?;
                println!("Signed in with ChatGPT (saved in {}).", saved.location);
                Vec::new()
            }
            "2" => {
                let cfg = crate::openai_oauth::OpenAiOAuthConfig::default();
                let saved = crate::openai_oauth::login_device_code(&base_url, &cfg)?;
                println!("Signed in with ChatGPT (saved in {}).", saved.location);
                Vec::new()
            }
            _ => match prompt_until_saved(provider, &base_url)? {
                Some(models) => models,
                None => return Ok(None),
            },
        }
    } else {
        let (label, url) = provider_onboarding_info(provider);
        if !url.is_empty() {
            println!("Get an API key for {label} at: {url}");
        }
        match prompt_until_saved(provider, &base_url)? {
            Some(models) => models,
            None => return Ok(None),
        }
    };
    let Some(model) = first_model(provider, &live) else {
        return Ok(None);
    };
    choose(config_path, model).map(Some)
}

fn choose(config_path: &std::path::Path, model: String) -> Result<String> {
    HarnessConfig::set_default_model(config_path, &model)?;
    println!(
        "Using {model} from now on. Change it with `/model <model> --default`, or in {}.\n",
        config_path.display()
    );
    Ok(model)
}

/// The first model of Ollama that suits coding, or what to do to get one.
fn local_model() -> std::result::Result<String, String> {
    let provider = ProviderKind::Ollama;
    let models = crate::llm::list_provider_models(provider, &Default::default());
    let models = models.map_err(|_| {
        let place = effective_base_url(provider, None);
        format!(
            "Ollama does not answer at {place}. Install it from https://ollama.com, start it, and choose this again."
        )
    })?;
    let model = models.into_iter().find(|m| m.coding_suitable);
    model.map(|m| m.spec).ok_or_else(|| {
        "Ollama has no model for coding yet. Get one with `ollama pull <model>`, and choose this again.".into()
    })
}

/// The model to start with for a user who signed in to this provider and has not chosen one.
pub fn model_to_start_with(provider: ProviderKind) -> Option<String> {
    let live = crate::llm::list_provider_models(provider, &Default::default());
    first_model(provider, &live.unwrap_or_default())
}

/// Like [`starting_model`]. ChatGPT does not say what an account has, and not each plan has the
/// larger models.
fn first_model(provider: ProviderKind, live: &[RemoteModelInfo]) -> Option<String> {
    let base_url = effective_base_url(provider, None);
    match live.is_empty() && crate::llm::uses_chatgpt(provider, &Default::default(), &base_url) {
        true => Some("openai/gpt-6-luna".into()),
        false => starting_model(provider, live),
    }
}

/// Picks a curated model the account can use, else any coding model it can use.
fn starting_model(provider: ProviderKind, live: &[RemoteModelInfo]) -> Option<String> {
    let curated: Vec<&str> = builtin_model_catalog()
        .iter()
        .filter(|e| e.provider == provider)
        .map(|e| e.spec)
        .collect();
    curated
        .iter()
        .find(|spec| live.iter().any(|m| m.spec == **spec))
        .map(|s| s.to_string())
        .or_else(|| {
            live.iter()
                .find(|m| m.coding_suitable)
                .map(|m| m.spec.clone())
        })
        .or_else(|| curated.first().map(|s| s.to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn provider_names() {
        assert_eq!(parse_provider("claude").unwrap(), ProviderKind::Anthropic);
        for bad in ["ollama", "mock", "cmd", "nope"] {
            assert!(parse_provider(bad).is_err(), "{bad}");
        }
        assert_eq!(
            keyed_providers().filter(|p| p.as_str() == "openai").count(),
            1
        );
    }

    #[test]
    fn each_provider_has_a_model_to_start_with() {
        let own = |p: &ProviderKind| !p.is_cloud() && *p != ProviderKind::OpenAiCompatible;
        for provider in keyed_providers().filter(own) {
            assert!(starting_model(provider, &[]).is_some(), "{provider}");
        }
    }

    #[test]
    fn starting_model_prefers_what_the_account_has() {
        let live = |id: &str| RemoteModelInfo {
            id: id.into(),
            spec: format!("openai/{id}"),
            provider: ProviderKind::OpenAi,
            display_name: None,
            context_window: None,
            coding_suitable: true,
        };
        let pick = |m: &[RemoteModelInfo]| starting_model(ProviderKind::OpenAi, m).unwrap();
        assert_eq!(pick(&[]), "openai/gpt-6.2-sol");
        assert_eq!(
            pick(&[live("zzz"), live("gpt-6-luna")]),
            "openai/gpt-6-luna"
        );
        assert_eq!(pick(&[live("zzz")]), "openai/zzz");
    }
}
