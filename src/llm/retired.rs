//! Models that nobody should start with any more. They are not offered, but can still be named for as
//! long as their provider answers.

use super::capabilities::ProviderKind;
use serde_json::Value;
use std::time::{SystemTime, UNIX_EPOCH};

/// Of which the end has come or was announced, as of January 1, 2027. `*` stands for any ending.
///
/// - <https://developers.openai.com/api/docs/deprecations>
/// - <https://platform.claude.com/docs/en/about-claude/model-deprecations>
/// - <https://ai.google.dev/gemini-api/docs/deprecations>
/// - <https://docs.x.ai/developers/migration/may-15-retirement>
/// - <https://api-docs.deepseek.com/updates>
const RETIRED: &[(ProviderKind, &[&str])] = &[
    (
        ProviderKind::OpenAi,
        &[
            "babbage*",
            "chatgpt-4o*",
            "codex-mini*",
            "davinci*",
            "gpt-3.5*",
            "gpt-4*",
            "gpt-5",
            "gpt-5-chat*",
            "gpt-5-codex*",
            "gpt-5-mini",
            "gpt-5-nano",
            "gpt-5-pro",
            "gpt-5.1*",
            "gpt-5.2-chat*",
            "gpt-5.2-codex",
            "gpt-5.3-chat*",
            "gpt-5.3-codex",
            "gpt-5.4-cyber",
            "gpt-5.4-nano",
            "gpt-5.5-cyber-preview",
            "o1*",
            "o3*",
            "o4*",
        ],
    ),
    (
        ProviderKind::Anthropic,
        &[
            "claude-2*",
            "claude-3*",
            "claude-mythos-preview",
            "claude-opus-4",
            "claude-opus-4-0",
            "claude-opus-4-1",
            "claude-opus-4-5",
            "claude-sonnet-4",
            "claude-sonnet-4-0",
            "claude-sonnet-4-5",
        ],
    ),
    (
        ProviderKind::Gemini,
        &[
            "gemini-1*",
            "gemini-2.0*",
            "gemini-2.5-flash",
            "gemini-2.5-flash-lite-preview*",
            "gemini-2.5-flash-preview*",
            "gemini-2.5-pro*",
            "gemini-3-pro-preview",
            "gemini-3.1-flash-lite*",
            "gemini-3.5-flash",
            "gemini-3.7-flash",
            "gemini-4-argon",
        ],
    ),
    (
        ProviderKind::Xai,
        &[
            "grok-2*",
            "grok-3*",
            "grok-4",
            "grok-4-0709",
            "grok-4-1-fast*",
            "grok-4-fast*",
            "grok-code-fast*",
        ],
    ),
    (
        ProviderKind::DeepSeek,
        &["deepseek-chat", "deepseek-reasoner", "deepseek-v4-flash*"],
    ),
];

/// Older ones have several successors, also where nobody announces an end.
const OLD: u64 = 548 * 24 * 60 * 60;

/// The same model as another one, as it was on a day: `gpt-5.5-2026-04-23` is `gpt-5.5`.
pub(super) fn without_day(id: &str) -> Option<&str> {
    let ends = |len: usize, dashes: &[usize]| {
        let (rest, day) = id.split_at_checked(id.len().checked_sub(len)?)?;
        let is_day = day
            .char_indices()
            .all(|(at, c)| match dashes.contains(&at) {
                true => c == '-',
                false => c.is_ascii_digit(),
            });
        is_day.then_some(rest)
    };
    ends(11, &[0, 5, 8]).or_else(|| ends(9, &[0]))
}

/// Whether its provider has announced the end of this model.
pub(super) fn is_retired(provider: ProviderKind, id: &str) -> bool {
    let id = id.split(':').next().unwrap_or(id);
    let (provider, name) = match (provider, id.split_once('/')) {
        // It passes these on to who made them.
        (ProviderKind::OpenRouter, Some((maker, name))) => match maker {
            "openai" => (ProviderKind::OpenAi, name),
            "anthropic" => (ProviderKind::Anthropic, name),
            "google" => (ProviderKind::Gemini, name),
            "x-ai" => (ProviderKind::Xai, name),
            _ => return false,
        },
        _ => (provider, id),
    };
    // OpenRouter writes `claude-opus-4.5`.
    let name = without_day(name).unwrap_or(name).replace('.', "-");
    let mut names = RETIRED.iter().filter(|(p, _)| *p == provider);
    names.any(|(_, names)| {
        names.iter().any(|retired| {
            let retired = retired.replace('.', "-");
            match retired.strip_suffix('*') {
                Some(start) => name.starts_with(start),
                None => name == retired,
            }
        })
    })
}

/// Whether the provider's own list says that a model ends, or that it is old.
pub(super) fn is_outdated(provider: ProviderKind, id: &str, item: &Value) -> bool {
    // Others give no useful time there.
    let is_dated = matches!(provider, ProviderKind::OpenAi | ProviderKind::OpenRouter);
    // OpenRouter's own entries choose among the newest models.
    if !is_dated || id.starts_with("openrouter/") {
        return false;
    }
    let now = SystemTime::now().duration_since(UNIX_EPOCH);
    let now = now.map_or(0, |now| now.as_secs());
    let created = item.get("created").and_then(Value::as_u64);
    item.get("expiration_date")
        .is_some_and(|day| !day.is_null())
        || created.is_some_and(|at| at > 0 && at + OLD < now)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::llm::capabilities::{builtin_model_catalog, ModelSpec};
    use serde_json::json;

    #[test]
    fn nothing_that_kestrel_recommends_is_retired() {
        for entry in builtin_model_catalog() {
            let model = ModelSpec::parse(entry.spec).model;
            assert!(!is_retired(entry.provider, &model), "{}", entry.spec);
        }
    }

    #[test]
    fn retired_models_are_known_by_all_their_names() {
        use ProviderKind::{Anthropic, Azure, DeepSeek, Gemini, OpenAi, OpenRouter, Xai};
        for (provider, id) in [
            (OpenAi, "gpt-4o-mini"),
            (OpenAi, "gpt-4.1-2025-04-14"),
            (OpenAi, "gpt-5-2025-08-07"),
            (OpenAi, "o3"),
            (Anthropic, "claude-sonnet-4-5-20250929"),
            (Gemini, "gemini-2.5-pro"),
            (Xai, "grok-4-0709"),
            (DeepSeek, "deepseek-chat"),
            (OpenRouter, "openai/gpt-4o-mini"),
            (OpenRouter, "anthropic/claude-opus-4.1"),
            (OpenRouter, "google/gemini-3.5-flash:free"),
        ] {
            assert!(is_retired(provider, id), "{id}");
        }
        for (provider, id) in [
            (OpenAi, "gpt-5.2"),
            (OpenAi, "gpt-5.4-mini"),
            (OpenAi, "gpt-5.5-2026-04-23"),
            (OpenAi, "gpt-oss-120b"),
            (Anthropic, "claude-haiku-4-5-20251001"),
            (Anthropic, "claude-opus-4-6"),
            (Gemini, "gemini-2.5-flash-lite"),
            (Gemini, "gemini-3.5-flash-lite"),
            (Xai, "grok-4.3"),
            // Others run it too.
            (OpenRouter, "deepseek/deepseek-v4-flash"),
            // It keeps models on its own terms.
            (Azure, "gpt-4o"),
        ] {
            assert!(!is_retired(provider, id), "{id}");
        }
    }

    #[test]
    fn old_models_and_those_with_an_end_are_outdated() {
        let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap();
        let (new, old) = (now.as_secs() - 1000, now.as_secs() - OLD - 1000);
        let is_outdated = |id, item| is_outdated(ProviderKind::OpenRouter, id, &item);
        assert!(!is_outdated("a/b", json!({})));
        assert!(!is_outdated(
            "a/b",
            json!({ "created": new, "expiration_date": null })
        ));
        assert!(is_outdated(
            "a/b",
            json!({ "created": new, "expiration_date": "2027-01-28" })
        ));
        assert!(is_outdated("a/b", json!({ "created": old })));
        assert!(!is_outdated("openrouter/auto", json!({ "created": old })));
    }
}
