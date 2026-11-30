//! Unlocked fork: after a summary is generated, an untitled meeting gets a short title written
//! by the user's language model. Titles the user typed or that came from a calendar event are
//! never replaced, and any failure keeps the current title.

use std::{sync::Arc, time::Duration};

use desktop_runtime::{CancellationToken, Result, RuntimeHandle, SessionId, SessionSummary};
use serde_json::Value;

use crate::meeting::{ai::AiServices, model::failure, schedule::provisional_title};

/// The preference that turns automatic titles on (default on).
pub(super) const SETTING: &str = "auto_title_meetings";
const TIMEOUT: Duration = Duration::from_secs(60);
/// How much of the summary the prompt carries.
const SUMMARY_CHARS: usize = 6_000;
const MAX_WORDS: usize = 12;
const MAX_CHARS: usize = 90;

/// Whether `title` is empty, a placeholder, or the provisional "<App> · <day> · <time>" title
/// a recording gave an untitled note, so a generated title may replace it. The meeting name a
/// recording read from the call window is kept, like a calendar title.
pub(super) fn is_placeholder(title: &str) -> bool {
    provisional_title::is_untitled(title) || provisional_title::is_fallback(title)
}

const SYSTEM: &str = "You name meetings. Reply with only the meeting title: a short, specific, \
descriptive title of at most 8 words, written in the same language as the meeting summary. \
No quotes, no date, no trailing punctuation, no markdown, no explanation.";

fn prompt(summary: &str) -> String {
    let summary: String = summary.chars().take(SUMMARY_CHARS).collect();
    format!("Meeting summary:\n\n{summary}\n\nTitle:")
}

/// The model's reply as a title, or `None` when it is not usable as one.
pub(super) fn clean(reply: &str) -> Option<String> {
    // Reasoning models may inline their thinking.
    let reply = match reply.rfind("</think>") {
        Some(end) => &reply[end + "</think>".len()..],
        None => reply,
    };
    let line = reply.lines().map(str::trim).find(|line| !line.is_empty())?;
    let mut title = line.trim_start_matches(['#', '*', '-', '>', ' ']).trim();
    for prefix in ["title:", "título:", "titulo:", "meeting title:"] {
        if title.len() >= prefix.len()
            && title.is_char_boundary(prefix.len())
            && title[..prefix.len()].eq_ignore_ascii_case(prefix)
        {
            title = title[prefix.len()..].trim();
        }
    }
    let quotes = ['"', '\'', '`', '“', '”', '‘', '’', '«', '»', '*', '_'];
    let title = title
        .trim_matches(|c: char| quotes.contains(&c) || c.is_whitespace())
        .trim_end_matches(['.', ':', ';', ','])
        .trim_matches(|c: char| quotes.contains(&c) || c.is_whitespace());
    let title = title.split_whitespace().collect::<Vec<_>>().join(" ");
    let words = title.split(' ').count();
    if title.is_empty()
        || words > MAX_WORDS
        || title.chars().count() > MAX_CHARS
        || is_placeholder(&title)
        || !title.chars().any(char::is_alphanumeric)
    {
        return None;
    }
    Some(title)
}

/// Generates a title for `session` when the setting is on and its stored title is a
/// placeholder. Returns the stored session to rename and the new title.
pub(super) async fn generate(
    runtime: &RuntimeHandle,
    ai: &AiServices,
    session: SessionId,
    summary: String,
) -> Result<Option<(SessionSummary, Arc<str>)>> {
    let enabled = crate::meeting::config::preferences(runtime)
        .await
        .map(|settings| settings.value(SETTING) != &Value::Bool(false))
        .unwrap_or(true);
    if !enabled || summary.trim().is_empty() {
        return Ok(None);
    }
    let stored = runtime
        .open_session(session.clone(), CancellationToken::new())?
        .receive()
        .await?;
    if !is_placeholder(&stored.summary.title) {
        return Ok(None);
    }
    let observe: crate::meeting::ai::StreamObserver = Arc::new(|_| {});
    let reply = tokio::time::timeout(
        TIMEOUT,
        ai.generate(
            session,
            SYSTEM.into(),
            prompt(&summary),
            None,
            CancellationToken::new(),
            observe,
        ),
    )
    .await
    .map_err(|_| failure("Title generation timed out."))??;
    Ok(clean(&reply).map(|title| (stored.summary, title.into())))
}

/// Unlocked fork, for "Rename notes with AI": a title written from `text` (a summary, else a
/// memo or transcript excerpt) whatever the note's current title. `None` when the reply is
/// not usable as a title.
pub(super) async fn title_for(
    ai: &AiServices,
    session: SessionId,
    text: &str,
    cancellation: CancellationToken,
) -> Result<Option<String>> {
    if text.trim().is_empty() {
        return Ok(None);
    }
    let observe: crate::meeting::ai::StreamObserver = Arc::new(|_| {});
    let reply = tokio::time::timeout(
        TIMEOUT,
        ai.generate(
            session,
            SYSTEM.into(),
            prompt(text),
            None,
            cancellation,
            observe,
        ),
    )
    .await
    .map_err(|_| failure("Title generation timed out."))??;
    Ok(clean(&reply))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn placeholders_are_replaceable_and_real_titles_are_kept() {
        for title in [
            "",
            "  ",
            "Untitled",
            "untitled note",
            "Untitled meeting",
            "New note",
            "Teams · seg 30/11 · 13:24",
            "Teams · Mon 11/30 · 1:24 PM",
            "Reunião · lun 30/11 · 13:24",
        ] {
            assert!(is_placeholder(title), "{title:?}");
        }
        for title in [
            "Weekly sync",
            "Quarterly roadmap - design to marketing hand-off",
            "Pricing review with Acme",
            "Untitled project kickoff",
        ] {
            assert!(!is_placeholder(title), "{title:?}");
        }
    }

    #[test]
    fn cleans_model_replies() {
        assert_eq!(
            clean("\"Revisão do orçamento de marketing\"").as_deref(),
            Some("Revisão do orçamento de marketing")
        );
        assert_eq!(
            clean("Title: Q3 roadmap planning.\n\nThis title reflects...").as_deref(),
            Some("Q3 roadmap planning")
        );
        assert_eq!(
            clean("<think>The meeting covers hiring</think>\n## **Hiring plan for Q4**").as_deref(),
            Some("Hiring plan for Q4")
        );
        assert_eq!(
            clean("“Kickoff do projeto Atlas”").as_deref(),
            Some("Kickoff do projeto Atlas")
        );
    }

    #[test]
    fn rejects_unusable_replies() {
        assert_eq!(clean(""), None);
        assert_eq!(clean("  \n "), None);
        assert_eq!(clean("Untitled"), None);
        assert_eq!(clean("..."), None);
        assert_eq!(
            clean(
                "This meeting was about many different things including the budget and the hiring plan"
            ),
            None
        );
    }
}
