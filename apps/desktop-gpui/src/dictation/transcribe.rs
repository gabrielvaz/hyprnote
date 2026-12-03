//! Turns a finished recording into text the way shipping's `useRunBatch` does for dictation:
//! the selected speech-to-text provider when it can batch the spoken languages, otherwise Pro
//! cloud transcription or the on-device model. Dictionary terms are the only keywords.

use std::{path::Path, sync::Arc};

use anlg_listener2_core::{BatchEvent, BatchParams, BatchProvider, BatchRuntime, run_batch};
use desktop_runtime::{CancellationToken, Result, ServiceError};
use owhisper_interface::batch::Response;

use super::preview::PreviewConfig;
use crate::meeting::config::{
    Preferences, ProviderKind, ProviderServices, batch_provider, is_local, normalize_keywords,
};

fn failed(message: impl Into<String>) -> ServiceError {
    ServiceError::Failed(message.into().into())
}

#[derive(Clone, Debug)]
pub struct Target {
    pub provider: BatchProvider,
    pub model: String,
    pub base_url: String,
    pub api_key: String,
    /// Set when the fallback replaced the selected provider: shipping's "Using a batch
    /// transcription provider" description.
    pub replaced: Option<String>,
}

impl Target {
    fn same(&self, other: &Self) -> bool {
        std::mem::discriminant(&self.provider) == std::mem::discriminant(&other.provider)
            && self.model == other.model
    }
}

/// The selected provider as batch transcription sees it.
pub struct Selected {
    pub target: Option<Target>,
    pub label: String,
    /// It can transcribe the spoken languages on this platform.
    pub supported: bool,
    /// An on-device model this platform cannot run.
    pub unavailable_here: bool,
}

/// Shipping's batch target choice; `fallback` is Pro cloud or the on-device model.
pub fn choose(selected: Selected, fallback: Option<Target>) -> Result<Target> {
    let use_selected = selected.supported
        || fallback
            .as_ref()
            .zip(selected.target.as_ref())
            .is_some_and(|(fallback, target)| fallback.same(target));
    let target = if use_selected {
        selected.target.clone().or(fallback)
    } else {
        fallback.map(|fallback| Target {
            replaced: Some(format!(
                "{} is not available for batch transcription. Using {} instead.",
                selected.label,
                match fallback.provider {
                    BatchProvider::Anarlog => "Pro cloud transcription",
                    _ => "Soniqo batch transcription",
                }
            )),
            ..fallback
        })
    };
    target.ok_or_else(|| {
        failed(if selected.target.is_some() && !selected.unavailable_here {
            format!(
                "{} is not available for batch transcription with the selected languages. Choose languages it supports, or configure another speech-to-text provider.",
                selected.label
            )
        } else {
            format!(
                "{} is not available for batch transcription on this platform. Configure a batch-capable speech-to-text provider.",
                selected.label
            )
        })
    })
}

pub const STT_SETTING: &str = "dictation_stt";

const LOCAL_AVAILABLE: bool = cfg!(all(target_os = "macos", target_arch = "aarch64"));

fn language_provider(provider: &str) -> &str {
    match provider {
        "local_file" => "anarlog",
        "custom" | "cloudflare_workers_ai" => "deepgram",
        "apple_speech" => "apple-speech",
        provider => provider,
    }
}

/// Settings dictation reads when it starts.
pub struct Request {
    pub preferences: Preferences,
    /// Unlocked fork: the user picked a transcription model for dictation in its settings.
    chosen: bool,
}

impl Request {
    /// The meeting transcription model as chosen, for uploaded recordings.
    pub fn meeting(preferences: Preferences) -> Self {
        Self {
            preferences,
            chosen: true,
        }
    }

    /// Unlocked fork: `dictation_stt` ("provider:model") replaces the meeting transcription
    /// model for dictation; empty keeps it.
    pub fn new(preferences: Preferences) -> Self {
        let choice = preferences.text(STT_SETTING);
        match choice.split_once(':') {
            Some((provider, model)) if !provider.is_empty() && !model.is_empty() => Self {
                preferences: preferences.with_choice(ProviderKind::Stt, provider, model),
                chosen: true,
            },
            _ => Self {
                preferences,
                chosen: false,
            },
        }
    }

    pub fn keywords(&self) -> Vec<String> {
        let mut keywords = self
            .preferences
            .strings("personalization_dictionary_terms")
            .unwrap_or_default();
        normalize_keywords(&mut keywords);
        keywords
    }

    /// Unlocked fork: the languages dictation transcribes in. "Main language" (the default)
    /// sends only the main language, so a provider never switches language mid-sentence;
    /// "Automatic" sends every spoken language and lets the provider detect it.
    pub fn languages(&self) -> Vec<anlg_language::Language> {
        let all = self.preferences.languages().unwrap_or_default();
        dictation_languages(&self.preferences.text("dictation_language"), all)
    }

    /// Whether the provider picks among several languages. The words then come from one
    /// transcription of the whole recording, which detects one language for all of it,
    /// instead of the live preview, which can switch language word by word.
    pub fn detects_language(&self) -> bool {
        self.languages().len() > 1
    }
}

/// Unlocked fork: `dictation_language` is "auto" (every spoken language) or anything else for
/// the main language only (the first of `all`, which starts with the main language).
pub fn dictation_languages(
    setting: &str,
    all: Vec<anlg_language::Language>,
) -> Vec<anlg_language::Language> {
    if setting.trim() == "auto" {
        all
    } else {
        all.into_iter().take(1).collect()
    }
}

/// The live preview, or `None` when none can run: the selected provider has no realtime
/// connection here (a local Soniqo model, for instance). Unlocked fork: with the experimental
/// `live_preview_apple_speech` setting on, on-device Apple Speech previews the main language
/// instead when the selected model cannot stream it.
pub async fn preview(services: &ProviderServices, request: &Request) -> Option<PreviewConfig> {
    let languages = request.languages();
    let connection = services
        .connection(&request.preferences, ProviderKind::Stt, false)
        .await
        .ok()
        .filter(|connection| super::preview::streams(&connection.provider, &connection.base_url));
    let apple_speech = request
        .preferences
        .value("live_preview_apple_speech")
        .as_bool()
        == Some(true);
    let streams_language = connection.as_ref().is_some_and(|connection| {
        anlg_listener2_core::is_supported_languages_live(
            language_provider(&connection.provider),
            Some(&connection.model),
            &languages,
        )
        .unwrap_or(true)
    });
    if apple_speech
        && !streams_language
        && let Some(preview) = apple_speech_preview(&languages).await
    {
        return Some(preview);
    }
    let connection = connection?;
    Some(PreviewConfig {
        provider: connection.provider,
        base_url: connection.base_url,
        api_key: connection.api_key,
        params: owhisper_interface::ListenParams {
            model: Some(connection.model),
            channels: 1,
            sample_rate: super::recorder::SAMPLE_RATE,
            languages,
            keywords: request.keywords(),
            num_speakers: Some(1),
            ..Default::default()
        },
        apple_speech: None,
    })
}

/// The meeting's Apple Speech preview rules for dictation: macOS 26, the main language added
/// in System Settings and its assets installed (a download starts for the next dictation).
async fn apple_speech_preview(languages: &[anlg_language::Language]) -> Option<PreviewConfig> {
    use anlg_transcribe_speechanalyzer as apple;

    let locale = apple_speech_locale(languages).await?;
    Some(PreviewConfig {
        provider: "apple_speech".into(),
        base_url: apple::LOCAL_BASE_URL.into(),
        api_key: String::new(),
        params: owhisper_interface::ListenParams {
            model: Some(apple::MODEL_ID.into()),
            channels: 1,
            sample_rate: super::recorder::SAMPLE_RATE,
            num_speakers: Some(1),
            ..Default::default()
        },
        apple_speech: Some(locale),
    })
}

/// The Apple Speech locale for the main language, once its assets are installed.
async fn apple_speech_locale(languages: &[anlg_language::Language]) -> Option<String> {
    use anlg_transcribe_speechanalyzer as apple;

    let primary = languages.first()?.clone();
    let locale = tokio::task::spawn_blocking(move || {
        if !apple::AppleSpeechModel::Default.is_available_on_current_platform() {
            return None;
        }
        let locale = apple::resolve_session_locale(std::slice::from_ref(&primary))?;
        match apple::model_download_state(&locale) {
            Ok(state) if state.status == "ready" => Some(locale),
            Ok(state) => {
                if state.status != "downloading"
                    && let Err(error) = apple::start_model_download(&locale)
                {
                    tracing::warn!(%error, "dictation_apple_speech_download_failed");
                }
                None
            }
            Err(error) => {
                tracing::warn!(%error, "dictation_apple_speech_state_failed");
                None
            }
        }
    })
    .await
    .ok()
    .flatten()?;
    Some(locale)
}

/// Unlocked fork: Parakeet Batch decides the language stretch by stretch and drifts into
/// English (or translates) in the middle of Portuguese speech, whatever the hint. For a main
/// language other than English, on-device Apple Speech locked to that language transcribes the
/// dictation instead once its assets are installed; otherwise Parakeet stays.
async fn lock_language(
    target: Target,
    languages: Vec<anlg_language::Language>,
) -> (Target, Vec<anlg_language::Language>) {
    use anlg_transcribe_speechanalyzer as apple;

    let parakeet = matches!(target.provider, BatchProvider::Soniqo);
    let english = languages
        .first()
        .is_none_or(|language| language.iso639() == anlg_language::ISO639::En);
    // "Automatic" language detection (several languages) is the user's call; keep it.
    if !parakeet || english || languages.len() > 1 || apple_speech_locale(&languages).await.is_none() {
        return (target, languages);
    }
    let target = Target {
        provider: BatchProvider::AppleSpeech,
        model: apple::MODEL_ID.into(),
        base_url: apple::LOCAL_BASE_URL.into(),
        api_key: String::new(),
        replaced: None,
    };
    (target, languages.into_iter().take(1).collect())
}

pub(crate) async fn target(services: &ProviderServices, request: &Request) -> Result<Target> {
    let preferences = &request.preferences;
    let provider = preferences.text("current_stt_provider");
    let model = preferences.text("current_stt_model");
    let label = if model.is_empty() && provider.is_empty() {
        "the selected speech-to-text provider".to_owned()
    } else if model.is_empty() {
        provider.clone()
    } else {
        model.clone()
    };
    let unavailable_here = is_local(&provider, &model) && !LOCAL_AVAILABLE;
    let batch = batch_provider(&provider, &model).ok();
    let target = match (&batch, unavailable_here) {
        (Some(batch), false) => services
            .connection(preferences, ProviderKind::Stt, true)
            .await
            .ok()
            .map(|connection| Target {
                provider: batch.clone(),
                model: connection.model,
                base_url: connection.base_url,
                api_key: connection.api_key,
                replaced: None,
            }),
        _ => None,
    };
    let supported = target.is_some()
        && anlg_listener2_core::is_supported_languages_batch(
            language_provider(&provider),
            Some(&model),
            &request.languages(),
        )
        .unwrap_or(true);
    let cloud = (services.cloud)()
        .await
        .ok()
        .filter(|access| access.is_paid && !access.access_token.is_empty());
    let fallback = match cloud {
        Some(access) => Some(Target {
            provider: BatchProvider::Anarlog,
            model: "cloud".into(),
            base_url: format!("{}/stt", services.api_url.trim_end_matches('/')),
            api_key: access.access_token,
            replaced: None,
        }),
        None if LOCAL_AVAILABLE => Some(Target {
            provider: BatchProvider::Soniqo,
            model: "soniqo-parakeet-batch".into(),
            base_url: "soniqo://local".into(),
            api_key: String::new(),
            replaced: None,
        }),
        None => None,
    };
    choose(
        Selected {
            target,
            label,
            supported,
            unavailable_here,
        },
        fallback,
    )
}

struct Batch(CancellationToken);

impl BatchRuntime for Batch {
    fn emit(&self, _: BatchEvent) {}
    fn is_cancelled(&self) -> bool {
        self.0.is_cancelled()
    }
}

pub async fn transcribe(
    services: &ProviderServices,
    request: &Request,
    owner: &str,
    path: &Path,
    cancellation: CancellationToken,
) -> Result<String> {
    let target = target(services, request).await?;
    // A transcription model picked for dictation is used as is.
    let (target, languages) = if request.chosen {
        (target, request.languages())
    } else {
        lock_language(target, request.languages()).await
    };
    tracing::info!(provider = ?target.provider, model = %target.model, "dictation_batch_target");
    let params = BatchParams {
        session_id: owner.into(),
        provider: target.provider,
        file_path: path
            .to_str()
            .ok_or_else(|| failed("Audio path is not valid UTF-8."))?
            .into(),
        model: Some(target.model),
        base_url: target.base_url,
        api_key: target.api_key,
        languages,
        keywords: request.keywords(),
        num_speakers: Some(1),
        min_speakers: None,
        max_speakers: None,
        known_speakers: Vec::new(),
        speaker_identification: None,
    };
    let output = tokio::select! {
        _ = cancellation.cancelled() => return Err(ServiceError::Cancelled),
        result = run_batch(Arc::new(Batch(cancellation.clone())), params) => {
            result.map_err(|error| failed(error.to_string()))?
        }
    };
    // Unlocked fork: engines that ignore keywords spell dictionary terms by ear.
    Ok(correct(request, &text(&output.response)))
}

/// Unlocked fork: the dictionary's spellings applied to dictated text.
/// Off with the dictation page's "Fix dictionary words" switch.
pub fn correct(request: &Request, text: &str) -> String {
    let on = request
        .preferences
        .value(super::cleanup::DICTIONARY_SETTING)
        .as_bool()
        .unwrap_or(true);
    if !on {
        return text.to_owned();
    }
    crate::meeting::dictionary::correct_text(
        text,
        &anlg_transcript::dictionary::Dictionary::new(request.keywords()),
        &crate::meeting::dictionary::SpellGuard::new(&request.languages()),
    )
}

/// The recording's words in spoken order as one line.
pub fn text(response: &Response) -> String {
    let mut words: Vec<_> = response
        .results
        .channels
        .iter()
        .filter_map(|channel| channel.alternatives.first())
        .flat_map(|alternative| alternative.words.iter())
        .collect();
    words.sort_by(|a, b| a.start.total_cmp(&b.start));
    words
        .iter()
        .map(|word| word.punctuated_word.as_deref().unwrap_or(&word.word))
        .collect::<Vec<_>>()
        .join(" ")
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn target(provider: BatchProvider, model: &str) -> Target {
        Target {
            provider,
            model: model.into(),
            base_url: "https://example.test".into(),
            api_key: "key".into(),
            replaced: None,
        }
    }

    fn selected(target: Option<Target>, supported: bool) -> Selected {
        Selected {
            target,
            label: "nova-3".into(),
            supported,
            unavailable_here: false,
        }
    }

    #[test]
    fn dictation_uses_only_the_main_language_unless_automatic() {
        let all: Vec<anlg_language::Language> =
            vec!["pt-BR".parse().unwrap(), "en".parse().unwrap()];
        assert_eq!(dictation_languages("main", all.clone()).len(), 1);
        assert_eq!(dictation_languages("", all.clone()).len(), 1);
        assert_eq!(
            dictation_languages("main", all.clone())[0].iso639(),
            all[0].iso639()
        );
        assert_eq!(dictation_languages("auto", all.clone()).len(), 2);
        assert!(dictation_languages("auto", Vec::new()).is_empty());
    }

    #[test]
    fn the_selected_provider_is_used_only_when_it_supports_the_languages() {
        let deepgram = target(BatchProvider::Deepgram, "nova-3");
        let cloud = target(BatchProvider::Anarlog, "cloud");
        let model = |target: Result<Target>| target.unwrap().model;
        assert_eq!(
            model(choose(
                selected(Some(deepgram.clone()), true),
                Some(cloud.clone())
            )),
            "nova-3"
        );
        let replaced =
            choose(selected(Some(deepgram.clone()), false), Some(cloud.clone())).unwrap();
        assert_eq!(replaced.model, "cloud");
        assert_eq!(
            replaced.replaced.as_deref(),
            Some(
                "nova-3 is not available for batch transcription. Using Pro cloud transcription instead."
            )
        );
        assert_eq!(model(choose(selected(None, false), Some(cloud))), "cloud");
        let error = choose(selected(Some(deepgram), false), None).unwrap_err();
        assert!(error.to_string().contains(
            "nova-3 is not available for batch transcription with the selected languages"
        ));
        let mut local = selected(Some(target(BatchProvider::Soniqo, "soniqo-x")), false);
        local.unavailable_here = true;
        assert!(
            choose(local, None)
                .unwrap_err()
                .to_string()
                .contains("on this platform")
        );
    }

    #[test]
    fn words_are_joined_in_spoken_order() {
        let response: Response = serde_json::from_value(serde_json::json!({
            "metadata": {},
            "results": {"channels": [{"alternatives": [{
                "transcript": "",
                "confidence": 1.0,
                "words": [
                    {"word": "world", "punctuated_word": "world.", "start": 0.6, "end": 0.9, "confidence": 1.0, "speaker": null},
                    {"word": "hello", "punctuated_word": "Hello", "start": 0.1, "end": 0.5, "confidence": 1.0, "speaker": null},
                    {"word": " ", "start": 0.55, "end": 0.56, "confidence": 1.0, "speaker": null}
                ]
            }]}]}
        }))
        .unwrap();
        assert_eq!(text(&response), "Hello world.");
    }
}
