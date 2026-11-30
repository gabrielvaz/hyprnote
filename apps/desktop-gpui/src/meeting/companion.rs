//! Unlocked fork: the meeting companion. While a meeting records, the floating bar becomes a
//! narrow pill docked at the screen's right edge with three buttons (open the note, the live
//! transcript, the meeting's snapshots) and a stop control. The transcript and snapshots open
//! as a dark card to the pill's left; one card at a time.
//!
//! The pill and its card share one transparent window. On macOS the window is moved and
//! resized through its native frame so the pill keeps its place on screen while the card
//! grows to the left, and dragging the pill only moves it up and down the edge.
// The companion is the fork's own design: a capsule pill and 16px-radius cards.
#![allow(clippy::disallowed_methods)]

use std::{
    collections::{HashMap, HashSet},
    path::PathBuf,
    rc::Rc,
    sync::Arc,
};

use anlg_listener_core::LiveTranscriptSegment;
use anlg_transcript::SpeakerLabeler;
use chrono::{DateTime, Local};
use desktop_runtime::{CancellationToken, RuntimeHandle, SessionId};
use gpui::{
    App, BoxShadow, Context, DispatchPhase, Entity, EventEmitter, FontWeight, Hsla, MouseButton,
    MouseDownEvent, MouseMoveEvent, MouseUpEvent, Pixels, Render, ScrollEvent, SharedString, Size,
    Subscription, Task, Window, canvas, div, point, prelude::*, px, rgb, size,
};
use serde_json::{Value, json};

use super::floating::{Bubble, bubbles, icon, shows_expand, stored_bubbles};
use super::live::{CaptureMode, LiveMeeting, LiveState, SessionMode};
use super::schedule::records::{self, ScreenRecord};
use super::widgets::dancing_bars;
use crate::editor::AttachmentService;
use crate::platform::windows::{Frame, FrameWindow};
use crate::ui::{a11y::Accessible, scroll::BottomAnchor};

/// Room around the pill and the card for their shadows.
pub const INSET: f32 = 10.;
pub const PILL_WIDTH: f32 = 56.;
const BUTTON: f32 = 40.;
const PILL_PADDING: f32 = 8.;
const BUTTON_GAP: f32 = 6.;
const STOP_SIZE: f32 = 28.;
const PANEL_GAP: f32 = 8.;
const DRAG_THRESHOLD: f32 = 3.;

const PILL_BG: u32 = 0x2c2c2e;
const CARD_BG: u32 = 0x1c1c1e;
const GREEN: u32 = 0x7ed321;
const STOP_RED: u32 = 0xff453a;
const WARNING_AMBER: u32 = 0xffb340;

pub const LIVE_UNAVAILABLE_TITLE: &str = "No live transcript";
pub const LIVE_UNAVAILABLE: &str =
    "This meeting is transcribed when it ends. Your recording is safe.";
const LIVE_WARNING_TITLE: &str = "Live transcript stopped";
const LIVE_PAUSED_TITLE: &str = "Live transcript paused";
const LISTENING_TITLE: &str = "Listening…";
const LISTENING_BODY: &str = "Words appear here as people speak.";
/// Unlocked fork: under a batch recording's chunk-transcribed words.
const CHUNKED_NOTE: &str = "Transcribing in 1-minute chunks · updates every minute";
const TURN_ON_LIVE: &str = "Turn on live transcript";
const TURN_ON_LIVE_NOTE: &str = "Opens Settings › Meetings. Starts with your next meeting.";
/// Side padding of the transcript card's empty state.
const EMPTY_PADDING: f32 = 24.;
pub const SCREEN_SETTINGS_URL: &str =
    "x-apple.systempreferences:com.apple.preference.security?Privacy_ScreenCapture";

/// The pill's height: three buttons, a divider and the stop control.
pub const fn pill_height() -> f32 {
    PILL_PADDING * 2. + BUTTON * 3. + BUTTON_GAP * 2. + BUTTON_GAP * 2. + 1. + STOP_SIZE
}

/// The pill's window when no card is open.
pub fn pill_slot() -> Size<Pixels> {
    size(px(PILL_WIDTH + INSET * 2.), px(pill_height() + INSET * 2.))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Panel {
    Transcript,
    Snapshots,
    /// "Stop recording?", the same question the chat bar's stop button asks.
    ConfirmStop,
}

impl Panel {
    fn size(self) -> (f32, f32) {
        match self {
            Self::Transcript | Self::Snapshots => (360., 420.),
            Self::ConfirmStop => (264., 150.),
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum CompanionEvent {
    Stop,
    OpenNote(SessionId),
    TakeSnapshot(SessionId),
    /// Automatic snapshots on (`true`) or off for this meeting only.
    SetAutoSnapshots(SessionId, bool),
    OpenScreenRecordingSettings,
    /// "Turn on live transcript": Settings › Meetings, where the live preview switch is.
    OpenMeetingSettings,
    /// The snapshots or transcript card opened: the host answers with `set_snapshot_status`.
    RefreshSnapshots(SessionId),
}

/// What the snapshots card shows about capture, filled in by the application.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct SnapshotStatus {
    /// Meeting-window capture exists on this build.
    pub available: bool,
    /// The `capture_shared_screens` setting.
    pub auto_setting: bool,
    pub off_for_meeting: bool,
    pub permission_denied: bool,
    /// The experimental `live_preview_apple_speech` setting is off, so a meeting the
    /// on-device live model cannot follow (not English) records without a live transcript.
    pub live_preview_off: bool,
}

pub type EventHandler = Rc<dyn Fn(&CompanionEvent, &mut App)>;

/// What the host needs to build the companion's snapshot list.
#[derive(Clone)]
pub struct CompanionDeps {
    pub runtime: RuntimeHandle,
    pub attachments: AttachmentService,
    pub on_event: EventHandler,
}

/// The window frame (AppKit coordinates, y up) for a pill whose slot top sits at `pill_top`,
/// plus where the pill and the card sit inside it, measured down from the window's top.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Layout {
    pub frame: Frame,
    pub pill_top: f32,
    pub pill_offset: f32,
    pub panel_offset: f32,
}

pub fn layout(pill_top: f32, panel: Option<(f32, f32)>, visible: Frame) -> Layout {
    let pill = pill_height() + INSET * 2.;
    let screen_top = visible.y + visible.height;
    let top = pill_top.min(screen_top).max(visible.y + pill);
    let (width, window_top, window_bottom, panel_top) = match panel {
        None => (PILL_WIDTH + INSET * 2., top, top - pill, top),
        Some((width, height)) => {
            let card = height + INSET * 2.;
            let card_top = top.min(screen_top).max(visible.y + card);
            (
                width + PANEL_GAP + PILL_WIDTH + INSET * 2.,
                top.max(card_top),
                (top - pill).min(card_top - card),
                card_top,
            )
        }
    };
    Layout {
        frame: Frame {
            x: visible.x + visible.width - width,
            y: window_bottom,
            width,
            height: window_top - window_bottom,
        },
        pill_top: top,
        pill_offset: window_top - top,
        panel_offset: window_top - panel_top,
    }
}

struct Drag {
    press_y: f32,
    start_top: f32,
    moved: bool,
}

struct Snapshots {
    session: SessionId,
    screens: Vec<ScreenRecord>,
    sources: HashMap<String, Arc<PathBuf>>,
    resolving: HashSet<String>,
    _watch: Task<()>,
}

pub struct MeetingCompanion {
    live: Entity<LiveState>,
    session: Option<SessionId>,
    panel: Option<Panel>,
    labeler: SpeakerLabeler,
    bubbles: Vec<Bubble>,
    segments: Option<Arc<[Arc<LiveTranscriptSegment>]>>,
    /// Unlocked fork: a batch recording's stored words, transcribed a ~1-minute chunk at a
    /// time while it records, and the watch that keeps them current.
    stored: Vec<Bubble>,
    stored_watch: Option<(SessionId, Task<()>)>,
    scroll: BottomAnchor,
    deps: Option<CompanionDeps>,
    snapshots: Option<Snapshots>,
    status: SnapshotStatus,
    taking: bool,
    snapshot_message: Option<SharedString>,
    native: Option<Rc<dyn FrameWindow>>,
    pill_top: Option<f32>,
    pill_offset: f32,
    panel_offset: f32,
    drag: Option<Drag>,
    just_dragged: bool,
    _observe: Subscription,
}

impl EventEmitter<CompanionEvent> for MeetingCompanion {}

impl MeetingCompanion {
    pub fn new(
        live: Entity<LiveState>,
        deps: Option<CompanionDeps>,
        native: Option<Box<dyn FrameWindow>>,
        cx: &mut Context<Self>,
    ) -> Self {
        let observe = cx.observe(&live, |this, _, cx| this.refresh(cx));
        let mut companion = Self {
            live,
            session: None,
            panel: None,
            labeler: SpeakerLabeler::new(),
            bubbles: Vec::new(),
            segments: None,
            stored: Vec::new(),
            stored_watch: None,
            scroll: BottomAnchor::new(true),
            deps,
            snapshots: None,
            status: SnapshotStatus::default(),
            taking: false,
            snapshot_message: None,
            native: native.map(Rc::from),
            pill_top: None,
            pill_offset: 0.,
            panel_offset: 0.,
            drag: None,
            just_dragged: false,
            _observe: observe,
        };
        companion.refresh(cx);
        companion
    }

    /// Whether a card is open; the host saves it while the window is hidden.
    pub fn expanded(&self) -> bool {
        self.panel.is_some()
    }

    pub fn panel(&self) -> Option<Panel> {
        self.panel
    }

    /// Opens the live transcript card, or closes whatever card is open.
    pub fn set_expanded(&mut self, expanded: bool, cx: &mut Context<Self>) {
        self.set_panel(expanded.then_some(Panel::Transcript), cx);
    }

    pub fn set_panel(&mut self, panel: Option<Panel>, cx: &mut Context<Self>) {
        if self.panel == panel {
            return;
        }
        self.panel = panel;
        match panel {
            Some(Panel::Transcript) => {
                self.scroll.scroll_to_bottom();
                // The empty state offers the live preview setting only while it is off.
                if let Some(session) = self.session.clone() {
                    cx.emit(CompanionEvent::RefreshSnapshots(session));
                }
            }
            Some(Panel::Snapshots) => {
                self.snapshot_message = None;
                if let Some(session) = self.session.clone() {
                    cx.emit(CompanionEvent::RefreshSnapshots(session));
                }
            }
            _ => {}
        }
        self.relayout(cx);
    }

    fn toggle(&mut self, panel: Panel, cx: &mut Context<Self>) {
        let next = (self.panel != Some(panel)).then_some(panel);
        self.set_panel(next, cx);
    }

    /// The pill's top-left corner inside the window, for the host to remember.
    pub fn pill_origin_in_window(&self, window: &Window) -> gpui::Point<Pixels> {
        let width = window.viewport_size().width;
        point(width - pill_slot().width, px(self.pill_offset))
    }

    pub fn set_snapshot_status(&mut self, status: SnapshotStatus, cx: &mut Context<Self>) {
        if self.status != status {
            self.status = status;
            cx.notify();
        }
    }

    /// The answer to a "Take snapshot".
    pub fn snapshot_finished(&mut self, result: Result<(), String>, cx: &mut Context<Self>) {
        self.taking = false;
        self.snapshot_message = match result {
            Ok(()) => Some("Snapshot saved to the note.".into()),
            Err(error) => Some(format!("Couldn't take a snapshot: {error}").into()),
        };
        cx.notify();
    }

    fn refresh(&mut self, cx: &mut Context<Self>) {
        let Some(live) = self.live.read(cx).current().cloned() else {
            return;
        };
        if self.session.as_ref() != Some(&live.session) {
            self.session = Some(live.session.clone());
            self.labeler = SpeakerLabeler::new();
            self.bubbles.clear();
            self.segments = None;
            self.scroll.pin();
            self.taking = false;
            self.snapshot_message = None;
            self.watch_snapshots(live.session.clone(), cx);
        }
        let changed = self
            .segments
            .as_ref()
            .is_none_or(|segments| !Arc::ptr_eq(segments, &live.segments));
        if changed {
            self.bubbles = bubbles(&live.segments, &mut self.labeler);
            self.segments = Some(live.segments.clone());
        }
        let chunked = live.mode == SessionMode::Active && live.capture == CaptureMode::RecordOnly;
        if !chunked {
            self.stored_watch = None;
            self.stored.clear();
        } else if self
            .stored_watch
            .as_ref()
            .is_none_or(|(session, _)| *session != live.session)
        {
            self.stored.clear();
            self.watch_stored(live.session.clone(), cx);
        }
        cx.notify();
    }

    /// Unlocked fork: follows the session's stored transcript while a batch recording runs,
    /// the words `capture::repair_once` saves from each recovered chunk.
    fn watch_stored(&mut self, session: SessionId, cx: &mut Context<Self>) {
        let Some(deps) = self.deps.clone() else {
            return;
        };
        let reply = deps.runtime.watch_query(
            crate::editor::transcript::stored_query().into(),
            vec![json!(session)],
        );
        let watch = cx.spawn(async move |this, cx| {
            let Ok(mut watch) = async { reply?.receive().await }.await else {
                return;
            };
            loop {
                if watch.terminal_error().is_some() {
                    break;
                }
                let rows = watch.snapshots.borrow_and_update().rows.clone();
                let lines = cx
                    .background_executor()
                    .spawn(async move { crate::editor::transcript::stored_lines(&rows) })
                    .await;
                if this
                    .update(cx, |this, cx| {
                        if let Ok(lines) = lines {
                            let stored = stored_bubbles(lines);
                            if stored != this.stored {
                                this.stored = stored;
                                cx.notify();
                            }
                        }
                    })
                    .is_err()
                    || watch.snapshots.changed().await.is_err()
                {
                    break;
                }
            }
            let _ = watch.unsubscribe().await;
        });
        self.stored_watch = Some((session, watch));
    }

    fn watch_snapshots(&mut self, session: SessionId, cx: &mut Context<Self>) {
        let Some(deps) = self.deps.clone() else {
            return;
        };
        let reply = deps.runtime.watch_query(
            "SELECT id, body FROM session_documents
                WHERE session_id = ? AND kind = 'meeting_screen' AND deleted_at IS NULL
                ORDER BY sort_order DESC, created_at DESC, id DESC"
                .into(),
            vec![json!(session)],
        );
        let watch = cx.spawn(async move |this, cx| {
            let Ok(mut watch) = async { reply?.receive().await }.await else {
                return;
            };
            loop {
                if watch.terminal_error().is_some() || watch.errors.try_recv().is_ok() {
                    break;
                }
                let rows = watch.snapshots.borrow_and_update().rows.clone();
                if this
                    .update(cx, |this, cx| this.replace_snapshots(&rows, cx))
                    .is_err()
                    || watch.snapshots.changed().await.is_err()
                {
                    break;
                }
            }
            let _ = watch.unsubscribe().await;
        });
        self.snapshots = Some(Snapshots {
            session,
            screens: Vec::new(),
            sources: HashMap::new(),
            resolving: HashSet::new(),
            _watch: watch,
        });
    }

    fn replace_snapshots(&mut self, rows: &[Value], cx: &mut Context<Self>) {
        let screens = records::parse_screens(rows);
        let Some(snapshots) = self.snapshots.as_mut() else {
            return;
        };
        let pending: Vec<String> = screens
            .iter()
            .map(|record| record.attachment_id.clone())
            .filter(|id| !snapshots.sources.contains_key(id) && !snapshots.resolving.contains(id))
            .collect();
        if screens != snapshots.screens {
            snapshots.screens = screens;
            cx.notify();
        }
        let Some(deps) = self.deps.clone() else {
            return;
        };
        for id in pending {
            snapshots.resolving.insert(id.clone());
            let session = snapshots.session.clone();
            let attachments = deps.attachments.clone();
            cx.spawn(async move |this, cx| {
                let result = attachments
                    .resolve(session, id.clone(), CancellationToken::new())
                    .await;
                let _ = this.update(cx, |this, cx| {
                    if let Some(snapshots) = this.snapshots.as_mut() {
                        snapshots.resolving.remove(&id);
                        if let Ok(preview) = result {
                            snapshots.sources.insert(id, preview.path);
                            cx.notify();
                        }
                    }
                });
            })
            .detach();
        }
    }

    /// Moves the native window to the current layout, outside this update: AppKit reports
    /// frame changes synchronously and GPUI drops them while the app is borrowed.
    fn relayout(&mut self, cx: &mut Context<Self>) {
        if let Some(native) = self.native.clone()
            && let (Ok(frame), Ok(visible)) = (native.frame(), native.visible_frame())
        {
            let top = self
                .pill_top
                .unwrap_or(frame.y + frame.height - self.pill_offset);
            let next = layout(top, self.panel.map(Panel::size), visible);
            self.pill_top = Some(next.pill_top);
            self.pill_offset = next.pill_offset;
            self.panel_offset = next.panel_offset;
            if next.frame != frame {
                cx.spawn(async move |_, _| native.set_frame(next.frame))
                    .detach();
            }
        }
        cx.notify();
    }

    fn press(&mut self, event: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        self.just_dragged = false;
        let Some(native) = self.native.clone() else {
            // Without a native frame the pill moves like any window.
            window.start_window_move();
            return;
        };
        let start_top = match self.pill_top {
            Some(top) => top,
            None => match native.frame() {
                Ok(frame) => frame.y + frame.height - self.pill_offset,
                Err(_) => return,
            },
        };
        self.pill_top = Some(start_top);
        self.drag = Some(Drag {
            press_y: f32::from(window.bounds().origin.y + event.position.y),
            start_top,
            moved: false,
        });
        cx.notify();
    }

    fn drag_to(&mut self, event: &MouseMoveEvent, window: &mut Window, cx: &mut Context<Self>) {
        if event.pressed_button != Some(MouseButton::Left) {
            self.release(cx);
            return;
        }
        let Some(drag) = self.drag.as_mut() else {
            return;
        };
        // Screen y grows downward here; AppKit's grows upward.
        let delta = f32::from(window.bounds().origin.y + event.position.y) - drag.press_y;
        if !drag.moved && delta.abs() < DRAG_THRESHOLD {
            return;
        }
        drag.moved = true;
        self.pill_top = Some(drag.start_top - delta);
        self.relayout(cx);
    }

    fn release(&mut self, cx: &mut Context<Self>) {
        if let Some(drag) = self.drag.take() {
            self.just_dragged = drag.moved;
            cx.notify();
        }
    }

    /// A press that ended a drag is not a click.
    fn clicked(&self) -> bool {
        !self.just_dragged && !self.drag.as_ref().is_some_and(|drag| drag.moved)
    }

    fn live(&self, cx: &App) -> Option<LiveMeeting> {
        self.live.read(cx).current().cloned()
    }

    fn pill(&self, live: &LiveMeeting, cx: &mut Context<Self>) -> impl IntoElement {
        let green: Hsla = rgb(GREEN).into();
        let active = |panel: Panel| self.panel == Some(panel);
        let button = |id: &'static str, label: &'static str, on: bool| {
            div()
                .id(id)
                .a11y_button(label)
                .size(px(BUTTON))
                .flex_shrink_0()
                .flex()
                .items_center()
                .justify_center()
                .rounded(px(12.))
                .cursor_pointer()
                .when(on, |button| button.bg(gpui::white().opacity(0.14)))
                .when(!on, |button| {
                    button.hover(|style| style.bg(gpui::white().opacity(0.08)))
                })
        };
        let level = if live.warning.is_some() {
            0.
        } else {
            live.amplitude
        };
        let stop_red: Hsla = rgb(STOP_RED).into();
        div()
            .id("companion-pill")
            .a11y_group(gpui::Role::Toolbar, "Meeting")
            .w(px(PILL_WIDTH))
            .h(px(pill_height()))
            .flex()
            .flex_col()
            .items_center()
            .py(px(PILL_PADDING))
            .gap(px(BUTTON_GAP))
            .rounded(px(PILL_WIDTH / 2.))
            .bg(rgb(PILL_BG))
            .border_1()
            .border_color(gpui::white().opacity(0.12))
            .shadow(vec![BoxShadow {
                color: gpui::black().opacity(0.35),
                offset: point(px(0.), px(3.)),
                blur_radius: px(8.),
                spread_radius: px(0.),
                inset: false,
            }])
            .child(
                button("companion-open-note", "Open meeting note", false)
                    .child(icon(
                        "meeting/AnarlogMarkIcon.svg",
                        22.,
                        gpui::white().opacity(0.92),
                    ))
                    .on_click(cx.listener(|this, _, _, cx| {
                        if this.clicked()
                            && let Some(session) = this.session.clone()
                        {
                            cx.emit(CompanionEvent::OpenNote(session));
                        }
                    })),
            )
            .child(
                button(
                    "companion-transcript",
                    "Live transcript",
                    active(Panel::Transcript),
                )
                .aria_expanded(active(Panel::Transcript))
                .child(dancing_bars("companion-level", level, green))
                .on_click(cx.listener(|this, _, _, cx| {
                    if this.clicked() {
                        this.toggle(Panel::Transcript, cx);
                    }
                })),
            )
            .child(
                button("companion-snapshots", "Snapshots", active(Panel::Snapshots))
                    .aria_expanded(active(Panel::Snapshots))
                    .child(icon("meeting/SnapshotFrameIcon.svg", 20., green))
                    .on_click(cx.listener(|this, _, _, cx| {
                        if this.clicked() {
                            this.toggle(Panel::Snapshots, cx);
                        }
                    })),
            )
            .child(div().w(px(24.)).h(px(1.)).bg(gpui::white().opacity(0.12)))
            .child(
                div()
                    .id("companion-stop")
                    .a11y_button("Stop recording")
                    .size(px(STOP_SIZE))
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded_full()
                    .cursor_pointer()
                    .when(active(Panel::ConfirmStop), |stop| {
                        stop.bg(stop_red.opacity(0.22))
                    })
                    .hover(|style| style.bg(stop_red.opacity(0.22)))
                    .child(div().size(px(10.)).rounded(px(2.)).bg(stop_red))
                    .on_click(cx.listener(|this, _, _, cx| {
                        if this.clicked() {
                            this.toggle(Panel::ConfirmStop, cx);
                        }
                    })),
            )
    }

    fn card(&self, panel: Panel) -> gpui::Stateful<gpui::Div> {
        let (width, height) = panel.size();
        div()
            .id("companion-card")
            .w(px(width))
            .h(px(height))
            .flex()
            .flex_col()
            .overflow_hidden()
            .rounded(px(16.))
            .bg(rgb(CARD_BG))
            .border_1()
            .border_color(gpui::white().opacity(0.1))
            .text_color(gpui::white())
            .shadow(vec![BoxShadow {
                color: gpui::black().opacity(0.4),
                offset: point(px(0.), px(4.)),
                blur_radius: px(8.),
                spread_radius: px(0.),
                inset: false,
            }])
            // Clicks inside the card never start a pill drag.
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
    }

    fn header(title: &'static str) -> gpui::Div {
        div()
            .flex_shrink_0()
            .flex()
            .items_center()
            .gap(px(8.))
            .px(px(16.))
            .pt(px(14.))
            .pb(px(10.))
            .text_size(px(13.))
            .font_weight(FontWeight::SEMIBOLD)
            .child(title)
    }

    fn transcript_card(&self, live: &LiveMeeting, cx: &mut Context<Self>) -> impl IntoElement {
        let muted = gpui::white().opacity(0.6);
        // Unlocked fork: with no live words, a batch recording shows its chunk-transcribed ones.
        let chunked = self.bubbles.is_empty() && !self.stored.is_empty();
        let shown = if chunked { &self.stored } else { &self.bubbles };
        let unavailable = !shows_expand(live) && shown.is_empty();
        let notice = live
            .warning
            .clone()
            .or_else(|| live.paused.clone())
            .or_else(|| chunked.then(|| CHUNKED_NOTE.into()));
        let mut previous: Option<&Bubble> = None;
        let mut rows = Vec::new();
        for bubble in shown {
            let label = previous.is_none_or(|previous| {
                previous.speaker != bubble.speaker || previous.is_self != bubble.is_self
            });
            rows.push(bubble_row(bubble, label).into_any_element());
            previous = Some(bubble);
        }
        self.scroll.sync_render(true);
        let body = if unavailable || shown.is_empty() {
            let state = if let Some(warning) = live.warning.clone() {
                EmptyState::warning(LIVE_WARNING_TITLE, warning)
            } else if unavailable {
                EmptyState::quiet(
                    "meeting/AudioWaveformIcon.svg",
                    LIVE_UNAVAILABLE_TITLE,
                    LIVE_UNAVAILABLE.into(),
                )
            } else if let Some(paused) = live.paused.clone() {
                EmptyState::quiet("meeting/PauseIcon.svg", LIVE_PAUSED_TITLE, paused)
            } else {
                EmptyState::quiet(
                    "meeting/AudioWaveformIcon.svg",
                    LISTENING_TITLE,
                    LISTENING_BODY.into(),
                )
            };
            // Only a meeting that records for a later transcript by choice, with the live
            // preview switched off, gains anything from the setting.
            let offer_live = unavailable
                && live.warning.is_none()
                && live.capture == CaptureMode::RecordOnly
                && self.status.live_preview_off;
            empty_state(state)
                .when(offer_live, |view| {
                    view.child(
                        div()
                            .id("companion-turn-on-live")
                            .a11y_button(TURN_ON_LIVE)
                            .mt(px(6.))
                            .h(px(30.))
                            .px(px(14.))
                            .flex()
                            .items_center()
                            .justify_center()
                            .rounded(px(9.))
                            .bg(gpui::white().opacity(0.12))
                            .hover(|style| style.bg(gpui::white().opacity(0.18)))
                            .cursor_pointer()
                            .text_size(px(12.))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(gpui::white().opacity(0.92))
                            .child(TURN_ON_LIVE)
                            .on_click(cx.listener(|_, _, _, cx| {
                                cx.emit(CompanionEvent::OpenMeetingSettings)
                            })),
                    )
                    .child(
                        empty_text_block()
                            .text_size(px(11.))
                            .line_height(px(15.))
                            .text_color(gpui::white().opacity(0.45))
                            .child(TURN_ON_LIVE_NOTE),
                    )
                })
                .into_any_element()
        } else {
            div()
                .id("companion-transcript-scroll")
                .flex_1()
                .min_h_0()
                .overflow_y_scroll()
                .track_scroll(self.scroll.handle())
                .on_scroll(cx.listener(|this, event: &ScrollEvent, window, cx| {
                    if this.scroll.on_scroll(event, window) {
                        cx.notify();
                    }
                }))
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(8.))
                        .px(px(14.))
                        .children(rows)
                        .when_some(notice, |view, notice| {
                            // Under the transcript: a warning in amber with its icon, a pause in
                            // gray. Fixed width so long capture errors wrap inside the card.
                            let warning = live.warning.is_some();
                            let color: Hsla = if warning {
                                rgb(WARNING_AMBER).into()
                            } else {
                                muted
                            };
                            view.child(
                                div()
                                    .py(px(6.))
                                    .flex()
                                    .items_start()
                                    .justify_center()
                                    .gap(px(6.))
                                    .when(warning, |row| {
                                        row.child(div().pt(px(1.)).child(icon(
                                            "meeting/AlertCircleIcon.svg",
                                            14.,
                                            color,
                                        )))
                                    })
                                    .child(
                                        div()
                                            .w(px(Panel::Transcript.size().0
                                                - 28.
                                                - if warning { 20. } else { 0. }))
                                            .flex_shrink_0()
                                            .when(!warning, |text| text.text_center())
                                            .text_size(px(12.))
                                            .line_height(px(17.))
                                            .text_color(color)
                                            .child(notice),
                                    ),
                            )
                        })
                        .child(div().h(px(14.)).flex_shrink_0()),
                )
                .into_any_element()
        };
        self.card(Panel::Transcript)
            .a11y_group(gpui::Role::Group, "Live transcript")
            .child(Self::header("Live transcript").child(
                div().size(px(7.)).rounded_full().bg(rgb(if unavailable {
                    0x8e8e93
                } else {
                    GREEN
                })),
            ))
            .child(body)
    }

    fn snapshots_card(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let muted = gpui::white().opacity(0.6);
        let screens: &[ScreenRecord] = self
            .snapshots
            .as_ref()
            .map_or(&[], |snapshots| &snapshots.screens);
        let count = screens.len();
        let status = &self.status;
        let primary = div()
            .id("companion-take-snapshot")
            .a11y_button("Take snapshot")
            .a11y_disabled(self.taking)
            .h(px(34.))
            .w_full()
            .flex()
            .items_center()
            .justify_center()
            .gap(px(8.))
            .rounded(px(10.))
            .bg(rgb(GREEN))
            .text_color(rgb(0x14210a))
            .text_size(px(13.))
            .font_weight(FontWeight::SEMIBOLD)
            .when(self.taking, |button| button.opacity(0.6))
            .when(!self.taking, |button| {
                button.cursor_pointer().hover(|style| style.opacity(0.9))
            })
            .child(icon(
                "meeting/SnapshotFrameIcon.svg",
                15.,
                rgb(0x14210a).into(),
            ))
            .child(if self.taking {
                "Taking snapshot…"
            } else {
                "Take snapshot"
            })
            .on_click(cx.listener(|this, _, _, cx| {
                if !this.taking
                    && let Some(session) = this.session.clone()
                {
                    this.taking = true;
                    this.snapshot_message = None;
                    cx.emit(CompanionEvent::TakeSnapshot(session));
                    cx.notify();
                }
            }));
        let permission = div()
            .flex()
            .flex_col()
            .gap(px(10.))
            .p(px(12.))
            .rounded(px(12.))
            .bg(gpui::white().opacity(0.06))
            .child(
                div()
                    .text_size(px(12.))
                    .line_height(px(17.))
                    .text_color(gpui::white().opacity(0.85))
                    .child(
                        "Snapshots need Screen Recording permission. Allow Anarlog in System Settings, then come back.",
                    ),
            )
            .child(
                div()
                    .id("companion-open-settings")
                    .a11y_button("Open System Settings")
                    .h(px(30.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded(px(9.))
                    .bg(gpui::white().opacity(0.12))
                    .hover(|style| style.bg(gpui::white().opacity(0.18)))
                    .cursor_pointer()
                    .text_size(px(12.))
                    .font_weight(FontWeight::MEDIUM)
                    .child("Open System Settings")
                    .on_click(cx.listener(|_, _, _, cx| {
                        cx.emit(CompanionEvent::OpenScreenRecordingSettings)
                    })),
            );
        let auto_row = if status.auto_setting {
            let on = status.off_for_meeting;
            div()
                .id("companion-auto-off")
                .a11y_switch("Turn off for this meeting", on)
                .flex()
                .items_center()
                .justify_between()
                .gap(px(8.))
                .cursor_pointer()
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .child(
                            div()
                                .text_size(px(12.))
                                .text_color(gpui::white().opacity(0.9))
                                .child("Turn off for this meeting"),
                        )
                        .child(div().text_size(px(11.)).text_color(muted).child(if on {
                            "Automatic snapshots are paused."
                        } else {
                            "Shared screens are captured automatically."
                        })),
                )
                .child(switch(on))
                .on_click(cx.listener(move |this, _, _, cx| {
                    if let Some(session) = this.session.clone() {
                        this.status.off_for_meeting = !on;
                        cx.emit(CompanionEvent::SetAutoSnapshots(session, on));
                        cx.notify();
                    }
                }))
                .into_any_element()
        } else {
            div()
                .text_size(px(11.))
                .text_color(muted)
                .child("Automatic snapshots are off in Settings.")
                .into_any_element()
        };
        let grid = div()
            .grid()
            .grid_cols(2)
            .gap(px(10.))
            .children(screens.iter().map(|record| {
                let source = self
                    .snapshots
                    .as_ref()
                    .and_then(|snapshots| snapshots.sources.get(&record.attachment_id));
                div()
                    .flex()
                    .flex_col()
                    .gap(px(4.))
                    .child(
                        div()
                            .w_full()
                            .aspect_ratio(16. / 9.)
                            .overflow_hidden()
                            .rounded(px(8.))
                            .bg(gpui::white().opacity(0.08))
                            .children(source.map(|path| {
                                gpui::img(path.as_ref().clone())
                                    .size_full()
                                    .rounded(px(8.))
                                    .object_fit(gpui::ObjectFit::Cover)
                            })),
                    )
                    .child(
                        div()
                            .text_size(px(11.))
                            .text_color(muted)
                            .child(local_time(&record.captured_at)),
                    )
            }));
        self.card(Panel::Snapshots)
            .a11y_group(gpui::Role::Group, "Snapshots")
            .child(
                Self::header("Snapshots").child(
                    div()
                        .px(px(7.))
                        .h(px(18.))
                        .flex()
                        .items_center()
                        .rounded_full()
                        .bg(gpui::white().opacity(0.12))
                        .text_size(px(11.))
                        .font_weight(FontWeight::MEDIUM)
                        .child(count.to_string()),
                ),
            )
            .child(
                div()
                    .flex_shrink_0()
                    .flex()
                    .flex_col()
                    .gap(px(10.))
                    .px(px(16.))
                    .pb(px(12.))
                    .map(|view| {
                        if !status.available {
                            view.child(
                                div()
                                    .text_size(px(12.))
                                    .text_color(muted)
                                    .child("Snapshots aren't available on this device."),
                            )
                        } else if status.permission_denied {
                            view.child(permission)
                        } else {
                            view.child(primary)
                        }
                    })
                    .when_some(self.snapshot_message.clone(), |view, message| {
                        view.child(div().text_size(px(11.)).text_color(muted).child(message))
                    })
                    .child(auto_row),
            )
            .child(div().h(px(1.)).bg(gpui::white().opacity(0.08)))
            .child(
                div()
                    .id("companion-snapshot-list")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .px(px(16.))
                    .py(px(12.))
                    .map(|view| {
                        if count == 0 {
                            view.child(
                                div()
                                    .pt(px(24.))
                                    .text_center()
                                    .text_size(px(12.))
                                    .text_color(muted)
                                    .child("No snapshots yet."),
                            )
                        } else {
                            view.child(grid)
                        }
                    }),
            )
    }

    fn confirm_stop_card(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let button = |id: &'static str, label: &'static str| {
            div()
                .id(id)
                .a11y_button(label)
                .h(px(32.))
                .flex()
                .items_center()
                .justify_center()
                .rounded(px(10.))
                .cursor_pointer()
                .text_size(px(13.))
                .font_weight(FontWeight::MEDIUM)
                .child(label)
        };
        self.card(Panel::ConfirmStop)
            .a11y_dialog("Stop recording?")
            .p(px(16.))
            .gap(px(14.))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(4.))
                    .text_center()
                    .child(
                        div()
                            .text_size(px(13.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child("Stop recording?"),
                    )
                    .child(
                        div()
                            .text_size(px(12.))
                            .line_height(px(17.))
                            .text_color(gpui::white().opacity(0.7))
                            .child("The transcript is finalized once recording stops."),
                    ),
            )
            .child(
                div()
                    .grid()
                    .grid_cols(2)
                    .gap(px(8.))
                    .child(
                        button("companion-keep", "Keep recording")
                            .bg(gpui::white().opacity(0.1))
                            .hover(|style| style.bg(gpui::white().opacity(0.16)))
                            .on_click(cx.listener(|this, _, _, cx| this.set_panel(None, cx))),
                    )
                    .child(
                        button("companion-confirm-stop", "Stop")
                            .bg(rgb(STOP_RED))
                            .hover(|style| style.opacity(0.9))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.set_panel(None, cx);
                                cx.emit(CompanionEvent::Stop);
                            })),
                    ),
            )
    }
}

/// What the transcript card shows before (or instead of) any transcript.
struct EmptyState {
    icon: &'static str,
    icon_color: Hsla,
    title: &'static str,
    body: SharedString,
}

impl EmptyState {
    fn quiet(icon: &'static str, title: &'static str, body: SharedString) -> Self {
        Self {
            icon,
            icon_color: gpui::white().opacity(0.4),
            title,
            body,
        }
    }

    fn warning(title: &'static str, body: SharedString) -> Self {
        Self {
            icon: "meeting/AlertCircleIcon.svg",
            icon_color: rgb(WARNING_AMBER).into(),
            title,
            body,
        }
    }
}

/// A text block exactly as wide as the card's content, so it wraps. Percentage widths did not
/// reach text inside the centred column, which then ran on one line past both card edges.
fn empty_text_block() -> gpui::Div {
    div()
        .w(px(Panel::Transcript.size().0 - EMPTY_PADDING * 2.))
        .flex_shrink_0()
        .text_center()
}

fn empty_state(state: EmptyState) -> gpui::Div {
    div()
        .flex_1()
        .min_h_0()
        .flex()
        .flex_col()
        .items_center()
        .justify_center()
        .gap(px(6.))
        .px(px(EMPTY_PADDING))
        .pb(px(EMPTY_PADDING))
        .child(
            div()
                .size(px(44.))
                .mb(px(4.))
                .flex()
                .items_center()
                .justify_center()
                .rounded_full()
                .bg(gpui::white().opacity(0.06))
                .child(icon(state.icon, 22., state.icon_color)),
        )
        .child(
            empty_text_block()
                .text_size(px(14.))
                .line_height(px(19.))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(gpui::white().opacity(0.92))
                .child(state.title),
        )
        .child(
            empty_text_block()
                .text_size(px(12.))
                .line_height(px(17.))
                .text_color(gpui::white().opacity(0.6))
                .child(state.body),
        )
}

fn switch(on: bool) -> impl IntoElement {
    div()
        .w(px(30.))
        .h(px(18.))
        .flex_shrink_0()
        .flex()
        .items_center()
        .p(px(2.))
        .rounded_full()
        .bg(if on {
            Hsla::from(rgb(GREEN))
        } else {
            gpui::white().opacity(0.2)
        })
        .when(on, |track| track.justify_end())
        .child(div().size(px(14.)).rounded_full().bg(gpui::white()))
}

fn local_time(captured_at: &str) -> String {
    DateTime::parse_from_rfc3339(captured_at)
        .map(|time| time.with_timezone(&Local).format("%-I:%M %p").to_string())
        .unwrap_or_default()
}

fn bubble_row(bubble: &Bubble, label: bool) -> impl IntoElement {
    let content = div()
        .max_w(px(270.))
        .flex()
        .flex_col()
        .gap(px(3.))
        .when(bubble.is_self, |view| view.items_end())
        .when(label, |view| {
            view.child(
                div()
                    .px(px(4.))
                    .text_size(px(10.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(gpui::white().opacity(0.55))
                    .child(bubble.speaker.clone()),
            )
        })
        .child(
            div()
                .px(px(11.))
                .py(px(7.))
                .rounded(px(14.))
                .bg(if bubble.is_self {
                    Hsla::from(rgb(GREEN)).opacity(0.22)
                } else {
                    gpui::white().opacity(0.08)
                })
                .when(bubble.overlaps_previous || bubble.overlaps_next, |view| {
                    view.border_1().border_color(gpui::white().opacity(0.25))
                })
                .text_size(px(13.))
                .line_height(px(18.))
                .text_color(gpui::white())
                .child(bubble.text.clone()),
        );
    div()
        .w_full()
        .flex()
        .when(bubble.is_self, |row| row.justify_end())
        .child(content)
}

impl Render for MeetingCompanion {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let Some(live) = self.live(cx) else {
            return div().id("meeting-companion").size_full();
        };
        // Without a native frame (other platforms) the window only grows to fit the card.
        if self.native.is_none() {
            let wanted = match self.panel.map(Panel::size) {
                None => pill_slot(),
                Some((width, height)) => size(
                    px(width + PANEL_GAP + PILL_WIDTH + INSET * 2.),
                    px(height.max(pill_height()) + INSET * 2.),
                ),
            };
            if window.viewport_size() != wanted {
                window.defer(cx, move |window, _| window.resize(wanted));
            }
        }
        let card = self.panel.map(|panel| match panel {
            Panel::Transcript => self.transcript_card(&live, cx).into_any_element(),
            Panel::Snapshots => self.snapshots_card(cx).into_any_element(),
            Panel::ConfirmStop => self.confirm_stop_card(cx).into_any_element(),
        });
        let dragging = self.drag.is_some();
        let entity = cx.entity();
        div()
            .id("meeting-companion")
            .size_full()
            .relative()
            .when(dragging, |view| {
                // While dragging, follow the pointer even when it outruns the window.
                view.child(
                    canvas(
                        |_, _, _| {},
                        move |_, _, window, _| {
                            let moved = entity.clone();
                            window.on_mouse_event(
                                move |event: &MouseMoveEvent, phase, window, cx| {
                                    if phase == DispatchPhase::Bubble {
                                        moved
                                            .update(cx, |this, cx| this.drag_to(event, window, cx));
                                    }
                                },
                            );
                            let released = entity.clone();
                            window.on_mouse_event(move |_: &MouseUpEvent, phase, _, cx| {
                                if phase == DispatchPhase::Bubble {
                                    released.update(cx, |this, cx| this.release(cx));
                                }
                            });
                        },
                    )
                    .absolute()
                    .size_full(),
                )
            })
            .children(card.map(|card| {
                div()
                    .absolute()
                    .top(px(self.panel_offset + INSET))
                    .right(px(INSET + PILL_WIDTH + PANEL_GAP))
                    .child(card)
            }))
            .child(
                div()
                    .absolute()
                    .top(px(self.pill_offset + INSET))
                    .right(px(INSET))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, event: &MouseDownEvent, window, cx| {
                            this.press(event, window, cx)
                        }),
                    )
                    .child(self.pill(&live, cx)),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SCREEN: Frame = Frame {
        x: 0.,
        y: 0.,
        width: 1440.,
        height: 900.,
    };

    #[test]
    fn the_pill_docks_right_and_its_card_grows_left_inside_the_screen() {
        let pill = pill_height() + INSET * 2.;
        let docked = layout(600., None, SCREEN);
        assert_eq!(docked.frame.x + docked.frame.width, 1440.);
        assert_eq!(docked.frame.height, pill);
        assert_eq!(docked.pill_offset, 0.);
        // Near the bottom the card is pushed up while the pill stays put.
        let low = layout(pill + 20., Some((360., 420.)), SCREEN);
        assert_eq!(low.pill_top, pill + 20.);
        assert_eq!(low.frame.y, 0.);
        assert!(low.panel_offset == 0. && low.pill_offset > 0.);
        assert_eq!(low.frame.width, 360. + PANEL_GAP + PILL_WIDTH + INSET * 2.);
        // The pill cannot be dragged off screen.
        assert_eq!(layout(5000., None, SCREEN).pill_top, 900.);
        assert_eq!(layout(-50., None, SCREEN).pill_top, pill);
    }
}
