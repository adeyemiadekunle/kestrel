//! Which models the user can choose: those of the providers they signed in to, as far as each
//! provider says that it offers them to this account.

use super::capabilities::{ModelCapabilities, ModelSpec, ProviderKind};
use super::{
    effective_base_url, is_key_missing, key_problem, key_source, list_provider_models,
    RemoteModelInfo,
};
use crate::config::{CatalogItem, HarnessConfig};
use crate::turn::{self, StopSignal};
use std::collections::{BTreeMap, BTreeSet};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

type Then = Arc<dyn Fn() + Send + Sync>;
/// A provider, with the sign-in and the address that its answer is for.
type Place = (&'static str, String);

enum Answer {
    /// With what to do after it.
    Awaited(Vec<Then>),
    Models(Vec<RemoteModelInfo>),
}

static KNOWN: Mutex<BTreeMap<Place, Answer>> = Mutex::new(BTreeMap::new());
static CHANGES: AtomicUsize = AtomicUsize::new(0);
/// ChatGPT only tells when one is used.
static NOT_IN_CHATGPT: Mutex<BTreeSet<String>> = Mutex::new(BTreeSet::new());

/// Changes each time that a provider has answered.
pub(crate) fn changes() -> usize {
    CHANGES.load(Ordering::Relaxed)
}

pub(crate) fn not_in_chatgpt(model: &str) {
    NOT_IN_CHATGPT.lock().unwrap().insert(model.to_string());
    CHANGES.fetch_add(1, Ordering::Relaxed);
}

/// The providers that can be used now, each with what its answer depends on.
fn signed_in() -> Vec<(ProviderKind, Place)> {
    let place = |provider: ProviderKind| {
        let base_url = effective_base_url(provider, None);
        let source = match provider {
            // The same models as `OpenAi`.
            ProviderKind::OpenAiResponses | ProviderKind::Command | ProviderKind::Mock => None,
            ProviderKind::Ollama => Some(String::new()),
            _ => key_source(provider, &base_url),
        }?;
        // Each project has its own `.env` file.
        let project = turn::project().filter(|_| source.contains(".env"));
        let project = project.unwrap_or_default();
        let place = format!("{base_url} {source} {}", project.display());
        Some((provider, (provider.as_str(), place)))
    };
    let all = ProviderKind::all().iter().copied();
    all.filter_map(place).collect()
}

/// Asks each provider that has not answered yet, without waiting for it. `then` runs after each
/// answer. One whose key could not be read is left out until a request could read it: the system
/// would ask the user for it each time the list is shown.
pub(crate) fn refresh(then: impl Fn() + Send + Sync + 'static) {
    let then: Then = Arc::new(then);
    for (provider, place) in signed_in() {
        if key_problem(provider, &effective_base_url(provider, None)).is_some() {
            continue;
        }
        {
            let mut known = KNOWN.lock().unwrap();
            match known.get_mut(&place) {
                Some(Answer::Awaited(after)) => {
                    after.push(then.clone());
                    continue;
                }
                Some(Answer::Models(_)) => continue,
                None => known.insert(place.clone(), Answer::Awaited(vec![then.clone()])),
            };
        }
        let project = turn::project();
        std::thread::spawn(move || {
            let _project = turn::join(Some(StopSignal::for_project(project.as_deref())));
            let answer = match list_provider_models(provider, &Default::default()) {
                Ok(models) if !models.is_empty() => Some(models),
                // It is not running, or has no model yet.
                _ if provider == ProviderKind::Ollama => Some(Vec::new()),
                _ => None,
            };
            let mut known = KNOWN.lock().unwrap();
            let was = match answer {
                Some(models) => known.insert(place, Answer::Models(models)),
                // Asked again the next time.
                None => known.remove(&place),
            };
            drop(known);
            CHANGES.fetch_add(1, Ordering::Relaxed);
            if let Some(Answer::Awaited(after)) = was {
                after.iter().for_each(|then| then());
            }
        });
    }
}

/// Like [`models`], once the providers have answered. One that takes too long is not waited for.
pub(crate) fn models_asked(config: &HarnessConfig) -> Vec<CatalogItem> {
    refresh(|| ());
    let places = signed_in();
    let is_awaited = || {
        let known = KNOWN.lock().unwrap();
        let mut places = places.iter();
        places.any(|(_, place)| matches!(known.get(place), Some(Answer::Awaited(_))))
    };
    let end = Instant::now() + Duration::from_secs(5);
    while is_awaited() && Instant::now() < end {
        std::thread::sleep(Duration::from_millis(10));
    }
    models(config)
}

/// What the user can choose now: their own models, and those of the providers they signed in to.
/// The ones that Kestrel recommends come first. They stand alone until a provider has answered.
pub(crate) fn models(config: &HarnessConfig) -> Vec<CatalogItem> {
    let (mut shown, known_models): (Vec<_>, Vec<_>) =
        config.all_models().into_iter().partition(|m| m.is_custom);
    let ours = |provider| {
        let ours = known_models.iter().filter(move |m| m.provider == provider);
        ours.cloned().collect::<Vec<_>>()
    };
    let known = KNOWN.lock().unwrap();
    let mut others = Vec::new();
    let places = signed_in();
    for (provider, place) in &places {
        let answer = match known.get(place) {
            Some(Answer::Models(models)) => Some(models.as_slice()),
            _ => None,
        };
        let (ours, more) = pick(*provider, ours(*provider), answer);
        shown.extend(ours);
        others.extend(more);
    }
    // A program can give the key of its model itself.
    let (main, opts) = config.resolve_model_and_options(&config.default_model, None, None, None);
    let provider = ModelSpec::parse(&main).provider;
    let is_listed = places.iter().any(|(p, _)| *p == provider);
    if !is_listed && provider != ProviderKind::Mock && !is_key_missing(&main, &opts) {
        shown.extend(ours(provider));
    }
    shown.extend(others);
    shown
}

/// The recommended models that the user has, and the others.
fn pick(
    provider: ProviderKind,
    mut ours: Vec<CatalogItem>,
    answer: Option<&[RemoteModelInfo]>,
) -> (Vec<CatalogItem>, Vec<CatalogItem>) {
    let Some(offered) = answer else {
        if provider == ProviderKind::Ollama {
            return Default::default();
        }
        let source = key_source(provider, &effective_base_url(provider, None));
        if source.is_some_and(|source| source.starts_with("ChatGPT")) {
            let missing = NOT_IN_CHATGPT.lock().unwrap();
            ours.retain(|m| !missing.contains(ModelSpec::parse(&m.spec).model.as_str()));
        }
        return (ours, Vec::new());
    };
    ours.retain(|m| offered.iter().any(|o| o.spec == m.spec));
    let rules = crate::managed::rules();
    let family = ours.first().map(|m| m.family.clone());
    let family = family.unwrap_or_else(|| provider.to_string());
    let others = offered.iter().filter(|o| {
        o.coding_suitable
            && ours.iter().all(|m| m.spec != o.spec)
            && rules.check_name(&ModelSpec::parse(&o.spec)).is_ok()
    });
    let others = others
        .map(|o| CatalogItem {
            spec: o.spec.clone(),
            alias: None,
            provider,
            family: family.clone(),
            context_window: o.context_window.unwrap_or_else(|| {
                ModelCapabilities::infer(&ModelSpec::parse(&o.spec)).context_window
            }),
            notes: o.display_name.clone().unwrap_or_default(),
            is_custom: false,
        })
        .collect();
    (ours, others)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ours(provider: ProviderKind) -> Vec<CatalogItem> {
        let all = HarnessConfig::default().all_models().into_iter();
        all.filter(|m| m.provider == provider).collect()
    }

    fn offers(id: &str, coding_suitable: bool) -> RemoteModelInfo {
        RemoteModelInfo {
            id: id.into(),
            spec: format!("openai/{id}"),
            provider: ProviderKind::OpenAi,
            display_name: None,
            context_window: None,
            coding_suitable,
        }
    }

    #[test]
    fn only_what_the_account_has_is_shown_and_known_models_come_first() {
        let answer = [
            offers("gpt-new", true),
            offers("gpt-6-luna", true),
            offers("tts-1", false),
        ];
        let shown = pick(
            ProviderKind::OpenAi,
            ours(ProviderKind::OpenAi),
            Some(&answer),
        );
        let names = |all: &[CatalogItem]| all.iter().map(|m| m.spec.clone()).collect::<Vec<_>>();
        assert_eq!(names(&shown.0), ["openai/gpt-6-luna"]);
        assert_eq!(names(&shown.1), ["openai/gpt-new"]);
    }

    #[test]
    fn without_an_answer_the_known_models_stay_but_not_those_of_ollama() {
        let anthropic = ours(ProviderKind::Anthropic);
        let count = anthropic.len();
        let shown = pick(ProviderKind::Anthropic, anthropic, None);
        assert_eq!((shown.0.len(), shown.1.len()), (count, 0));
        let ollama = ours(ProviderKind::Ollama);
        assert!(!ollama.is_empty());
        assert!(pick(ProviderKind::Ollama, ollama, None).0.is_empty());
    }
}
