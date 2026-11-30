//! Unlocked fork: "Keep this short recording?" after a meeting recording that was probably
//! started by mistake or left open.
//!
//! When a capture ends (the Stop button, the sidebar, the companion, auto-stop or the tray all
//! end in the application's capture-idle tick), the application hands the recording's length
//! to [`WorkspaceView::capture_recorded`]. Its summary is held by
//! [`Uploads`](crate::meeting::upload::Uploads) until the final transcript lands (after the
//! batch pass of a live-preview capture), which emits `CaptureTranscribed`. Then the length
//! and the transcript's words decide: a recording of at most [`SHORT_RECORDING_SECS`] seconds
//! or with fewer than [`SHORT_RECORDING_WORDS`] words asks whether to keep it. Until it is
//! answered the automatic summary (then AI title and summary-ready automations, like Notion)
//! and the "After the meeting ends" automations wait; "Keep" or dismissing the dialog runs
//! them, "Delete" skips them and deletes the note through the undoable delete.
//!
//! A note that already held an earlier recording is never offered for deletion: the short
//! part belongs to a resumed meeting. When the note has the user's own notes (memo text,
//! images or attachments), the dialog says they will be deleted too; the delete can still be
//! undone from its toast.

use std::{
    collections::{HashMap, VecDeque},
    time::Duration,
};

use desktop_runtime::{Result, RuntimeHandle, SessionId};
use gpui::{AnyElement, Context, Window, div, prelude::*, px};
use serde_json::{Value, json};

use super::shell::WorkspaceView;
use crate::{
    meeting::{model::failure, upload::Uploads},
    ui::{a11y::Accessible, theme::theme},
};

/// A recording this long or shorter is offered for deletion.
pub const SHORT_RECORDING_SECS: u64 = 30;
/// A final transcript with fewer words is offered for deletion.
pub const SHORT_RECORDING_WORDS: usize = 10;
/// How long before this app noticed the capture its own transcript row may have been created.
const EARLIER_SLACK_MS: i64 = 10_000;

/// What is known about a finished recording once its final transcript is in.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Facts {
    /// The recording's length; `None` when this app did not see it start.
    pub seconds: Option<u64>,
    /// Words across the note's transcripts.
    pub words: usize,
    /// The note has the user's own memo content or attachments.
    pub notes: bool,
    /// The note already held a transcript from before this recording.
    pub earlier: bool,
}

/// The open question for one recording.
#[derive(Clone, Debug, PartialEq)]
pub struct Prompt {
    pub session: SessionId,
    pub seconds: Option<u64>,
    pub words: usize,
    pub notes: bool,
}

/// Whether a recording counts as very short.
pub fn is_short(seconds: Option<u64>, words: usize) -> bool {
    seconds.is_some_and(|seconds| seconds <= SHORT_RECORDING_SECS) || words < SHORT_RECORDING_WORDS
}

/// The question to ask about a finished recording, if any.
pub fn decide(session: SessionId, facts: &Facts) -> Option<Prompt> {
    (!facts.earlier && is_short(facts.seconds, facts.words)).then(|| Prompt {
        session,
        seconds: facts.seconds,
        words: facts.words,
        notes: facts.notes,
    })
}

fn plural(count: u64, one: &str, many: &str) -> String {
    format!("{count} {}", if count == 1 { one } else { many })
}

/// The dialog's explanation.
pub fn description(prompt: &Prompt) -> String {
    let words = plural(prompt.words as u64, "word", "words");
    let mut text = match prompt.seconds {
        Some(seconds) => format!(
            "It's only {} and {words}.",
            plural(seconds, "second", "seconds")
        ),
        None => format!("It has only {words}."),
    };
    text.push_str(" It may have been started by mistake or left open.");
    if prompt.notes {
        text.push_str(" Your notes will be deleted too.");
    }
    text
}

/// Words in stored `words_json` values; a word's text may hold more than one.
fn count_words<'a>(transcripts: impl IntoIterator<Item = &'a str>) -> usize {
    transcripts
        .into_iter()
        .filter_map(|json| serde_json::from_str::<Vec<Value>>(json).ok())
        .flatten()
        .filter_map(|word| {
            word["text"]
                .as_str()
                .map(|text| text.split_whitespace().count())
        })
        .sum()
}

/// Whether a stored memo holds anything the user wrote or added. Any node beyond empty text
/// structure (an image, a snapshot, a mention) counts, so an unknown node errs on "has notes".
fn memo_has_content(body: &str) -> bool {
    const STRUCTURE: [&str; 13] = [
        "doc",
        "paragraph",
        "heading",
        "text",
        "hardBreak",
        "bulletList",
        "orderedList",
        "listItem",
        "taskList",
        "taskItem",
        "blockquote",
        "codeBlock",
        "horizontalRule",
    ];
    fn walk(node: &Value) -> bool {
        let kind = node["type"].as_str().unwrap_or_default();
        if !kind.is_empty() && !STRUCTURE.contains(&kind) {
            return true;
        }
        if node["text"]
            .as_str()
            .is_some_and(|text| !text.trim().is_empty())
        {
            return true;
        }
        node["content"]
            .as_array()
            .is_some_and(|children| children.iter().any(walk))
    }
    let trimmed = body.trim();
    match serde_json::from_str::<Value>(trimmed) {
        Ok(doc) if doc.is_object() => walk(&doc),
        _ => !trimmed.is_empty(),
    }
}

async fn load_facts(
    runtime: &RuntimeHandle,
    session: SessionId,
    recorded: Recorded,
) -> Result<Facts> {
    let started_ms = recorded.started_ms;
    let (transcripts, details) = runtime
        .submit(move |services| async move {
            let transcripts = services
                .executor
                .execute(
                    "SELECT words_json,
                       ?2 IS NOT NULL AND CAST(unixepoch(created_at) AS INTEGER) * 1000 < ?2
                         AS earlier
                     FROM transcripts WHERE session_id = ?1 AND deleted_at IS NULL"
                        .into(),
                    vec![json!(session), json!(started_ms)],
                )
                .await
                .map_err(failure)?;
            let details = services
                .executor
                .execute(
                    "SELECT
                       (SELECT body FROM session_documents WHERE session_id = ?1 AND kind = 'note'
                          AND deleted_at IS NULL
                        ORDER BY id = session_id DESC, created_at, id LIMIT 1) AS memo,
                       EXISTS (SELECT 1 FROM session_attachments WHERE session_id = ?1
                          AND deleted_at IS NULL AND source_type != 'session_audio')
                         AS attachments"
                        .into(),
                    vec![json!(session)],
                )
                .await
                .map_err(failure)?;
            Ok((transcripts, details))
        })?
        .receive()
        .await?;
    let truthy = |value: &Value| value.as_i64().is_some_and(|value| value != 0);
    let detail = details.first().cloned().unwrap_or_default();
    Ok(Facts {
        seconds: recorded.seconds,
        words: count_words(
            transcripts
                .iter()
                .filter_map(|row| row["words_json"].as_str()),
        ),
        notes: detail["memo"].as_str().is_some_and(memo_has_content)
            || truthy(&detail["attachments"]),
        earlier: transcripts.iter().any(|row| truthy(&row["earlier"])),
    })
}

/// How long a capture ran and when it started, from the application's capture tick.
#[derive(Clone, Copy, Debug)]
struct Recorded {
    seconds: Option<u64>,
    started_ms: Option<i64>,
}

/// Finished captures waiting for their final transcript, and the questions to ask.
#[derive(Default)]
pub(super) struct ShortRecordings {
    recorded: HashMap<SessionId, Recorded>,
    prompts: VecDeque<Prompt>,
}

impl ShortRecordings {
    pub(super) fn current(&self) -> Option<&Prompt> {
        self.prompts.front()
    }
}

impl WorkspaceView {
    /// A meeting capture ended after running for `elapsed` (when this app saw it start).
    pub fn capture_recorded(&mut self, session: SessionId, elapsed: Option<Duration>) {
        let started_ms = elapsed.map(|elapsed| {
            chrono::Utc::now().timestamp_millis() - elapsed.as_millis() as i64 - EARLIER_SLACK_MS
        });
        self.short_recordings.recorded.insert(
            session,
            Recorded {
                seconds: elapsed.map(|elapsed| elapsed.as_secs()),
                started_ms,
            },
        );
    }

    /// The capture's final transcript is in: keep it, or ask first when it is very short.
    pub(super) fn capture_transcribed(&mut self, session: SessionId, cx: &mut Context<Self>) {
        let Some(recorded) = self.short_recordings.recorded.remove(&session) else {
            self.keep_capture(session, cx);
            return;
        };
        let runtime = self.runtime.clone();
        cx.spawn(async move |this, cx| {
            let facts = load_facts(&runtime, session.clone(), recorded).await;
            let _ = this.update(cx, |this, cx| {
                match facts.map(|facts| decide(session.clone(), &facts)) {
                    Ok(Some(prompt)) => {
                        crate::telemetry::track("short_recording_prompted", &[]);
                        this.short_recordings
                            .prompts
                            .retain(|p| p.session != session);
                        this.short_recordings.prompts.push_back(prompt);
                        cx.notify();
                    }
                    Ok(None) => this.keep_capture(session, cx),
                    Err(error) => {
                        tracing::warn!(%error, "short recording check failed; keeping it");
                        this.keep_capture(session, cx);
                    }
                }
            });
        })
        .detach();
    }

    /// The summary and "After the meeting ends" automations that waited for the check.
    fn keep_capture(&mut self, session: SessionId, cx: &mut Context<Self>) {
        Uploads::global(cx).update(cx, |uploads, cx| {
            uploads.release_capture(session.clone(), cx)
        });
        self.run_automations(
            super::automation_runner::Trigger::MeetingCompleted,
            session,
            cx,
        );
    }

    pub(super) fn short_recording_open(&self) -> bool {
        self.short_recordings.current().is_some()
    }

    /// "Delete" (`true`), or "Keep", Escape and a click outside (`false`).
    pub(super) fn answer_short_recording(&mut self, delete: bool, cx: &mut Context<Self>) {
        let Some(prompt) = self.short_recordings.prompts.pop_front() else {
            return;
        };
        // A recording resumed in the same note meanwhile is not deleted under the user.
        if delete && !self.recording.contains(&prompt.session) {
            crate::telemetry::track("short_recording_deleted", &[]);
            self.delete_notes(&[prompt.session], false, cx);
        } else {
            self.keep_capture(prompt.session, cx);
        }
        cx.notify();
    }

    pub(super) fn short_recording_dialog(
        &self,
        prompt: &Prompt,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        use super::resource_list::{dialog_button, glass_dialog};
        let colors = theme(window);
        let title = "Keep this short recording?";
        let text = description(prompt);
        glass_dialog(colors)
            .a11y_dialog(title)
            .on_mouse_down_out(cx.listener(|this, _, _, cx| this.answer_short_recording(false, cx)))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .items_center()
                    .gap_2()
                    .text_center()
                    .text_size(px(13.))
                    .child(
                        div()
                            .line_height(px(20.))
                            .font_weight(gpui::FontWeight::SEMIBOLD)
                            .child(title),
                    )
                    .child(
                        div()
                            .id("short-recording-description")
                            .a11y_text(text.clone())
                            .w_full()
                            .line_height(px(17.7))
                            .child(text),
                    ),
            )
            .child(
                div()
                    .grid()
                    .grid_cols(2)
                    .gap_2()
                    .child(
                        dialog_button("dialog-cancel", "Keep", false, colors).on_click(
                            cx.listener(|this, _, _, cx| this.answer_short_recording(false, cx)),
                        ),
                    )
                    .child(
                        dialog_button("dialog-confirm", "Delete", true, colors).on_click(
                            cx.listener(|this, _, _, cx| this.answer_short_recording(true, cx)),
                        ),
                    ),
            )
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn session() -> SessionId {
        SessionId("s".into())
    }

    fn facts(seconds: Option<u64>, words: usize) -> Facts {
        Facts {
            seconds,
            words,
            ..Facts::default()
        }
    }

    #[test]
    fn thirty_seconds_or_less_is_short() {
        assert!(is_short(Some(0), 500));
        assert!(is_short(Some(30), 500));
        assert!(!is_short(Some(31), 500));
        assert!(!is_short(None, 500));
    }

    #[test]
    fn fewer_than_ten_words_is_short() {
        assert!(is_short(Some(600), 0));
        assert!(is_short(Some(600), 9));
        assert!(!is_short(Some(600), 10));
        assert!(is_short(None, 9));
    }

    #[test]
    fn a_long_recording_with_words_is_kept_without_asking() {
        assert_eq!(decide(session(), &facts(Some(1800), 4000)), None);
    }

    #[test]
    fn a_short_recording_asks() {
        let prompt = decide(session(), &facts(Some(12), 3)).unwrap();
        assert_eq!(
            prompt,
            Prompt {
                session: session(),
                seconds: Some(12),
                words: 3,
                notes: false
            }
        );
        assert_eq!(
            description(&prompt),
            "It's only 12 seconds and 3 words. It may have been started by mistake or left open."
        );
    }

    #[test]
    fn a_long_but_silent_recording_asks() {
        assert!(decide(session(), &facts(Some(900), 2)).is_some());
    }

    #[test]
    fn a_resumed_note_is_never_offered_for_deletion() {
        let resumed = Facts {
            earlier: true,
            ..facts(Some(5), 0)
        };
        assert_eq!(decide(session(), &resumed), None);
    }

    #[test]
    fn notes_are_mentioned() {
        let with_notes = Facts {
            notes: true,
            ..facts(Some(1), 1)
        };
        let prompt = decide(session(), &with_notes).unwrap();
        assert_eq!(
            description(&prompt),
            "It's only 1 second and 1 word. It may have been started by mistake or left open. \
             Your notes will be deleted too."
        );
        assert_eq!(
            description(&Prompt {
                seconds: None,
                ..prompt
            }),
            "It has only 1 word. It may have been started by mistake or left open. \
             Your notes will be deleted too."
        );
    }

    #[test]
    fn words_are_counted_across_transcripts() {
        let first = r#"[{"text":"hello"},{"text":" there friend"},{"text":""}]"#;
        let second = r#"[{"text":"bye"}]"#;
        assert_eq!(count_words([first, second, "not json"]), 4);
    }

    #[test]
    fn memo_content() {
        assert!(!memo_has_content(""));
        assert!(!memo_has_content(
            r#"{"type":"doc","content":[{"type":"paragraph"},{"type":"paragraph","content":[{"type":"text","text":"  "}]}]}"#
        ));
        assert!(memo_has_content(
            r#"{"type":"doc","content":[{"type":"paragraph","content":[{"type":"text","text":"Agenda"}]}]}"#
        ));
        assert!(memo_has_content(
            r#"{"type":"doc","content":[{"type":"image","attrs":{"src":"a.png"}}]}"#
        ));
        assert!(memo_has_content("plain markdown"));
    }
}
