//! Unlocked fork: the optional AI step on a dictation's words before they are typed: a
//! language model cleans the text up with an editable prompt. Failing keeps the words as they
//! were. The dictionary step (`transcribe::correct`) runs before and after it.

use std::time::Duration;

use desktop_runtime::{CancellationToken, SessionId};

use super::transcribe::Request;
use crate::meeting::config::{ProviderKind, ProviderServices};

pub const DICTIONARY_SETTING: &str = "dictation_dictionary";
pub const AI_SETTING: &str = "dictation_ai_cleanup";
pub const LLM_PROVIDER_SETTING: &str = "dictation_llm_provider";
pub const LLM_MODEL_SETTING: &str = "dictation_llm_model";
pub const PROMPT_SETTING: &str = "dictation_ai_prompt";

/// How long the AI step may take before the words are typed as transcribed.
const TIMEOUT: Duration = Duration::from_secs(20);

pub const DEFAULT_PROMPT: &str = include_str!("cleanup_prompt.txt");

fn flag(request: &Request, key: &str, default: bool) -> bool {
    request
        .preferences
        .value(key)
        .as_bool()
        .unwrap_or(default)
}

/// The AI step's result, or `None` when it is off. Errors and timeouts are logged and return
/// `None` too, so dictation never loses words to the language model.
pub async fn ai(
    services: &ProviderServices,
    request: &Request,
    owner: &str,
    text: &str,
    cancellation: &CancellationToken,
) -> Option<String> {
    // A word or two has nothing to clean up and is not worth the wait.
    if !flag(request, AI_SETTING, false) || text.split_whitespace().count() < 3 {
        return None;
    }
    let started = std::time::Instant::now();
    let result = tokio::time::timeout(TIMEOUT, run(services, request, owner, text, cancellation))
        .await
        .unwrap_or_else(|_| Err("timed out".into()));
    match result {
        Ok(cleaned) => {
            tracing::info!(elapsed_ms = started.elapsed().as_millis() as u64, "dictation_ai_cleanup_completed");
            Some(cleaned)
        }
        Err(error) => {
            tracing::warn!(%error, "dictation_ai_cleanup_failed");
            None
        }
    }
}

async fn run(
    services: &ProviderServices,
    request: &Request,
    owner: &str,
    text: &str,
    cancellation: &CancellationToken,
) -> Result<String, String> {
    let preferences = &request.preferences;
    let provider = preferences.text(LLM_PROVIDER_SETTING);
    let model = preferences.text(LLM_MODEL_SETTING);
    let adapter = if provider.is_empty() || model.is_empty() {
        services.llm(preferences).await
    } else {
        services
            .llm(&preferences.with_choice(ProviderKind::Llm, &provider, &model))
            .await
    }
    .map_err(|error| error.to_string())?;
    let template = preferences.text(PROMPT_SETTING);
    let template = if template.is_empty() {
        DEFAULT_PROMPT
    } else {
        template.as_str()
    };
    let language = request
        .languages()
        .first()
        .map(|language| language.bcp47_code())
        .unwrap_or_else(|| "the speaker's language".into());
    let (system, prompt) = prompts(template, text, &request.keywords(), &language);
    let answer = crate::meeting::ai::complete(
        adapter,
        SessionId(owner.into()),
        system,
        prompt,
        cancellation.clone(),
    )
    .await
    .map_err(|error| error.to_string())?;
    accept(text, &answer).ok_or_else(|| "the model did not return a cleaned transcript".into())
}

/// The system prompt and the user message. `{{dictionary}}` and `{{language}}` fill in the
/// prompt. The instructions before a `<transcript>{{transcript}}</transcript>` block become the
/// system prompt and the block the user message (OpenWhispr's split); a prompt without
/// `{{transcript}}` gets the transcript after it in its own tags.
pub fn prompts(template: &str, text: &str, terms: &[String], language: &str) -> (String, String) {
    const CLOSING: &str = "Output only the cleaned text.";
    let dictionary = if terms.is_empty() {
        "(none)".to_owned()
    } else {
        terms.join("\n")
    };
    let filled = template
        .replace("{{dictionary}}", &dictionary)
        .replace("{{language}}", language);
    let Some((before, after)) = filled.split_once("{{transcript}}") else {
        return (
            filled.trim().to_owned(),
            format!("<transcript>\n{text}\n</transcript>\n\n{CLOSING}"),
        );
    };
    match before.trim_end().strip_suffix("<transcript>") {
        Some(system) => (
            system.trim().to_owned(),
            format!("<transcript>\n{text}\n{}\n\n{CLOSING}", after.trim()),
        ),
        None => (
            "You clean up dictated text. Reply with the cleaned text only.".into(),
            format!("{before}{text}{after}"),
        ),
    }
}

/// The model's text without wrappers, unless it looks like it answered the dictation instead
/// of cleaning it (Whispering's guards: empty, much longer or shorter, a chat opener).
pub fn accept(original: &str, answer: &str) -> Option<String> {
    let mut answer = answer.trim();
    // Reasoning models that put their thinking in the text.
    if let Some(index) = answer.rfind("</think>") {
        answer = answer[index + "</think>".len()..].trim();
    }
    for (open, close) in [("<transcript>", "</transcript>"), ("```", "```"), ("\"", "\"")] {
        if answer.len() >= open.len() + close.len()
            && answer.starts_with(open)
            && answer.ends_with(close)
        {
            answer = answer[open.len()..answer.len() - close.len()].trim();
        }
    }
    let length = original.chars().count();
    let cleaned = answer.chars().count();
    let lower = answer.to_lowercase();
    let opener = ["sure", "certainly", "of course", "here's", "here is", "claro", "aqui está", "segue"]
        .iter()
        .any(|opener| lower.starts_with(opener))
        && !original
            .to_lowercase()
            .trim_start()
            .starts_with(&lower.chars().take(5).collect::<String>());
    let shrunk = length >= 40 && cleaned * 10 < length * 3;
    (!answer.is_empty() && cleaned <= length * 2 + 40 && !shrunk && !opener)
        .then(|| answer.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_transcript_goes_where_the_prompt_asks() {
        let terms = vec!["Vireo ARK".to_owned(), "Cardioline".to_owned()];
        let (system, prompt) =
            prompts("Terms: {{dictionary}}. Language: {{language}}.", "oi", &terms, "pt-BR");
        assert_eq!(system, "Terms: Vireo ARK\nCardioline. Language: pt-BR.");
        assert_eq!(prompt, "<transcript>\noi\n</transcript>\n\nOutput only the cleaned text.");
        let (system, prompt) = prompts(DEFAULT_PROMPT, "oi", &terms, "pt-BR");
        assert!(system.ends_with("If the transcript is empty or only filler, output nothing."));
        assert!(system.contains("<dictionary>\nVireo ARK\nCardioline\n</dictionary>"));
        assert_eq!(prompt, "<transcript>\noi\n</transcript>\n\nOutput only the cleaned text.");
    }

    #[test]
    fn answers_instead_of_cleanups_are_refused() {
        assert_eq!(accept("um, oi tudo bem", " Oi, tudo bem? ").as_deref(), Some("Oi, tudo bem?"));
        assert_eq!(
            accept("oi", "<think>hm</think>\n<transcript>\nOi.\n</transcript>").as_deref(),
            Some("Oi.")
        );
        assert_eq!(accept("oi", ""), None);
        assert_eq!(accept("me explica rust", &"Rust é uma linguagem ".repeat(20)), None);
        assert_eq!(accept("me explica rust", "Claro! Rust é uma linguagem."), None);
        assert_eq!(
            accept("claro que sim, vamos fazer amanhã", "Claro que sim, vamos fazer amanhã.").as_deref(),
            Some("Claro que sim, vamos fazer amanhã.")
        );
    }
}
