//! Unlocked fork: gives an untitled note a provisional title when its recording starts (see
//! `meeting::schedule::provisional_title`). The meeting's name from the call window wins;
//! until it shows up, "<App> · <day> · <time>" stands in. The window is read a few more times
//! during the first minute, because a meeting app's accessibility tree may not be ready yet.

use std::{sync::Arc, time::Duration};

use desktop_runtime::{CancellationToken, RenameSession, RuntimeHandle, SessionId, SessionSummary};
use gpui::{Context, Task};

use super::ApplicationView;
use crate::meeting::schedule::{apps::MeetingApps, provisional_title};

/// Delays between window reads, about a minute in all.
const ATTEMPTS: [Duration; 7] = [
    Duration::from_secs(1),
    Duration::from_secs(3),
    Duration::from_secs(5),
    Duration::from_secs(8),
    Duration::from_secs(10),
    Duration::from_secs(13),
    Duration::from_secs(20),
];

async fn stored(runtime: &RuntimeHandle, session: &SessionId) -> Option<SessionSummary> {
    let opened = async {
        runtime
            .open_session(session.clone(), CancellationToken::new())?
            .receive()
            .await
    };
    opened
        .await
        .inspect_err(|error| tracing::debug!(%error, "provisional title: note not read"))
        .ok()
        .map(|session| session.summary)
}

impl ApplicationView {
    /// Runs with the recording's capture tasks, so it stops when the recording does.
    pub(super) fn provisional_title(
        &mut self,
        session: SessionId,
        apps: Arc<dyn MeetingApps>,
        cx: &mut Context<Self>,
    ) -> Task<()> {
        let runtime = self.runtime.clone();
        let started = chrono::Local::now().naive_local();
        cx.spawn(async move |this, cx| {
            let language = crate::meeting::config::preferences(&runtime)
                .await
                .map(|settings| settings.text("ai_language"))
                .unwrap_or_default();
            // Only an untitled note gets a fallback; a note that already carries one from an
            // earlier recording can still take the meeting's name, but keeps its time.
            let mut may_fallback = None;
            // The title this task saved, which is the only one it may replace.
            let mut ours: Option<Arc<str>> = None;
            for delay in ATTEMPTS {
                cx.background_executor().timer(delay).await;
                let Some(base) = stored(&runtime, &session).await else {
                    continue;
                };
                let current = base.title.clone();
                let replaceable = match &ours {
                    Some(ours) => *ours == current,
                    None => {
                        let untitled = provisional_title::is_untitled(&current);
                        may_fallback.get_or_insert(untitled);
                        untitled || provisional_title::is_fallback(&current)
                    }
                };
                if !replaceable {
                    return;
                }
                // Detection's triggers plus the apps on the microphone when capture started.
                let Ok(triggers) = this.update(cx, |this, cx| this.triggers(cx)) else {
                    return;
                };
                let inspections = apps
                    .inspect()
                    .await
                    .inspect_err(|error| tracing::debug!(%error, "provisional title: no windows"))
                    .unwrap_or_default();
                let window = provisional_title::meeting_window_title(&inspections, &triggers);
                let found = window.is_some();
                let title = match window {
                    Some(title) => title,
                    None if may_fallback == Some(true) => {
                        let mic = apps.mic_apps().await.unwrap_or_default();
                        let app =
                            provisional_title::meeting_app_name(&inspections, &triggers, &mic);
                        provisional_title::fallback_title(app.as_deref(), &language, started)
                    }
                    None => continue,
                };
                let title: Arc<str> = title.into();
                if title != current {
                    // A title the user is typing wins.
                    let Ok(typing) = this.update(cx, |this, cx| this.title_draft(&session, cx))
                    else {
                        return;
                    };
                    if typing {
                        continue;
                    }
                    let renamed = async {
                        runtime
                            .rename_session(RenameSession {
                                base,
                                title: title.clone(),
                            })?
                            .receive()
                            .await
                    }
                    .await;
                    match renamed {
                        Ok(_) => {
                            ours = Some(title.clone());
                            let id = session.clone();
                            let _ = this.update(cx, |this, cx| {
                                this.workspace.update(cx, |workspace, cx| {
                                    workspace.title_saved(id, title, cx)
                                })
                            });
                        }
                        // A concurrent rename (the user's, or a calendar link) wins.
                        Err(error) => {
                            tracing::debug!(%error, "provisional title not saved");
                            return;
                        }
                    }
                } else {
                    ours = Some(current);
                }
                if found {
                    return;
                }
            }
        })
    }

    /// Whether a view showing `session` holds a title the user has not saved yet.
    fn title_draft(&self, session: &SessionId, cx: &gpui::App) -> bool {
        let note = self.workspace.read(cx).note().read(cx);
        (note.session_id() == Some(session) && note.has_unsaved_title(cx))
            || self.note_windows.get(session).is_some_and(|window| {
                window
                    .read(cx)
                    .is_ok_and(|view| view.note().read(cx).has_unsaved_title(cx))
            })
    }
}
