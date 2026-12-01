//! Unlocked fork: the meeting companion. While a meeting records, the floating bar becomes a
//! narrow pill (first shown at the screen's right edge) with three buttons (open the note, the
//! live transcript, the meeting's snapshots) and a stop control. The transcript and snapshots
//! open as a dark card beside the pill, to its left when there is room and otherwise to its
//! right; one card at a time.
//!
//! The pill and its card share one transparent window. On macOS the window is moved and
//! resized through its native frame so the pill keeps its place on screen while the card
//! opens and closes. The pill drags freely across every screen, stays inside the visible area
//! of the screen it is on, snaps to a side edge when released close to one, and the host
//! remembers where it was left.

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
use super::widgets::dancing_bars_scaled;
use crate::editor::AttachmentService;
use crate::platform::windows::{Frame, FrameWindow};
use crate::ui::{
    a11y::Accessible,
    scroll::BottomAnchor,
    theme::{RADIUS_LG, RADIUS_MD, RADIUS_XL},
};

/// Room around the pill and the card for their shadows. Unlocked fork: wide enough for the
/// soft ambient shadow's blur, which a 10px room clipped into a visible box.
pub const INSET: f32 = 24.;
const PANEL_GAP: f32 = 8.;
const DRAG_THRESHOLD: f32 = 3.;
/// A pill released this close to a screen's left or right edge snaps to it.
const SNAP_DISTANCE: f32 = 24.;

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

/// The pill's geometry: the `floating_bar_size` setting's "default" or "compact" pill. The
/// cards keep their size either way.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PillMetrics {
    pub width: f32,
    pub button: f32,
    pub button_radius: f32,
    pub padding: f32,
    pub button_gap: f32,
    pub stop_size: f32,
    /// The stop control's red square.
    pub stop_mark: f32,
    pub divider: f32,
    /// Icons (and the level bars) relative to the default pill's.
    pub icon_scale: f32,
}

impl Default for PillMetrics {
    fn default() -> Self {
        Self {
            width: 56.,
            button: 40.,
            button_radius: 12.,
            padding: 8.,
            button_gap: 6.,
            stop_size: 28.,
            stop_mark: 10.,
            divider: 24.,
            icon_scale: 1.,
        }
    }
}

impl PillMetrics {
    pub fn compact() -> Self {
        Self {
            width: 40.,
            button: 30.,
            button_radius: 9.,
            padding: 5.,
            button_gap: 4.,
            stop_size: 22.,
            stop_mark: 8.,
            divider: 18.,
            icon_scale: 0.7,
        }
    }

    /// The `floating_bar_size` setting's value; anything unknown is the default pill.
    pub fn for_setting(value: &str) -> Self {
        match value {
            "compact" => Self::compact(),
            _ => Self::default(),
        }
    }

    /// The pill's height: three buttons, a divider and the stop control.
    pub fn pill_height(&self) -> f32 {
        self.padding * 2.
            + self.button * 3.
            + self.button_gap * 2.
            + self.button_gap * 2.
            + 1.
            + self.stop_size
    }

    /// The pill's slot: the pill plus room for its shadow.
    fn slot(&self) -> (f32, f32) {
        (self.width + INSET * 2., self.pill_height() + INSET * 2.)
    }

    /// The pill's window when no card is open.
    pub fn pill_slot(&self) -> Size<Pixels> {
        let (width, height) = self.slot();
        size(px(width), px(height))
    }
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
    /// The pill was dragged somewhere new; the host remembers it across restarts.
    Moved(PillPlacement),
}

/// Where the pill sits on a screen, as fractions of the room its slot has inside that screen's
/// visible area (`x` 0 is the left edge, `y` 0 the top), so it lands in the same place after
/// a restart, on a resized screen, or on the primary screen when its own one is gone.
#[derive(Clone, Debug, PartialEq)]
pub struct PillPlacement {
    /// The screen's `uuid`, when the platform has one.
    pub display: Option<String>,
    pub x: f32,
    pub y: f32,
}

impl PillPlacement {
    /// Docked at the right edge, vertically centered: where the pill starts.
    pub fn right_center() -> Self {
        Self {
            display: None,
            x: 1.,
            y: 0.5,
        }
    }

    /// The placement of a pill slot at `left`/`top` (AppKit coordinates, y up) in `visible`.
    pub fn of(
        metrics: PillMetrics,
        left: f32,
        top: f32,
        visible: Frame,
        display: Option<String>,
    ) -> Self {
        let (width, height) = metrics.slot();
        let fraction = |offset: f32, room: f32| {
            if room > 0. {
                (offset / room).clamp(0., 1.)
            } else {
                0.
            }
        };
        Self {
            display,
            x: fraction(left - visible.x, visible.width - width),
            y: fraction(visible.y + visible.height - top, visible.height - height),
        }
    }

    /// The pill window's top-left corner in a display's visible bounds (GPUI coordinates, y
    /// down), always inside them.
    pub fn origin_in(
        &self,
        metrics: PillMetrics,
        visible: gpui::Bounds<Pixels>,
    ) -> gpui::Point<Pixels> {
        let slot = metrics.pill_slot();
        let room_x = f32::from(visible.size.width - slot.width).max(0.);
        let room_y = f32::from(visible.size.height - slot.height).max(0.);
        visible.origin
            + point(
                px(room_x * self.x.clamp(0., 1.)),
                px(room_y * self.y.clamp(0., 1.)),
            )
    }

    pub fn to_json(&self) -> Value {
        json!({ "display": self.display, "x": self.x, "y": self.y })
    }

    pub fn from_json(value: &Value) -> Option<Self> {
        let fraction = |key: &str| {
            value[key]
                .as_f64()
                .map(|v| v as f32)
                .filter(|v| v.is_finite())
                .map(|v| v.clamp(0., 1.))
        };
        Some(Self {
            display: value["display"].as_str().map(str::to_owned),
            x: fraction("x")?,
            y: fraction("y")?,
        })
    }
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

/// Which side of the pill its card opens on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CardSide {
    Left,
    Right,
}

/// The window frame (AppKit coordinates, y up) for a pill whose slot's top-left corner sits at
/// `pill_left`/`pill_top`, plus where the pill and the card sit inside it, measured from the
/// window's top-left corner.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Layout {
    pub frame: Frame,
    /// The pill slot's left edge and top on screen, kept inside the visible area.
    pub pill_left: f32,
    pub pill_top: f32,
    pub pill_offset: (f32, f32),
    pub panel_offset: (f32, f32),
    pub card_side: Option<CardSide>,
}

/// The visible area the pill belongs to: the screen holding its slot's center, else the
/// nearest one.
pub fn screen_for(
    metrics: PillMetrics,
    pill_left: f32,
    pill_top: f32,
    screens: &[Frame],
) -> Option<Frame> {
    let (width, height) = metrics.slot();
    let (cx, cy) = (pill_left + width / 2., pill_top - height / 2.);
    let distance = |screen: &Frame| {
        let dx = (screen.x - cx).max(cx - (screen.x + screen.width)).max(0.);
        let dy = (screen.y - cy).max(cy - (screen.y + screen.height)).max(0.);
        dx * dx + dy * dy
    };
    screens
        .iter()
        .copied()
        .min_by(|a, b| distance(a).total_cmp(&distance(b)))
}

/// Keeps the pill's slot inside `visible`.
pub fn clamp_pill(
    metrics: PillMetrics,
    pill_left: f32,
    pill_top: f32,
    visible: Frame,
) -> (f32, f32) {
    let (width, height) = metrics.slot();
    (
        pill_left
            .min(visible.x + visible.width - width)
            .max(visible.x),
        pill_top
            .min(visible.y + visible.height)
            .max(visible.y + height),
    )
}

/// The card opens to the pill's left when it fits there, otherwise to its right; when it fits
/// on neither side, on the roomier one.
pub fn card_side(
    metrics: PillMetrics,
    pill_left: f32,
    card_width: f32,
    visible: Frame,
) -> CardSide {
    let (width, _) = metrics.slot();
    let needed = card_width + PANEL_GAP;
    let left = pill_left - visible.x;
    let right = visible.x + visible.width - (pill_left + width);
    if left >= needed {
        CardSide::Left
    } else if right >= needed || right > left {
        CardSide::Right
    } else {
        CardSide::Left
    }
}

/// A pill released within `SNAP_DISTANCE` of the screen's left or right edge docks there.
pub fn snap(metrics: PillMetrics, pill_left: f32, visible: Frame) -> f32 {
    let (width, _) = metrics.slot();
    let right = visible.x + visible.width - width;
    if pill_left - visible.x <= SNAP_DISTANCE {
        visible.x
    } else if right - pill_left <= SNAP_DISTANCE {
        right
    } else {
        pill_left
    }
}

/// Where a pill slot at `left`/`top` sized for `from` goes when the pill becomes `to`: a pill
/// docked at a side edge stays docked there, otherwise its center stays put; inside `visible`.
pub fn resize_anchor(
    from: PillMetrics,
    to: PillMetrics,
    left: f32,
    top: f32,
    visible: Frame,
) -> (f32, f32) {
    let (old_width, old_height) = from.slot();
    let (new_width, new_height) = to.slot();
    let right_edge = visible.x + visible.width;
    let left = if left <= visible.x {
        visible.x
    } else if left + old_width >= right_edge {
        right_edge - new_width
    } else {
        left + (old_width - new_width) / 2.
    };
    let top = top - (old_height - new_height) / 2.;
    clamp_pill(to, left, top, visible)
}

pub fn layout(
    metrics: PillMetrics,
    pill_left: f32,
    pill_top: f32,
    panel: Option<(f32, f32)>,
    visible: Frame,
) -> Layout {
    let (slot_width, slot_height) = metrics.slot();
    let (left, top) = clamp_pill(metrics, pill_left, pill_top, visible);
    let Some((width, height)) = panel else {
        return Layout {
            frame: Frame {
                x: left,
                y: top - slot_height,
                width: slot_width,
                height: slot_height,
            },
            pill_left: left,
            pill_top: top,
            pill_offset: (0., 0.),
            panel_offset: (0., 0.),
            card_side: None,
        };
    };
    let side = card_side(metrics, left, width, visible);
    let card = height + INSET * 2.;
    let card_top = top.min(visible.y + visible.height).max(visible.y + card);
    let window_top = top.max(card_top);
    let window_bottom = (top - slot_height).min(card_top - card);
    // The card's slot (the card plus its outer shadow room) on screen.
    let (window_left, card_slot_left) = match side {
        CardSide::Left => (left - width - PANEL_GAP, left - width - PANEL_GAP),
        CardSide::Right => (left, left + metrics.width + PANEL_GAP),
    };
    Layout {
        frame: Frame {
            x: window_left,
            y: window_bottom,
            width: width + PANEL_GAP + slot_width,
            height: window_top - window_bottom,
        },
        pill_left: left,
        pill_top: top,
        pill_offset: (left - window_left, window_top - top),
        panel_offset: (card_slot_left - window_left, window_top - card_top),
        card_side: Some(side),
    }
}

struct Drag {
    /// The pointer at the press, in AppKit coordinates (y up).
    press: (f32, f32),
    start: (f32, f32),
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
    metrics: PillMetrics,
    /// The pill slot's top-left corner on screen (AppKit coordinates).
    pill: Option<(f32, f32)>,
    pill_offset: (f32, f32),
    panel_offset: (f32, f32),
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
        metrics: PillMetrics,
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
            metrics,
            pill: None,
            pill_offset: (0., 0.),
            panel_offset: (0., 0.),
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

    /// Resizes the pill to `metrics` while it is shown, keeping it where it is on screen.
    pub fn set_metrics(&mut self, metrics: PillMetrics, cx: &mut Context<Self>) {
        if self.metrics == metrics {
            return;
        }
        if let Some(native) = self.native.clone()
            && let Some(((left, top), visible)) = self.pill_on_screen(native.as_ref())
        {
            self.pill = Some(resize_anchor(self.metrics, metrics, left, top, visible));
        }
        self.metrics = metrics;
        self.relayout(cx);
    }

    /// The pill's top-left corner inside the window, for the host to remember.
    pub fn pill_origin_in_window(&self, window: &Window) -> gpui::Point<Pixels> {
        if self.native.is_none() {
            let width = window.viewport_size().width;
            return point(
                width - self.metrics.pill_slot().width,
                px(self.pill_offset.1),
            );
        }
        point(px(self.pill_offset.0), px(self.pill_offset.1))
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

    /// The pill slot's top-left corner on screen and the visible area it belongs to.
    fn pill_on_screen(&self, native: &dyn FrameWindow) -> Option<((f32, f32), Frame)> {
        let pill = match self.pill {
            Some(pill) => pill,
            None => {
                let frame = native.frame().ok()?;
                (
                    frame.x + self.pill_offset.0,
                    frame.y + frame.height - self.pill_offset.1,
                )
            }
        };
        let screens = native
            .screens()
            .ok()
            .filter(|screens| !screens.is_empty())
            .or_else(|| native.visible_frame().ok().map(|frame| vec![frame]))?;
        let visible = screen_for(self.metrics, pill.0, pill.1, &screens)?;
        Some((pill, visible))
    }

    /// Moves the native window to the current layout, outside this update: AppKit reports
    /// frame changes synchronously and GPUI drops them while the app is borrowed.
    fn relayout(&mut self, cx: &mut Context<Self>) {
        if let Some(native) = self.native.clone()
            && let Ok(frame) = native.frame()
            && let Some(((left, top), visible)) = self.pill_on_screen(native.as_ref())
        {
            let next = layout(
                self.metrics,
                left,
                top,
                self.panel.map(Panel::size),
                visible,
            );
            self.pill = Some((next.pill_left, next.pill_top));
            self.pill_offset = next.pill_offset;
            self.panel_offset = next.panel_offset;
            if next.frame != frame {
                cx.spawn(async move |_, _| native.set_frame(next.frame))
                    .detach();
            }
        }
        cx.notify();
    }

    /// The pointer in AppKit coordinates (y up): the platform's own reading, else derived
    /// from the window frame and the event's position in the window.
    fn pointer(native: &dyn FrameWindow, position: gpui::Point<Pixels>) -> Option<(f32, f32)> {
        native.mouse_location().or_else(|| {
            let frame = native.frame().ok()?;
            Some((
                frame.x + f32::from(position.x),
                frame.y + frame.height - f32::from(position.y),
            ))
        })
    }

    fn press(&mut self, event: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        self.just_dragged = false;
        let Some(native) = self.native.clone() else {
            // Without a native frame the pill moves like any window.
            window.start_window_move();
            return;
        };
        let Some((start, _)) = self.pill_on_screen(native.as_ref()) else {
            return;
        };
        let Some(press) = Self::pointer(native.as_ref(), event.position) else {
            return;
        };
        self.pill = Some(start);
        self.drag = Some(Drag {
            press,
            start,
            moved: false,
        });
        cx.notify();
    }

    fn drag_to(&mut self, event: &MouseMoveEvent, window: &mut Window, cx: &mut Context<Self>) {
        if event.pressed_button != Some(MouseButton::Left) {
            self.release(window, cx);
            return;
        }
        let Some(native) = self.native.clone() else {
            return;
        };
        let Some(pointer) = Self::pointer(native.as_ref(), event.position) else {
            return;
        };
        let Some(drag) = self.drag.as_mut() else {
            return;
        };
        let (dx, dy) = (pointer.0 - drag.press.0, pointer.1 - drag.press.1);
        if !drag.moved && dx.hypot(dy) < DRAG_THRESHOLD {
            return;
        }
        drag.moved = true;
        self.pill = Some((drag.start.0 + dx, drag.start.1 + dy));
        self.relayout(cx);
    }

    fn release(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(drag) = self.drag.take() else {
            return;
        };
        self.just_dragged = drag.moved;
        if drag.moved
            && let Some(native) = self.native.clone()
            && let Some(((left, top), visible)) = self.pill_on_screen(native.as_ref())
        {
            let (left, top) = clamp_pill(self.metrics, left, top, visible);
            let left = snap(self.metrics, left, visible);
            self.pill = Some((left, top));
            self.relayout(cx);
            let display = window
                .display(cx)
                .and_then(|display| display.uuid().ok())
                .map(|uuid| uuid.to_string());
            cx.emit(CompanionEvent::Moved(PillPlacement::of(
                self.metrics,
                left,
                top,
                visible,
                display,
            )));
        }
        cx.notify();
    }

    /// A press that ended a drag is not a click.
    fn clicked(&self) -> bool {
        !self.just_dragged && !self.drag.as_ref().is_some_and(|drag| drag.moved)
    }

    fn live(&self, cx: &App) -> Option<LiveMeeting> {
        self.live.read(cx).current().cloned()
    }

    fn pill(&self, live: &LiveMeeting, cx: &mut Context<Self>) -> impl IntoElement {
        let metrics = self.metrics;
        let green: Hsla = rgb(GREEN).into();
        let active = |panel: Panel| self.panel == Some(panel);
        let button = |id: &'static str, label: &'static str, on: bool| {
            div()
                .id(id)
                .a11y_button(label)
                .size(px(metrics.button))
                .flex_shrink_0()
                .flex()
                .items_center()
                .justify_center()
                .rounded(px(metrics.button_radius))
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
            .w(px(metrics.width))
            .h(px(metrics.pill_height()))
            .flex()
            .flex_col()
            .items_center()
            .py(px(metrics.padding))
            .gap(px(metrics.button_gap))
            .rounded(px(metrics.width / 2.))
            .bg(rgb(PILL_BG))
            .border_1()
            .border_color(gpui::white().opacity(0.12))
            .shadow(soft_shadow())
            .child(
                button("companion-open-note", "Open meeting note", false)
                    .child(icon(
                        "meeting/AnarlogMarkIcon.svg",
                        22. * metrics.icon_scale,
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
                .child(dancing_bars_scaled(
                    "companion-level",
                    level,
                    green,
                    metrics.icon_scale,
                ))
                .on_click(cx.listener(|this, _, _, cx| {
                    if this.clicked() {
                        this.toggle(Panel::Transcript, cx);
                    }
                })),
            )
            .child(
                button("companion-snapshots", "Snapshots", active(Panel::Snapshots))
                    .aria_expanded(active(Panel::Snapshots))
                    .child(icon(
                        "meeting/SnapshotFrameIcon.svg",
                        20. * metrics.icon_scale,
                        green,
                    ))
                    .on_click(cx.listener(|this, _, _, cx| {
                        if this.clicked() {
                            this.toggle(Panel::Snapshots, cx);
                        }
                    })),
            )
            .child(
                div()
                    .w(px(metrics.divider))
                    .h(px(1.))
                    .bg(gpui::white().opacity(0.12)),
            )
            .child(
                div()
                    .id("companion-stop")
                    .a11y_button("Stop recording")
                    .size(px(metrics.stop_size))
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded_full()
                    .cursor_pointer()
                    .when(active(Panel::ConfirmStop), |stop| {
                        stop.bg(stop_red.opacity(0.22))
                    })
                    .hover(|style| style.bg(stop_red.opacity(0.22)))
                    .child(
                        div()
                            .size(px(metrics.stop_mark))
                            .rounded(px(2.))
                            .bg(stop_red),
                    )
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
            .rounded(RADIUS_XL)
            .bg(rgb(CARD_BG))
            .border_1()
            .border_color(gpui::white().opacity(0.1))
            .text_color(gpui::white())
            .shadow(soft_shadow())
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
                            .rounded(RADIUS_MD)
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
            .rounded(RADIUS_MD)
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
            .rounded(RADIUS_LG)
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
                    .rounded(RADIUS_MD)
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
                            .rounded(RADIUS_MD)
                            .bg(gpui::white().opacity(0.08))
                            .children(source.map(|path| {
                                gpui::img(path.as_ref().clone())
                                    .size_full()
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
                .rounded(RADIUS_MD)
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
            let metrics = self.metrics;
            let wanted = match self.panel.map(Panel::size) {
                None => metrics.pill_slot(),
                Some((width, height)) => size(
                    px(width + PANEL_GAP + metrics.width + INSET * 2.),
                    px(height.max(metrics.pill_height()) + INSET * 2.),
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
        // Without a native frame the pill stays at the window's right and the card grows left.
        let (pill_x, panel_x) = if self.native.is_some() {
            (self.pill_offset.0, self.panel_offset.0)
        } else {
            (
                f32::from(window.viewport_size().width - self.metrics.pill_slot().width),
                0.,
            )
        };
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
                            window.on_mouse_event(move |_: &MouseUpEvent, phase, window, cx| {
                                if phase == DispatchPhase::Bubble {
                                    released.update(cx, |this, cx| this.release(window, cx));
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
                    .top(px(self.panel_offset.1 + INSET))
                    .left(px(panel_x + INSET))
                    .child(card)
            }))
            .child(
                div()
                    .absolute()
                    .top(px(self.pill_offset.1 + INSET))
                    .left(px(pill_x + INSET))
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

    fn both() -> [PillMetrics; 2] {
        [PillMetrics::default(), PillMetrics::compact()]
    }

    #[test]
    fn the_compact_pill_is_smaller_and_the_setting_picks_it() {
        let regular = PillMetrics::default();
        let compact = PillMetrics::compact();
        assert_eq!((regular.width, regular.pill_height()), (56., 189.));
        assert_eq!((compact.width, compact.pill_height()), (40., 139.));
        assert_eq!(compact.button, 30.);
        assert_eq!(
            regular.pill_slot(),
            size(px(56. + INSET * 2.), px(189. + INSET * 2.))
        );
        assert_eq!(PillMetrics::for_setting("compact"), compact);
        assert_eq!(PillMetrics::for_setting("default"), regular);
        assert_eq!(PillMetrics::for_setting(""), regular);
    }

    #[test]
    fn the_card_opens_beside_the_pill_inside_the_screen_while_the_pill_stays_put() {
        for metrics in both() {
            let (slot_width, pill) = metrics.slot();
            let right = SCREEN.width - slot_width;
            let docked = layout(metrics, right, 600., None, SCREEN);
            assert_eq!(docked.frame.x + docked.frame.width, 1440.);
            assert_eq!(docked.frame.height, pill);
            assert_eq!(docked.frame.width, slot_width);
            assert_eq!(docked.pill_offset, (0., 0.));
            // Near the bottom the card is pushed up while the pill stays put.
            let low = layout(metrics, right, pill + 20., Some((360., 420.)), SCREEN);
            assert_eq!((low.pill_left, low.pill_top), (right, pill + 20.));
            assert_eq!(low.card_side, Some(CardSide::Left));
            assert_eq!(low.frame.y, 0.);
            assert!(low.panel_offset.1 == 0. && low.pill_offset.1 > 0.);
            assert_eq!(low.frame.width, 360. + PANEL_GAP + slot_width);
            assert_eq!(low.frame.x + low.pill_offset.0, right);
            assert_eq!(low.panel_offset.0, 0.);
            // The pill's slot is at the same place on screen with and without the card.
            for panel in [None, Some((360., 420.)), Some((264., 150.))] {
                for (left, top) in [(right, 600.), (0., 700.), (500., 300.)] {
                    let at = layout(metrics, left, top, panel, SCREEN);
                    assert_eq!(at.frame.x + at.pill_offset.0, left);
                    assert_eq!(at.frame.y + at.frame.height - at.pill_offset.1, top);
                }
            }
        }
    }

    #[test]
    fn the_card_opens_left_when_it_fits_and_right_otherwise() {
        let card = 360.;
        for metrics in both() {
            assert_eq!(card_side(metrics, 1000., card, SCREEN), CardSide::Left);
            assert_eq!(
                card_side(metrics, card + PANEL_GAP, card, SCREEN),
                CardSide::Left
            );
            assert_eq!(
                card_side(metrics, card + PANEL_GAP - 1., card, SCREEN),
                CardSide::Right
            );
            assert_eq!(card_side(metrics, 0., card, SCREEN), CardSide::Right);
            // On a screen too narrow for either side, the roomier side wins.
            let narrow = Frame {
                width: 500.,
                ..SCREEN
            };
            assert_eq!(card_side(metrics, 300., card, narrow), CardSide::Left);
            assert_eq!(card_side(metrics, 50., card, narrow), CardSide::Right);
            // On the right the card starts past the pill; the window starts at the pill.
            let at = layout(metrics, 0., 600., Some((card, 420.)), SCREEN);
            assert_eq!(at.card_side, Some(CardSide::Right));
            assert_eq!(at.frame.x, 0.);
            assert_eq!(at.pill_offset.0, 0.);
            assert_eq!(at.panel_offset.0, metrics.width + PANEL_GAP);
            assert_eq!(
                at.panel_offset.0 + INSET + card + INSET,
                at.frame.width,
                "the card's shadow room ends at the window's right edge"
            );
        }
    }

    #[test]
    fn the_pill_is_clamped_to_its_screen() {
        for metrics in both() {
            let (slot_width, pill) = metrics.slot();
            assert_eq!(
                clamp_pill(metrics, 5000., 5000., SCREEN),
                (1440. - slot_width, 900.)
            );
            assert_eq!(clamp_pill(metrics, -50., -50., SCREEN), (0., pill));
            assert_eq!(clamp_pill(metrics, 300., 400., SCREEN), (300., 400.));
            assert_eq!(layout(metrics, 5000., 5000., None, SCREEN).pill_top, 900.);
            assert_eq!(layout(metrics, -50., -50., None, SCREEN).pill_top, pill);
            // A second screen to the right with a different height and a menu-bar-free top.
            let second = Frame {
                x: 1440.,
                y: -200.,
                width: 1920.,
                height: 1080.,
            };
            let screens = [SCREEN, second];
            assert_eq!(screen_for(metrics, 100., 500., &screens), Some(SCREEN));
            assert_eq!(screen_for(metrics, 2000., 500., &screens), Some(second));
            // Off every screen, the nearest one holds it.
            assert_eq!(screen_for(metrics, 9000., 500., &screens), Some(second));
            assert_eq!(screen_for(metrics, -900., 500., &screens), Some(SCREEN));
            let on_second = layout(metrics, 2000., -500., None, second);
            assert_eq!(on_second.pill_top, -200. + pill);
            assert_eq!(on_second.pill_left, 2000.);
        }
    }

    #[test]
    fn a_pill_released_near_a_side_edge_snaps_to_it() {
        for metrics in both() {
            let (slot_width, _) = metrics.slot();
            let right = SCREEN.width - slot_width;
            assert_eq!(snap(metrics, SNAP_DISTANCE, SCREEN), 0.);
            assert_eq!(
                snap(metrics, SNAP_DISTANCE + 1., SCREEN),
                SNAP_DISTANCE + 1.
            );
            assert_eq!(snap(metrics, right - SNAP_DISTANCE, SCREEN), right);
            assert_eq!(
                snap(metrics, right - SNAP_DISTANCE - 1., SCREEN),
                right - SNAP_DISTANCE - 1.
            );
        }
    }

    #[test]
    fn resizing_keeps_the_pill_docked_or_centered_where_it_was() {
        let regular = PillMetrics::default();
        let compact = PillMetrics::compact();
        let (regular_width, regular_height) = regular.slot();
        let (compact_width, compact_height) = compact.slot();
        // Docked right stays docked right; docked left stays docked left.
        let right = SCREEN.width - regular_width;
        let (left, top) = resize_anchor(regular, compact, right, 600., SCREEN);
        assert_eq!(left, SCREEN.width - compact_width);
        assert_eq!(top - compact_height / 2., 600. - regular_height / 2.);
        assert_eq!(resize_anchor(regular, compact, 0., 600., SCREEN).0, 0.);
        // Away from the edges the center stays put, both ways.
        let (left, top) = resize_anchor(regular, compact, 500., 600., SCREEN);
        assert_eq!(left + compact_width / 2., 500. + regular_width / 2.);
        assert_eq!(top - compact_height / 2., 600. - regular_height / 2.);
        assert_eq!(
            resize_anchor(compact, regular, left, top, SCREEN),
            (500., 600.)
        );
        // Growing at the top of the screen stays inside it.
        let (_, top) = resize_anchor(compact, regular, 500., 900., SCREEN);
        assert_eq!(top, 900.);
    }

    #[test]
    fn placements_round_trip_and_stay_on_screen() {
        for metrics in both() {
            let (slot_width, pill) = metrics.slot();
            let right = SCREEN.width - slot_width;
            let docked = PillPlacement::of(metrics, right, (900. + pill) / 2., SCREEN, None);
            assert_eq!(docked, PillPlacement::right_center());
            let placed = PillPlacement::of(metrics, 400., 700., SCREEN, Some("screen".into()));
            assert_eq!(PillPlacement::from_json(&placed.to_json()), Some(placed));
            let visible = gpui::Bounds::new(point(px(0.), px(25.)), size(px(1440.), px(875.)));
            let origin = PillPlacement::right_center().origin_in(metrics, visible);
            assert_eq!(origin.x, px(1440. - slot_width));
            assert_eq!(origin.y, px(25. + (875. - pill) / 2.));
        }
        let wild = json!({ "display": null, "x": 7.0, "y": -3.0 });
        let clamped = PillPlacement::from_json(&wild).expect("fractions");
        assert_eq!((clamped.x, clamped.y), (1., 0.));
        assert_eq!(PillPlacement::from_json(&json!({ "x": 0.5 })), None);
    }
}

/// Unlocked fork: a soft two-layer shadow for the pill and its card, a wide faint ambient
/// shadow plus a tight contact shadow, that fits in the `INSET` room around them. Shaped like
/// `crate::ui::theme::shadow_card`, a little darker because it floats over any desktop.
fn soft_shadow() -> Vec<BoxShadow> {
    vec![
        BoxShadow {
            color: gpui::black().opacity(0.16),
            offset: point(px(0.), px(8.)),
            blur_radius: px(14.),
            spread_radius: px(-2.),
            inset: false,
        },
        BoxShadow {
            color: gpui::black().opacity(0.22),
            offset: point(px(0.), px(1.)),
            blur_radius: px(3.),
            spread_radius: px(0.),
            inset: false,
        },
    ]
}
