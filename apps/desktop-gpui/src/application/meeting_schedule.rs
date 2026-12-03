//! Hosts `meeting::schedule` in the application: the scheduled-meeting watch and timer, the
//! auto-stop confirmation and its prompt, and the disclosure and chat/screen capture that run
//! while a meeting is listening. Decisions live in `meeting::schedule`; this file only feeds
//! them the clock, the calendar, the capture phase and the meeting-app adapter.

use std::{collections::VecDeque, rc::Rc, sync::Arc, time::Duration};

use desktop_runtime::{CancellationToken, Result, RuntimeHandle, SessionId};
use futures::{
    FutureExt,
    future::{Either, select},
};
use gpui::{AppContext, Context, Task};
use serde_json::{Value, json};

use super::ApplicationView;
use crate::{
    meeting::{
        capture::Phase,
        companion::{CompanionDeps, CompanionEvent, SnapshotStatus},
        host,
        model::failure,
        schedule::{
            apps::{self, MeetingApps, MicApp},
            auto_start::{self, Live, Meeting, Outcome, Scheduler, Step},
            auto_stop::{self, MicCheck, Pending, Prompts, Verdict},
            capture::{self, ChatState, Consent, Delivery},
            records,
            silence::{self, Silence},
        },
        screen_speakers::{self, ScreenSpeakerTrigger},
    },
    platform::notifications::Action,
    product::settings::Snapshot,
    workspace::navigation::Route,
};

const MAX_DISCLOSED: usize = 256;

type SharedTrigger = Arc<std::sync::Mutex<ScreenSpeakerTrigger>>;
const CALENDAR_SYNC_EVERY: Duration = Duration::from_secs(60);
const READ_RETRY: Duration = Duration::from_millis(500);
const READ_RETRY_MAX: Duration = Duration::from_secs(30);

fn next_read_retry(previous: Option<Duration>) -> Duration {
    previous.map_or(READ_RETRY, |delay| (delay * 2).min(READ_RETRY_MAX))
}

fn spawn_schedule_watch<T: 'static>(
    runtime: &RuntimeHandle,
    watch_sql: &'static str,
    read_sql: &'static str,
    cx: &mut Context<T>,
    mut apply: impl FnMut(&mut T, Vec<Value>, &mut Context<T>) + 'static,
) -> Task<()> {
    let reply = runtime.watch_changes(watch_sql.into(), vec![]);
    let runtime = runtime.clone();
    cx.spawn(async move |this, cx| {
        let Ok(mut watch) = async { reply?.receive().await }.await else {
            return;
        };
        let mut retry: Option<Duration> = None;
        loop {
            // Drain transient errors without dropping the watch; terminal errors stop below.
            while watch.errors.try_recv().is_ok() {}
            watch.snapshots.borrow_and_update();
            let read = async { runtime.read_rows(read_sql.into(), vec![])?.receive().await };
            match read.await {
                Ok(rows) => {
                    retry = None;
                    let updated = this.update(cx, |this, cx| apply(this, rows, cx));
                    if updated.is_err() {
                        break;
                    }
                }
                // The change signal was already consumed; retry transient failures until a read succeeds.
                Err(error) => {
                    if matches!(error, desktop_runtime::ServiceError::Closed) {
                        break;
                    }
                    if matches!(
                        error,
                        desktop_runtime::ServiceError::Unsupported(_)
                            | desktop_runtime::ServiceError::Cancelled
                    ) {
                        retry = None;
                        tracing::warn!(%error, "scheduled meetings read unsupported or cancelled");
                    } else {
                        let delay = next_read_retry(retry);
                        retry = Some(delay);
                        tracing::warn!(%error, ?delay, "scheduled meetings could not be read");
                    }
                }
            }
            if watch.terminal_error().is_some() {
                break;
            }
            let changed = watch.snapshots.changed().boxed();
            let woke = match retry {
                Some(delay) => match select(changed, cx.background_executor().timer(delay)).await {
                    Either::Left((result, _)) => result,
                    Either::Right(_) => continue,
                },
                None => changed.await,
            };
            if woke.is_err() {
                break;
            }
        }
        let _ = watch.unsubscribe().await;
    })
}

#[derive(Default)]
pub(super) struct MeetingSchedule {
    preferences: Option<Arc<Snapshot>>,
    scheduler: Scheduler,
    timer: Option<Task<()>>,
    tasks: Vec<Task<()>>,
    started: bool,
    phase: Option<(Phase, Option<SessionId>)>,
    /// Apps found carrying the live call besides detection's own triggers.
    triggers: Vec<String>,
    pending: Option<Pending>,
    pending_task: Option<Task<()>>,
    prompts: Prompts,
    silence: Silence,
    /// The listening session's disclosure and chat and screen capture.
    capture: Option<(SessionId, Vec<Task<()>>)>,
    disclosure: Option<Task<()>>,
    disclosed: VecDeque<SessionId>,
    /// Unlocked fork: meetings whose automatic snapshots were turned off from the companion.
    screens_off: Vec<SessionId>,
}

fn now_ms() -> i64 {
    chrono::Utc::now().timestamp_millis()
}

fn now_iso() -> String {
    chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Millis, true)
}

impl MeetingSchedule {
    fn flag(&self, key: &str, default: bool) -> bool {
        self.preferences
            .as_ref()
            .and_then(|snapshot| snapshot.get(key))
            .and_then(|setting| setting.value.as_bool())
            .unwrap_or(default)
    }

    fn prompts_enabled(&self) -> bool {
        self.flag("notification_recording", true) && !self.flag("notification_disabled", false)
    }
}

impl ApplicationView {
    fn live_phase(&self) -> (Phase, Option<SessionId>) {
        self.services
            .as_ref()
            .map_or((Phase::Idle, None), |services| {
                let update = services.capture.take_update(u64::MAX);
                (update.phase, update.session)
            })
    }

    fn auto_start_enabled(&self, cx: &Context<Self>) -> bool {
        crate::product::account::local_features(cx)
            && self.schedule.flag("auto_start_scheduled_meetings", true)
    }

    fn meeting_apps(&self, cx: &Context<Self>) -> Option<Arc<dyn MeetingApps>> {
        apps::installed(cx)
    }

    /// Once native services are up: watch scheduled meetings, poll microphone holds near
    /// them, and (only with the real meeting-app adapter) keep calendars fresh.
    pub(super) fn start_schedule(&mut self, cx: &mut Context<Self>) {
        if self.schedule.started {
            return;
        }
        self.schedule.started = true;
        // Every meeting in the calendars' history outgrows a watch's 1,000 rows, so a small
        // watch signals changes and each change reads the meetings in full.
        self.schedule.tasks.push(spawn_schedule_watch(
            &self.runtime,
            "SELECT EXISTS(SELECT 1 FROM events) AS events, EXISTS(SELECT 1 FROM app_settings) AS settings",
            auto_start::MEETINGS_SQL,
            cx,
            |this, rows, cx| {
                let meetings = rows.iter().map(Meeting::from_row).collect();
                this.schedule.scheduler.replace(meetings);
                this.schedule_tick(cx);
            },
        ));
        self.schedule.tasks.push(cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor()
                    .timer(auto_start::MIC_HOLD_POLL)
                    .await;
                let Ok(apps) = this.update(cx, |this, cx| {
                    let watch = this
                        .schedule
                        .scheduler
                        .watches_mic(this.auto_start_enabled(cx), now_ms());
                    if !watch {
                        this.schedule.scheduler.clear_holds();
                    }
                    this.meeting_apps(cx).filter(|_| watch)
                }) else {
                    break;
                };
                let Some(apps) = apps else { continue };
                match apps.mic_apps().await {
                    Ok(mic) => {
                        let _ = this.update(cx, |this, _| {
                            this.schedule.scheduler.observe_mic(&mic, now_ms())
                        });
                    }
                    Err(error) => tracing::warn!(%error, "failed to read microphone usage"),
                }
            }
        }));
        if self.meeting_apps(cx).is_some() {
            // Shipping refreshes calendars every minute, which keeps the attendance snapshot
            // fresh enough to start on. Only the real app does: tests never read calendars.
            self.schedule.tasks.push(cx.spawn(async move |this, cx| {
                loop {
                    if this
                        .update(cx, |this, cx| {
                            this.workspace
                                .update(cx, |workspace, cx| workspace.sync_calendars(cx))
                        })
                        .is_err()
                    {
                        break;
                    }
                    cx.background_executor().timer(CALENDAR_SYNC_EVERY).await;
                }
            }));
        }
        self.schedule_tick(cx);
    }

    pub(super) fn schedule_preferences(&mut self, snapshot: Arc<Snapshot>, cx: &mut Context<Self>) {
        self.schedule.preferences = Some(snapshot);
        // Turning automatic stop off withdraws a stop it already has under way.
        if !self.schedule.flag("auto_stop_meetings", true) {
            self.schedule.pending = None;
            self.schedule.pending_task = None;
            if let (_, Some(session)) = self.live_phase() {
                self.schedule.prompts.cancel(&session);
            }
        }
        if self.schedule.started {
            self.schedule_tick(cx);
        }
    }

    /// Called every native tick: reacts to capture phase changes like shipping's listener
    /// store subscriptions.
    pub(super) fn schedule_capture_phase(&mut self, cx: &mut Context<Self>) {
        let current = self.live_phase();
        let previous = self.schedule.phase.replace(current.clone());
        if previous.as_ref() == Some(&current) {
            return;
        }
        let was_listening = previous
            .as_ref()
            .and_then(|(phase, session)| (*phase == Phase::Listening).then(|| session.clone()))
            .flatten();
        let listening = (current.0 == Phase::Listening)
            .then(|| current.1.clone())
            .flatten();
        if was_listening.is_some() && was_listening != listening {
            self.schedule.scheduler.recording_ended(now_ms());
            self.schedule.capture = None;
            self.schedule.pending = None;
            self.schedule.pending_task = None;
        }
        if let Some(session) = listening.filter(|session| was_listening.as_ref() != Some(session)) {
            // A new recording invalidates any earlier "Did your meeting end?" countdown.
            self.schedule.prompts.cancel(&session);
            self.schedule.triggers.clear();
            self.capture_start_triggers(session.clone(), cx);
            self.start_meeting_capture(session, cx);
        }
        if self.schedule.started {
            self.schedule_tick(cx);
        }
    }

    fn schedule_tick(&mut self, cx: &mut Context<Self>) {
        let enabled = self.auto_start_enabled(cx);
        let live = match self.live_phase().0 {
            Phase::Listening => Live::Recording,
            Phase::Loading | Phase::Finalizing => Live::Busy,
            Phase::Idle | Phase::Failed => Live::Idle,
        };
        let step = self.schedule.scheduler.tick(enabled, live, now_ms());
        self.schedule_step(step, cx);
    }

    fn schedule_step(&mut self, step: Step, cx: &mut Context<Self>) {
        match step {
            Step::Idle => {
                if !self.schedule.scheduler.starting() {
                    self.schedule.timer = None;
                }
            }
            Step::Wait(delay) => {
                self.schedule.timer = Some(cx.spawn(async move |this, cx| {
                    cx.background_executor().timer(delay).await;
                    let _ = this.update(cx, |this, cx| this.schedule_tick(cx));
                }));
            }
            Step::Start(meeting) => {
                self.schedule.timer = None;
                cx.spawn(async move |this, cx| {
                    let outcome = Self::start_scheduled(this.clone(), meeting, cx).await;
                    let _ = this.update(cx, |this, cx| {
                        let outcome = outcome.unwrap_or_else(|error| {
                            tracing::error!(%error, "failed to auto-start scheduled meeting");
                            Outcome::Blocked
                        });
                        let step = this.schedule.scheduler.finished(outcome, now_ms());
                        this.schedule_step(step, cx);
                    });
                })
                .detach();
            }
        }
    }

    /// Shipping's `startScheduledMeeting` and `ScheduledSessionAutoStart`: every check is
    /// repeated right before the link opens and capture starts, so a last-second decline,
    /// cancellation or reschedule triggers neither.
    async fn start_scheduled(
        this: gpui::WeakEntity<Self>,
        meeting: Meeting,
        cx: &mut gpui::AsyncApp,
    ) -> Result<Outcome> {
        let closed = || desktop_runtime::ServiceError::Closed;
        let check = |this: &mut Self, cx: &mut Context<Self>| -> Option<Outcome> {
            // A storage move or quit holds writers paused; a new note would land in the old
            // profile.
            if !this.auto_start_enabled(cx)
                || this.services.is_none()
                || this.writers_paused
                || this.closing
            {
                return Some(Outcome::Blocked);
            }
            match this.live_phase().0 {
                Phase::Listening => Some(Outcome::Ignored),
                Phase::Loading | Phase::Finalizing => Some(Outcome::Blocked),
                _ => None,
            }
        };
        let (runtime, viewer) = match this.update(cx, |this, cx| {
            check(this, cx).map_or(Ok((this.runtime.clone(), this.viewer())), Err)
        }) {
            Ok(Ok(found)) => found,
            Ok(Err(outcome)) => return Ok(outcome),
            Err(_) => return Err(closed()),
        };
        let Some(current) = read_due(&runtime, &meeting.id).await? else {
            return Ok(Outcome::Ineligible);
        };
        if current.ignored {
            return Ok(Outcome::Ignored);
        }
        let session = crate::workspace::calendar::open_event(&runtime, current.id.clone(), viewer)?
            .receive()
            .await?;
        let Some(current) = read_due(&runtime, &current.id).await? else {
            return Ok(Outcome::Ineligible);
        };
        if current.ignored {
            return Ok(Outcome::Ignored);
        }
        if !session_eligible(&runtime, &session).await? {
            return Ok(Outcome::Ineligible);
        }
        this.update(cx, |this, cx| {
            if let Some(outcome) = check(this, cx) {
                return Ok(outcome);
            }
            if this.schedule.flag("auto_join_scheduled_meetings", false)
                && let Some(apps) = this.meeting_apps(cx)
                && let Err(error) = apps.open_url(&current.meeting_link)
            {
                tracing::warn!(%error, "failed to open the meeting link");
            }
            this.workspace.update(cx, |workspace, cx| {
                workspace.open_route(Route::Session(session.clone()), true, cx)
            });
            let Some(services) = this.services.clone() else {
                return Ok(Outcome::Blocked);
            };
            let reply = host::start(&services, session);
            cx.spawn(async move |this, cx| {
                if let Err(error) = host::acknowledged(reply).await {
                    let _ = this.update(cx, |this, cx| this.status(&error.to_string(), cx));
                }
            })
            .detach();
            Ok(Outcome::Started)
        })
        .map_err(|_| closed())?
    }

    /// Shipping's `triggerAppIds`: detection's triggers plus apps auto-stop found on the call.
    pub(super) fn triggers(&self, cx: &gpui::App) -> Vec<String> {
        let mut triggers = crate::meeting::schedule::notices(cx)
            .map(|notices| notices.trigger_apps(cx))
            .unwrap_or_default();
        for id in &self.schedule.triggers {
            if !triggers.contains(id) {
                triggers.push(id.clone());
            }
        }
        triggers
    }

    fn viewer(&self) -> Option<Arc<str>> {
        self.native
            .as_ref()
            .and_then(|native| native.cloud.service.as_ref())
            .and_then(|cloud| cloud.scope().account_id)
    }

    /// However the recording started (sidebar, note, prompt, schedule), the apps already holding
    /// the microphone are the call it belongs to: detection never reports an app again while it
    /// keeps the microphone, so without this a recording started by hand has no triggers and
    /// nothing stops it when the call ends.
    fn capture_start_triggers(&mut self, session: SessionId, cx: &mut Context<Self>) {
        let Some(apps) = self.meeting_apps(cx) else {
            return;
        };
        let runtime = self.runtime.clone();
        cx.spawn(async move |this, cx| {
            let mic = cx
                .background_spawn(async move { apps.mic_apps().await })
                .await;
            let mic = match mic {
                Ok(mic) => mic,
                Err(error) => {
                    tracing::warn!(%error, "failed to read microphone usage at capture start");
                    return;
                }
            };
            let _ = this.update(cx, |this, cx| {
                if !this.listening(&session) {
                    return;
                }
                let policy =
                    crate::meeting::automation::notify::Prefs(this.schedule.preferences.as_deref())
                        .detection();
                let found = crate::meeting::automation::apps::capture_start_triggers(&mic, &policy);
                if found.is_empty() {
                    return;
                }
                this.meeting_mic_started(&found, cx);
                if let Err(error) =
                    crate::meeting::automation::apps::record_source_apps(&runtime, session, found)
                {
                    tracing::warn!(%error, "meeting apps at capture start not recorded");
                }
            });
        })
        .detach();
    }

    /// Entry point for meeting detection: apps that started using the microphone. While a
    /// meeting is listening they become its triggers (shipping's `captureTriggerApps`).
    pub fn meeting_mic_started(&mut self, apps: &[MicApp], cx: &mut Context<Self>) {
        let (phase, session) = self.live_phase();
        if !matches!(phase, Phase::Listening | Phase::Loading) {
            return;
        }
        // A fallback stop waits for every app to leave the microphone.
        let fallback = self
            .schedule
            .pending
            .as_ref()
            .is_some_and(|pending| pending.fallback);
        if fallback || apps.iter().any(|app| self.triggers(cx).contains(&app.id)) {
            self.schedule.pending = None;
            self.schedule.pending_task = None;
            if let Some(session) = &session {
                self.schedule.prompts.cancel(session);
            }
        }
        for app in apps {
            if !self.schedule.triggers.contains(&app.id) {
                self.schedule.triggers.push(app.id.clone());
            }
        }
        cx.notify();
    }

    /// Entry point for meeting detection: apps that stopped using the microphone.
    pub fn meeting_mic_stopped(&mut self, apps: &[MicApp], cx: &mut Context<Self>) {
        self.schedule.scheduler.mic_stopped(apps);
        if self.schedule.started {
            self.schedule_tick(cx);
        }
        if !self.schedule.flag("auto_stop_meetings", true) {
            return;
        }
        let (Phase::Listening, Some(session)) = self.live_phase() else {
            return;
        };
        if let Some(pending) = Pending::after_stop(
            session,
            &self.triggers(cx),
            apps,
            self.schedule.pending.as_ref(),
        ) {
            self.confirm_auto_stop(pending.delay(), pending, cx);
        }
    }

    fn confirm_auto_stop(&mut self, delay: Duration, pending: Pending, cx: &mut Context<Self>) {
        let Some(apps) = self.meeting_apps(cx) else {
            return;
        };
        self.schedule.pending = Some(pending.clone());
        self.schedule.pending_task = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(delay).await;
            let current = |this: &Self, cx: &gpui::App| {
                this.schedule.flag("auto_stop_meetings", true)
                    && this.schedule.pending.as_ref() == Some(&pending)
                    && this.live_phase() == (Phase::Listening, Some(pending.session.clone()))
                    && pending.applies(&this.triggers(cx))
            };
            if !this
                .update(cx, |this, cx| current(this, cx))
                .unwrap_or(false)
            {
                return;
            }
            let mic = apps.mic_apps().await;
            let Ok(check) = this.update(cx, |this, cx| {
                current(this, cx)
                    .then(|| pending.check_mic(&this.triggers(cx), mic.as_deref().map_err(|_| ())))
            }) else {
                return;
            };
            match check {
                None | Some(MicCheck::StillActive | MicCheck::Unconfirmed) => {}
                Some(MicCheck::OnCall(on_call)) => {
                    let _ = this.update(cx, |this, cx| {
                        this.schedule.prompts.cancel(&pending.session);
                        this.meeting_mic_started(&on_call, cx);
                        this.schedule.pending = None;
                    });
                }
                Some(MicCheck::Inspect) => {
                    let timeout = cx
                        .background_executor()
                        .timer(auto_stop::ACCESSIBILITY_TIMEOUT);
                    let timeout = std::pin::pin!(timeout);
                    let inspections = match futures::future::select(apps.inspect(), timeout).await {
                        Either::Left((Ok(inspections), _)) => Some(inspections),
                        _ => None,
                    };
                    let _ = this.update(cx, |this, cx| {
                        if !current(this, cx) {
                            return;
                        }
                        match pending.decide(&this.triggers(cx), inspections.as_deref()) {
                            Verdict::Recheck => {
                                this.confirm_auto_stop(pending.delay(), pending.clone(), cx)
                            }
                            Verdict::Keep => this.schedule.pending = None,
                            Verdict::Prompt => {
                                this.schedule.pending = None;
                                this.show_meeting_ended_prompt(&pending, cx);
                            }
                            Verdict::Stop => {
                                this.schedule.pending = None;
                                this.stop_capture(cx);
                            }
                        }
                    });
                }
            }
        }));
    }

    fn show_meeting_ended_prompt(&mut self, pending: &Pending, cx: &mut Context<Self>) {
        let Some(notices) =
            crate::meeting::schedule::notices(cx).filter(|_| self.schedule.prompts_enabled())
        else {
            return;
        };
        let key = self.schedule.prompts.key(&pending.session);
        if let Err(error) = notices.show(auto_stop::prompt(key, pending), cx) {
            tracing::warn!(%error, "failed to show the meeting-ended prompt");
            self.schedule.prompts.cancel(&pending.session);
        }
    }

    /// Unlocked fork: called every native tick; suggests stopping a recording nobody has
    /// spoken in for a while.
    pub(super) fn schedule_silence(&mut self, cx: &mut Context<Self>) {
        let Some(services) = self.services.as_ref() else {
            return;
        };
        let update = services.capture.take_update(u64::MAX);
        let session = match (update.phase, update.session) {
            (Phase::Listening, Some(session)) => session,
            _ => {
                self.schedule.silence.reset();
                return;
            }
        };
        let now = std::time::Instant::now();
        if !self.schedule.flag(silence::SETTING, true)
            || !self.schedule.silence.due(&session, update.quiet_for, now)
        {
            return;
        }
        self.schedule.silence.asked(session.clone(), now);
        let Some(notices) =
            crate::meeting::schedule::notices(cx).filter(|_| self.schedule.prompts_enabled())
        else {
            return;
        };
        if let Err(error) = notices.show(silence::prompt(silence::key(&session)), cx) {
            tracing::warn!(%error, "failed to show the silent-recording prompt");
        }
    }

    /// Notification actions for keys this host posted. Returns whether the key was ours.
    pub fn schedule_notification_action(
        &mut self,
        key: &str,
        action: Action,
        cx: &mut Context<Self>,
    ) -> bool {
        // Only Stop stops a quiet recording; the countdown just withdraws the suggestion.
        if let Some(session) = silence::parse(key) {
            if matches!(action, Action::Accept) && self.listening(&session) {
                self.stop_capture(cx);
            }
            return true;
        }
        if auto_stop::parse(key).is_none() {
            return false;
        }
        // Clicking the banner only opens the app; Stop and the countdown stop listening.
        // The countdown stops only while automatic stop is still on.
        let stops = match action {
            Action::Accept => true,
            Action::Timeout => self.schedule.flag("auto_stop_meetings", true),
            _ => false,
        };
        if stops
            && let Some(session) = self.schedule.prompts.consume(key)
            && self.live_phase() == (Phase::Listening, Some(session))
        {
            self.stop_capture(cx);
        }
        true
    }

    fn stop_capture(&mut self, cx: &mut Context<Self>) {
        let Some(services) = self.services.clone() else {
            return;
        };
        let reply = host::stop(&services);
        cx.spawn(async move |this, cx| {
            if let Err(error) = host::acknowledged(reply).await {
                let _ = this.update(cx, |this, cx| this.status(&error.to_string(), cx));
            }
        })
        .detach();
    }

    /// Shipping's `useStartListening` tail: chat and screen capture run for the whole
    /// recording (each checks its setting every round), the disclosure is posted once.
    fn start_meeting_capture(&mut self, session: SessionId, cx: &mut Context<Self>) {
        let Some(apps) = self.meeting_apps(cx) else {
            return;
        };
        // Unlocked fork: when a Teams window is read for who speaks, shared by the two loops.
        let trigger = Arc::new(std::sync::Mutex::new(ScreenSpeakerTrigger::new(
            std::time::Instant::now(),
        )));
        let tasks = vec![
            self.capture_chat(session.clone(), apps.clone(), cx),
            self.capture_screens(session.clone(), apps.clone(), cx),
            self.provisional_title(session.clone(), apps.clone(), cx),
            self.capture_active_speakers(session.clone(), apps.clone(), trigger.clone(), cx),
            self.capture_screen_speakers(session.clone(), apps.clone(), trigger, cx),
        ];
        self.schedule.capture = Some((session.clone(), tasks));
        if self.schedule.flag("consent_auto_send_chat", false)
            && !self.schedule.disclosed.contains(&session)
        {
            self.schedule.disclosure = Some(self.post_disclosure(session, apps, cx));
        }
    }

    fn listening(&self, session: &SessionId) -> bool {
        self.live_phase() == (Phase::Listening, Some(session.clone()))
    }

    fn capture_chat(
        &mut self,
        session: SessionId,
        apps: Arc<dyn MeetingApps>,
        cx: &mut Context<Self>,
    ) -> Task<()> {
        let runtime = self.runtime.clone();
        cx.spawn(async move |this, cx| {
            let mut state = ChatState::default();
            loop {
                let enabled = |this: &Self| this.schedule.flag("capture_meeting_chat", false);
                let Ok(on) = this.update(cx, |this, _| enabled(this)) else {
                    return;
                };
                if !on {
                    state.reset();
                } else {
                    let result = apps.capture_chat().await;
                    let Ok(on) = this.update(cx, |this, _| enabled(this)) else {
                        return;
                    };
                    match result {
                        _ if !on => state.reset(),
                        Err(error) => tracing::warn!(%error, "failed to capture meeting chat"),
                        Ok(result) => {
                            let sample = state.observe(&result);
                            if let Some(warning) = sample.warning {
                                let _ = this.update(cx, |_, cx| {
                                    warn("meeting-chat-capture-warning", warning.message(), cx)
                                });
                            }
                            if !sample.entries.is_empty() {
                                match persist_chat(&runtime, &session, &sample.entries).await {
                                    Ok(declined) => {
                                        for (_, signature) in sample.entries {
                                            state.remember(signature);
                                        }
                                        if declined {
                                            let _ = this.update(cx, |this, cx| {
                                                if this.listening(&session) {
                                                    warn(
                                                        "meeting-consent-declined",
                                                        capture::PARTICIPANT_DECLINED,
                                                        cx,
                                                    );
                                                    this.stop_capture(cx);
                                                }
                                            });
                                        }
                                    }
                                    Err(error) => {
                                        tracing::warn!(%error, "failed to persist meeting chat")
                                    }
                                }
                            }
                        }
                    }
                }
                cx.background_executor().timer(capture::CHAT_INTERVAL).await;
            }
        })
    }

    /// Unlocked fork: who the meeting app shows speaking, sampled about once a second for the
    /// whole recording, so the final transcript's remote voices can be named after the meeting
    /// (`meeting::active_speakers`). The user's own name (the "Your name" setting) never counts.
    fn capture_active_speakers(
        &mut self,
        session: SessionId,
        apps: Arc<dyn MeetingApps>,
        trigger: SharedTrigger,
        cx: &mut Context<Self>,
    ) -> Task<()> {
        use crate::meeting::active_speakers;
        let runtime = self.runtime.clone();
        cx.spawn(async move |this, cx| {
            active_speakers::resume(&runtime, &session).await;
            let mut last_persist = std::time::Instant::now();
            let mut dirty = false;
            let mut lit = false;
            loop {
                let Ok(user_name) = this.update(cx, |this, _| {
                    this.schedule
                        .preferences
                        .as_ref()
                        .and_then(|snapshot| snapshot.get("user_display_name"))
                        .and_then(|setting| setting.value.as_str().map(str::to_owned))
                        .filter(|name| !name.trim().is_empty())
                }) else {
                    return;
                };
                match apps.active_speakers().await {
                    Err(error) => tracing::debug!(%error, "failed to read the active speaker"),
                    Ok(calls) => {
                        let mut names = Vec::new();
                        let mut selves: Vec<String> = user_name.into_iter().collect();
                        let mut platform = None;
                        for call in calls {
                            platform.get_or_insert_with(|| records::platform_key(&call.platform));
                            names.extend(call.names);
                            selves.extend(call.self_names);
                        }
                        // Unlocked fork: accessibility first; else who the Teams window showed
                        // speaking in the current remote turn (`capture_screen_speakers`).
                        let mut trigger =
                            trigger.lock().unwrap_or_else(|poison| poison.into_inner());
                        if !names.is_empty() {
                            trigger.accessibility_named(std::time::Instant::now());
                        } else if !trigger.current_names().is_empty() {
                            names.extend(trigger.current_names().iter().cloned());
                            platform.get_or_insert_with(|| {
                                records::platform_key(&apps::MeetingPlatform::MicrosoftTeams)
                            });
                        }
                        drop(trigger);
                        if active_speakers::record(&session, now_ms(), platform, &names, &selves) {
                            tracing::info!(
                                "meeting app shows the active speaker; naming remote voices"
                            );
                        }
                        tracing::trace!(?names, "active speakers");
                        // Only a recording the app showed someone speaking in is stored.
                        dirty |= !names.is_empty() || lit;
                        lit = !names.is_empty();
                    }
                }
                if dirty && last_persist.elapsed() >= active_speakers::PERSIST_EVERY {
                    if let Err(error) = active_speakers::persist(&runtime, &session).await {
                        tracing::warn!(%error, "failed to store the active-speaker timeline");
                    }
                    last_persist = std::time::Instant::now();
                    dirty = false;
                }
                cx.background_executor()
                    .timer(active_speakers::SAMPLE_INTERVAL)
                    .await;
            }
        })
    }

    /// Unlocked fork: for a Teams call accessibility names nobody in, reads the call window
    /// shortly after each remote talk-turn starts (the system-audio level the recorder reports),
    /// backing off once only well-known voices keep showing (`meeting::screen_speakers`). The
    /// names found stand for the turn in `capture_active_speakers`; captures stay in memory.
    fn capture_screen_speakers(
        &mut self,
        session: SessionId,
        apps: Arc<dyn MeetingApps>,
        trigger: SharedTrigger,
        cx: &mut Context<Self>,
    ) -> Task<()> {
        let Some(capture) = self
            .services
            .as_ref()
            .map(|services| services.capture.clone())
        else {
            return Task::ready(());
        };
        cx.spawn(async move |this, cx| {
            loop {
                if this.update(cx, |_, _| ()).is_err() {
                    return;
                }
                let level = capture.speaker_level(&session);
                let due = trigger
                    .lock()
                    .unwrap_or_else(|poison| poison.into_inner())
                    .tick(std::time::Instant::now(), level);
                if due && !apps.screen_recording_denied() {
                    match apps.teams_screen_speakers().await {
                        Ok(Some(call)) => {
                            tracing::debug!(names = ?call.names, "teams window shows speaking");
                            trigger
                                .lock()
                                .unwrap_or_else(|poison| poison.into_inner())
                                .observed(std::time::Instant::now(), &call.names);
                        }
                        Ok(None) => {}
                        Err(error) => {
                            tracing::debug!(%error, "failed to read the teams window");
                            trigger
                                .lock()
                                .unwrap_or_else(|poison| poison.into_inner())
                                .observed(std::time::Instant::now(), &[]);
                        }
                    }
                }
                cx.background_executor()
                    .timer(screen_speakers::POLL_INTERVAL)
                    .await;
            }
        })
    }

    fn capture_screens(
        &mut self,
        session: SessionId,
        apps: Arc<dyn MeetingApps>,
        cx: &mut Context<Self>,
    ) -> Task<()> {
        let runtime = self.runtime.clone();
        let attachments =
            crate::editor::AttachmentService::new(runtime.clone(), self.editor_vault.clone());
        cx.spawn(async move |this, cx| {
            let mut reset = true;
            let mut warned = false;
            loop {
                let enabled = |this: &Self| {
                    this.schedule.flag("capture_shared_screens", false)
                        && !this.schedule.screens_off.contains(&session)
                };
                let Ok((on, include_own)) = this.update(cx, |this, _| {
                    // Unlocked fork: the user's own screen while they present.
                    (enabled(this), this.schedule.flag(OWN_SCREEN_SETTING, false))
                }) else {
                    return;
                };
                if !on {
                    reset = true;
                } else if apps.screen_recording_denied() {
                    if !warned {
                        warned = true;
                        let _ = this.update(cx, |_, cx| {
                            warn(
                                "meeting-screen-capture-warning",
                                capture::SCREEN_PERMISSION,
                                cx,
                            )
                        });
                    }
                } else {
                    let result = apps.capture_screen(reset, include_own).await;
                    reset = false;
                    let Ok(on) = this.update(cx, |this, _| enabled(this)) else {
                        return;
                    };
                    match result {
                        _ if !on => reset = true,
                        Err(error) => tracing::warn!(%error, "failed to capture shared screen"),
                        Ok(share) => {
                            if share.jpeg.is_some()
                                && let Err(error) =
                                    persist_screen(&runtime, &attachments, &session, share).await
                            {
                                reset = true;
                                tracing::warn!(%error, "failed to persist shared screen");
                            }
                        }
                    }
                }
                cx.background_executor()
                    .timer(capture::SCREEN_INTERVAL)
                    .await;
            }
        })
    }

    /// Unlocked fork: what the meeting companion needs to list this meeting's snapshots and to
    /// reach back into the application.
    pub(super) fn companion_deps(&self, cx: &mut Context<Self>) -> CompanionDeps {
        let weak = cx.weak_entity();
        let main = self.window;
        CompanionDeps {
            runtime: self.runtime.clone(),
            attachments: crate::editor::AttachmentService::new(
                self.runtime.clone(),
                self.editor_vault.clone(),
            ),
            on_event: Rc::new(move |event: &CompanionEvent, cx: &mut gpui::App| {
                let event = event.clone();
                let weak = weak.clone();
                let _ = cx.update_window(main, |_, window, cx| {
                    let _ = weak.update(cx, |this, cx| this.companion_event(event, window, cx));
                });
            }),
        }
    }

    fn companion_event(
        &mut self,
        event: CompanionEvent,
        window: &mut gpui::Window,
        cx: &mut Context<Self>,
    ) {
        match event {
            // The host stops capture itself and remembers where the pill was dragged.
            CompanionEvent::Stop | CompanionEvent::Moved(_) => {}
            CompanionEvent::OpenNote(session) => {
                self.show_main(window, cx);
                self.workspace
                    .update(cx, |workspace, cx| workspace.open_session(session, cx));
            }
            CompanionEvent::TakeSnapshot(session) => self.take_snapshot_now(session, cx),
            CompanionEvent::SetAutoSnapshots(session, on) => {
                self.schedule.screens_off.retain(|off| off != &session);
                if !on {
                    self.schedule.screens_off.push(session.clone());
                }
                self.push_snapshot_status(&session, cx);
            }
            CompanionEvent::OpenScreenRecordingSettings => {
                cx.open_url(crate::meeting::companion::SCREEN_SETTINGS_URL);
            }
            CompanionEvent::RefreshSnapshots(session) => self.push_snapshot_status(&session, cx),
            CompanionEvent::OpenMeetingSettings => {
                self.show_main(window, cx);
                self.workspace.update(cx, |workspace, cx| {
                    workspace.open_route(Route::settings("meetings"), true, cx)
                });
            }
        }
    }

    fn push_snapshot_status(&mut self, session: &SessionId, cx: &mut Context<Self>) {
        let apps = self.meeting_apps(cx);
        let status = SnapshotStatus {
            available: apps.is_some(),
            auto_setting: self.schedule.flag("capture_shared_screens", false),
            off_for_meeting: self.schedule.screens_off.contains(session),
            permission_denied: apps.is_some_and(|apps| apps.screen_recording_denied()),
            live_preview_off: !self.schedule.flag("live_preview_apple_speech", false),
        };
        self.meeting_host.update_companion(cx, |companion, cx| {
            companion.set_snapshot_status(status, cx)
        });
    }

    /// The companion's "Take snapshot": the meeting window now, shared screen or not, saved
    /// exactly like an automatic snapshot.
    fn take_snapshot_now(&mut self, session: SessionId, cx: &mut Context<Self>) {
        let finish =
            |this: &mut Self, result: std::result::Result<(), String>, cx: &mut Context<Self>| {
                this.meeting_host
                    .update_companion(cx, |companion, cx| companion.snapshot_finished(result, cx));
            };
        let Some(apps) = self.meeting_apps(cx) else {
            finish(self, Err("snapshots aren't available here".into()), cx);
            return;
        };
        if apps.screen_recording_denied() {
            self.push_snapshot_status(&session, cx);
            finish(
                self,
                Err("Screen Recording permission is missing".into()),
                cx,
            );
            return;
        }
        let triggers = self.triggers(cx);
        let runtime = self.runtime.clone();
        let attachments =
            crate::editor::AttachmentService::new(runtime.clone(), self.editor_vault.clone());
        cx.spawn(async move |this, cx| {
            let result = match apps.capture_window_now(triggers).await {
                Ok(share) => persist_screen(&runtime, &attachments, &session, share).await,
                Err(error) => Err(error),
            };
            if let Err(error) = &result {
                tracing::warn!(%error, "failed to take a meeting snapshot");
            }
            let _ = this.update(cx, |this, cx| finish(this, result, cx));
        })
        .detach();
    }

    /// Shipping's `sendMeetingRecordingDisclosure`: up to 30 attempts a second apart while
    /// the session keeps listening, each attempt recorded once.
    fn post_disclosure(
        &mut self,
        session: SessionId,
        apps: Arc<dyn MeetingApps>,
        cx: &mut Context<Self>,
    ) -> Task<()> {
        let runtime = self.runtime.clone();
        cx.spawn(async move |this, cx| {
            let cancelled = |cx: &mut gpui::AsyncApp| {
                this.update(cx, |this, _| !this.listening(&session))
                    .unwrap_or(true)
            };
            let mut target = ("unknown", "unknown");
            let mut reason = "meeting chat disclosure was not sent".to_owned();
            for attempt in 0..capture::DISCLOSURE_ATTEMPTS {
                if attempt > 0 {
                    cx.background_executor()
                        .timer(capture::DISCLOSURE_RETRY)
                        .await;
                }
                if cancelled(cx) {
                    record_disclosure(&runtime, &session, target, Delivery::Cancelled, "").await;
                    return;
                }
                let sent = match apps.mic_apps().await {
                    Err(error) => Err(error),
                    Ok(mic) => {
                        let mut ids: Vec<String> = mic
                            .into_iter()
                            .map(|app| app.id.trim().to_owned())
                            .filter(|id| !id.is_empty())
                            .collect();
                        ids.dedup();
                        apps.send_chat(capture::DISCLOSURE_MESSAGE.into(), ids)
                            .await
                    }
                };
                match sent {
                    Ok(result) => {
                        target = capture::disclosure_target(&result.platform, &result.surface);
                        if result.sent {
                            record_disclosure(&runtime, &session, target, Delivery::Sent, "").await;
                            let _ = this.update(cx, |this, _| {
                                this.schedule.disclosed.push_back(session.clone());
                                while this.schedule.disclosed.len() > MAX_DISCLOSED {
                                    this.schedule.disclosed.pop_front();
                                }
                            });
                            return;
                        }
                        reason = Some(result.warnings.join("; "))
                            .filter(|warnings| !warnings.is_empty())
                            .unwrap_or_else(|| "meeting chat mutation was rejected".into());
                    }
                    Err(error) => {
                        target = ("unknown", "unknown");
                        reason = error;
                    }
                }
            }
            record_disclosure(&runtime, &session, target, Delivery::NotSent, &reason).await;
            tracing::warn!(%reason, "meeting disclosure was not sent");
            let _ = this.update(cx, |_, cx| {
                warn(
                    "meeting-disclosure-send-failed",
                    capture::DISCLOSURE_FAILED,
                    cx,
                )
            });
        })
    }
}

/// Shipping's capture warnings: a `toast.warning` that stays until dismissed.
fn warn(id: &'static str, message: &'static str, cx: &mut gpui::App) {
    super::toasts::show(super::toasts::Toast::warning(message).id(id).sticky(), cx);
}

async fn transact(
    runtime: &RuntimeHandle,
    statements: Vec<anlg_db_execute::TransactionStatement>,
) -> Result<()> {
    runtime
        .submit(move |services| async move {
            services
                .executor
                .execute_transaction(statements)
                .await
                .map(|_| ())
                .map_err(failure)
        })?
        .receive()
        .await
}

/// Unlocked fork: "Also capture my screen when I present".
const OWN_SCREEN_SETTING: &str = "capture_own_shared_screen";

/// Saves a captured meeting window into the note's attachments and its shared screens.
async fn persist_screen(
    runtime: &RuntimeHandle,
    attachments: &crate::editor::AttachmentService,
    session: &SessionId,
    share: apps::ScreenShare,
) -> std::result::Result<(), String> {
    let Some(jpeg) = share.jpeg else {
        return Err("no image was captured".into());
    };
    let captured_at = now_iso();
    let name = format!("shared-screen-{}.jpg", captured_at.replace([':', '.'], "-"));
    let saved = attachments
        .import_bytes(session.clone(), name, jpeg)
        .await?;
    let statement = records::screen_statement(
        &session.0,
        &saved.id,
        share.platform.as_ref(),
        (share.width, share.height),
        share.own_screen,
        &captured_at,
        now_ms(),
    );
    transact(runtime, vec![statement])
        .await
        .map_err(|error| error.to_string())
}

/// Stores new chat and the consent replies among it; true when someone declined.
async fn persist_chat(
    runtime: &RuntimeHandle,
    session: &SessionId,
    entries: &[(apps::MeetingCapturedChatMessage, String)],
) -> Result<bool> {
    let captured_at = now_iso();
    transact(
        runtime,
        records::chat_statements(&session.0, entries, &captured_at, now_ms()),
    )
    .await?;
    let mut declined = false;
    for (message, _) in entries {
        let Some(consent) = capture::consent(&message.text) else {
            continue;
        };
        declined |= consent == Consent::Declined;
        let statement =
            capture::consent_statement(&session.0, message.sender.as_deref(), consent, &now_iso());
        if let Err(error) = transact(runtime, vec![statement]).await {
            tracing::warn!(%error, "failed to persist participant consent");
        }
    }
    Ok(declined)
}

async fn record_disclosure(
    runtime: &RuntimeHandle,
    session: &SessionId,
    target: (&str, &str),
    delivery: Delivery,
    reason: &str,
) {
    let statement = capture::disclosure_statement(&session.0, &now_iso(), target, delivery, reason);
    if let Err(error) = transact(runtime, vec![statement]).await {
        tracing::warn!(%error, "failed to persist disclosure attempt");
    }
}

/// Shipping's `readDueScheduledMeeting`: the event as stored now, if it is still due.
async fn read_due(runtime: &RuntimeHandle, event: &Arc<str>) -> Result<Option<Meeting>> {
    let event = event.clone();
    let rows = runtime
        .read(CancellationToken::new(), move |services| async move {
            services
                .executor
                .execute(
                    format!("{} AND e.id = ? LIMIT 1", auto_start::MEETINGS_SQL),
                    vec![json!(event)],
                )
                .await
                .map_err(failure)
        })?
        .receive()
        .await?;
    Ok(rows
        .first()
        .map(Meeting::from_row)
        .filter(|meeting| meeting.due(now_ms())))
}

/// The note may record automatically: still there, and not locked unless revealed.
async fn session_eligible(runtime: &RuntimeHandle, session: &SessionId) -> Result<bool> {
    let session = session.clone();
    let rows = runtime
        .read(CancellationToken::new(), move |services| async move {
            services
                .executor
                .execute(
                    "SELECT 1 FROM sessions WHERE id = ? AND deleted_at IS NULL AND (locked = 0 OR id IN (SELECT value FROM json_each(?)))"
                        .into(),
                    vec![json!(session), crate::meeting::access::param()],
                )
                .await
                .map_err(failure)
        })?
        .receive()
        .await?;
    Ok(!rows.is_empty())
}

#[cfg(test)]
mod tests {
    use desktop_runtime::Profile;
    use futures::executor::block_on;

    use super::*;

    #[gpui::test]
    fn schedule_watch_retries_failed_read_without_new_snapshot(cx: &mut gpui::TestAppContext) {
        struct Probe {
            _task: Task<()>,
            rows: Vec<Vec<Value>>,
        }

        cx.executor().allow_parking();
        let directory = tempfile::tempdir().unwrap();
        let (runtime, ready) = RuntimeHandle::start(Profile {
            database: directory.path().join("library.sqlite"),
        })
        .unwrap();
        block_on(ready.receive()).unwrap();

        let probe = cx.new(|cx| Probe {
            _task: spawn_schedule_watch(
                &runtime,
                "SELECT EXISTS(SELECT 1 FROM events) AS events",
                "SELECT id FROM retry_probe",
                cx,
                |probe: &mut Probe, rows, _| probe.rows.push(rows),
            ),
            rows: Vec::new(),
        });

        // Initial read fails because `retry_probe` does not exist yet.
        for _ in 0..20 {
            cx.run_until_parked();
            std::thread::sleep(Duration::from_millis(5));
        }
        assert!(probe.read_with(cx, |probe, _| probe.rows.is_empty()));

        // Create and populate `retry_probe` without touching `events` (no snapshot signal).
        block_on(
            runtime
                .submit(|services| async move {
                    services
                        .executor
                        .execute("CREATE TABLE retry_probe (id TEXT)".into(), vec![])
                        .await
                        .map_err(failure)?;
                    services
                        .executor
                        .execute(
                            "INSERT INTO retry_probe (id) VALUES ('recovered')".into(),
                            vec![],
                        )
                        .await
                        .map_err(failure)?;
                    Ok(())
                })
                .unwrap()
                .receive(),
        )
        .unwrap();

        cx.run_until_parked();
        cx.executor().advance_clock(READ_RETRY);
        for step in 0..400 {
            cx.run_until_parked();
            if probe.read_with(cx, |probe, _| !probe.rows.is_empty()) {
                break;
            }
            if step % 20 == 19 {
                cx.executor().advance_clock(READ_RETRY);
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        probe.read_with(cx, |probe, _| {
            assert_eq!(probe.rows.len(), 1);
            assert_eq!(probe.rows[0][0]["id"], "recovered");
        });
        drop(probe);
        block_on(runtime.shutdown()).unwrap();
    }
}
