//! What the application hosts for a meeting: the live state every surface reads, start/stop
//! requests, and shipping's floating bar window (`meeting-float/host.tsx`), shown while a
//! meeting is actively listening.

use std::{cell::RefCell, rc::Rc};

use desktop_runtime::{Result, ServiceError, SessionId};
use gpui::{
    App, AppContext, Bounds, DisplayId, Entity, Pixels, Point, Subscription,
    WindowBackgroundAppearance, WindowBounds, WindowHandle, WindowKind, WindowOptions,
};
use tokio::sync::oneshot;

use super::MeetingServices;
use super::companion::{
    CompanionDeps, CompanionEvent, MeetingCompanion, Panel, PillMetrics, PillPlacement,
};
use super::live::{LiveState, SessionMode};
use super::playback;
use crate::shipping_store::{MEETING_COMPANION_PLACEMENT, ShippingStore, UNLOCKED};

type Reply = oneshot::Receiver<Result<()>>;

struct SavedFloating {
    session: SessionId,
    display_id: Option<DisplayId>,
    /// The pill's top-left corner on screen.
    origin: Point<Pixels>,
    panel: Option<Panel>,
}

/// Starts capture for a session, pausing playback first like shipping's listener.
pub fn start(services: &MeetingServices, session: SessionId) -> Result<Reply> {
    services.playback.send(playback::Command::Pause)?;
    services.capture.start(session)
}

pub fn stop(services: &MeetingServices) -> Result<Reply> {
    services.capture.stop()
}

/// Awaits a capture request's acknowledgement.
pub async fn acknowledged(reply: Result<Reply>) -> Result<()> {
    reply?.await.unwrap_or(Err(ServiceError::Closed))
}

pub struct MeetingHost {
    live: Entity<LiveState>,
    recording: Option<SessionId>,
    floating: Option<(WindowHandle<MeetingCompanion>, Subscription)>,
    saved_floating: Option<SavedFloating>,
    /// Unlocked fork: where the companion's pill was last dragged to, kept in `store.json`
    /// (memory only in a sandbox profile, which has no shipping store).
    placement: Rc<RefCell<Option<PillPlacement>>>,
    /// The `floating_bar_size` setting's pill.
    metrics: PillMetrics,
}

impl MeetingHost {
    pub fn install(cx: &mut App) -> Self {
        Self {
            live: LiveState::install(cx),
            recording: None,
            floating: None,
            saved_floating: None,
            placement: Rc::new(RefCell::new(load_placement(cx))),
            metrics: PillMetrics::default(),
        }
    }

    pub fn live(&self) -> &Entity<LiveState> {
        &self.live
    }

    pub fn tick(&self, services: &MeetingServices, cx: &mut App) {
        self.live
            .update(cx, |live, cx| live.sync(&services.capture, cx));
    }

    /// Sessions whose live state flipped since the last call, for the workspace's markers.
    pub fn recording_changes(&mut self, cx: &App) -> Vec<(SessionId, bool)> {
        let current = self
            .live
            .read(cx)
            .current()
            .filter(|live| live.live())
            .map(|live| live.session.clone());
        if current == self.recording {
            return Vec::new();
        }
        let mut changes = Vec::new();
        if let Some(previous) = self.recording.take() {
            changes.push((previous, false));
        }
        if let Some(current) = &current {
            changes.push((current.clone(), true));
        }
        self.recording = current;
        changes
    }

    /// Shipping's "Open floating panel": brings the live meeting's floating bar forward.
    pub fn show_floating(&self, cx: &mut App) {
        if let Some((handle, _)) = &self.floating {
            let _ = handle.update(cx, |_, window, _| window.activate_window());
        }
    }

    /// True while the floating bar window is open.
    pub fn floating_open(&self) -> bool {
        self.floating.is_some()
    }

    #[cfg(test)]
    pub(crate) fn floating_expanded(&self, cx: &App) -> Option<bool> {
        self.floating
            .as_ref()
            .and_then(|(handle, _)| handle.read_with(cx, |bar, _| bar.expanded()).ok())
    }

    #[cfg(test)]
    pub(crate) fn floating_bounds(&self, cx: &mut App) -> Option<Bounds<Pixels>> {
        self.floating
            .as_ref()
            .and_then(|(handle, _)| handle.update(cx, |_, window, _| window.bounds()).ok())
    }

    #[cfg(test)]
    pub(crate) fn floating_display_id(&self, cx: &mut App) -> Option<DisplayId> {
        self.floating.as_ref().and_then(|(handle, _)| {
            handle
                .update(cx, |_, window, cx| window.display(cx).map(|d| d.id()))
                .ok()
                .flatten()
        })
    }

    #[cfg(test)]
    pub(crate) fn save_floating_for_test(
        &mut self,
        session: SessionId,
        display_id: Option<DisplayId>,
        origin: Point<Pixels>,
        expanded: bool,
    ) {
        self.saved_floating = Some(SavedFloating {
            session,
            display_id,
            origin,
            panel: expanded.then_some(Panel::Transcript),
        });
    }

    #[cfg(test)]
    pub(crate) fn set_floating_expanded(&self, expanded: bool, cx: &mut App) {
        if let Some((handle, _)) = &self.floating {
            let _ = handle.update(cx, |bar, _, cx| bar.set_expanded(expanded, cx));
        }
    }

    /// Unlocked fork: the `floating_bar_size` setting; an open companion resizes in place.
    pub fn set_pill_metrics(&mut self, metrics: PillMetrics, cx: &mut App) {
        if self.metrics == metrics {
            return;
        }
        self.metrics = metrics;
        self.update_companion(cx, |companion, cx| companion.set_metrics(metrics, cx));
    }

    /// Unlocked fork: updates the open meeting companion, if any.
    pub fn update_companion(
        &self,
        cx: &mut App,
        update: impl FnOnce(&mut MeetingCompanion, &mut gpui::Context<MeetingCompanion>),
    ) {
        if let Some((handle, _)) = &self.floating {
            let _ = handle.update(cx, |companion, _, cx| update(companion, cx));
        }
    }

    /// Shows the meeting companion (the floating bar) when enabled while a meeting is
    /// listening and closes it otherwise.
    pub fn sync_floating(
        &mut self,
        enabled: bool,
        services: Option<&MeetingServices>,
        deps: Option<CompanionDeps>,
        cx: &mut App,
    ) -> Result<()> {
        let live = self
            .live
            .read(cx)
            .current()
            .filter(|live| live.mode == SessionMode::Active)
            .cloned();
        if self.saved_floating.as_ref().is_some_and(|saved| {
            live.as_ref()
                .is_none_or(|live| live.session != saved.session)
        }) {
            self.saved_floating = None;
        }
        let target = if enabled && services.is_some() {
            live.as_ref()
        } else {
            None
        };
        match (&self.floating, target, services) {
            (None, Some(live), Some(services)) => {
                let saved = self
                    .saved_floating
                    .take()
                    .filter(|saved| saved.session == live.session);
                let panel = saved.as_ref().and_then(|saved| saved.panel);
                let metrics = self.metrics;
                let size = metrics.pill_slot();
                let saved_placement = saved.filter(|saved| {
                    saved
                        .display_id
                        .is_none_or(|id| cx.find_display(id).is_some())
                });
                let (bounds, display_id) = match saved_placement {
                    Some(saved) => (Bounds::new(saved.origin, size), saved.display_id),
                    None => {
                        // Where the pill was last dragged to, on that screen; docked at the
                        // primary screen's right edge, centered, when there is none or its
                        // screen is gone.
                        let remembered = self.placement.borrow().clone();
                        let placed = remembered.and_then(|placement| match &placement.display {
                            Some(uuid) => cx
                                .displays()
                                .into_iter()
                                .find(|display| {
                                    display.uuid().ok().map(|id| id.to_string()).as_ref()
                                        == Some(uuid)
                                })
                                .map(|display| (display, placement)),
                            None => cx.primary_display().map(|display| (display, placement)),
                        });
                        let placed = placed.or_else(|| {
                            cx.primary_display()
                                .map(|display| (display, PillPlacement::right_center()))
                        });
                        match placed {
                            Some((display, placement)) => (
                                Bounds::new(
                                    placement.origin_in(metrics, display.visible_bounds()),
                                    size,
                                ),
                                Some(display.id()),
                            ),
                            None => (Bounds::centered(None, size, cx), None),
                        }
                    }
                };
                let options = WindowOptions {
                    window_bounds: Some(WindowBounds::Windowed(bounds)),
                    display_id,
                    titlebar: None,
                    focus: false,
                    // On macOS, GPUI orders the window front during `open_window` before the root
                    // builder strips `Titled`; keep it hidden until `configure_floating_panel`
                    // applies the borderless panel configuration and orders it front.
                    show: !cfg!(target_os = "macos"),
                    kind: WindowKind::PopUp,
                    is_movable: true,
                    is_resizable: false,
                    is_minimizable: false,
                    window_background: WindowBackgroundAppearance::Transparent,
                    app_id: crate::platform::package::window_app_id(),
                    ..Default::default()
                };
                let state = self.live.clone();
                let services = services.clone();
                let placement = self.placement.clone();
                let mut subscription = None;
                let handle = cx
                    .open_window(options, |window, cx| {
                        crate::platform::windows::configure_floating_panel(window);
                        let native = crate::platform::windows::frame_window(window);
                        let on_event = deps.as_ref().map(|deps| deps.on_event.clone());
                        let bar =
                            cx.new(|cx| MeetingCompanion::new(state, deps, native, metrics, cx));
                        if panel.is_some() {
                            bar.update(cx, |bar, cx| bar.set_panel(panel, cx));
                        }
                        subscription = Some(cx.subscribe(&bar, move |_, event, cx| match event {
                            CompanionEvent::Stop => {
                                let reply = stop(&services);
                                cx.background_executor()
                                    .spawn(async move {
                                        if let Err(error) = acknowledged(reply).await {
                                            tracing::warn!(%error, "floating bar stop failed");
                                        }
                                    })
                                    .detach();
                            }
                            CompanionEvent::Moved(moved) => {
                                remember_placement(&placement, moved.clone(), cx);
                            }
                            event => {
                                if let Some(on_event) = &on_event {
                                    on_event(event, cx);
                                }
                            }
                        }));
                        bar
                    })
                    .map_err(|error| ServiceError::Failed(error.to_string().into()))?;
                if let Some(subscription) = subscription {
                    self.floating = Some((handle, subscription));
                }
            }
            (Some(_), None, _) => {
                if let Some((handle, _)) = self.floating.take() {
                    let saved = handle
                        .update(cx, |bar, window, cx| {
                            let display_id = window.display(cx).map(|display| display.id());
                            let pill = bar.pill_origin_in_window(window);
                            let origin = window.bounds().origin + pill;
                            let panel = bar.panel();
                            window.remove_window();
                            (display_id, origin, panel)
                        })
                        .ok();
                    if let (Some(live), Some((display_id, origin, panel))) = (live.as_ref(), saved)
                    {
                        self.saved_floating = Some(SavedFloating {
                            session: live.session.clone(),
                            display_id,
                            origin,
                            panel,
                        });
                    } else {
                        self.saved_floating = None;
                    }
                }
            }
            _ => {}
        }
        Ok(())
    }
}

/// Blocks on the file system: a small read of `store.json` while the app starts.
fn load_placement(cx: &App) -> Option<PillPlacement> {
    let store = ShippingStore::get(cx)?;
    match store.get(UNLOCKED, MEETING_COMPANION_PLACEMENT) {
        Ok(value) => value.as_ref().and_then(PillPlacement::from_json),
        Err(error) => {
            tracing::warn!(%error, "failed to load the meeting companion's position");
            None
        }
    }
}

fn remember_placement(
    cell: &Rc<RefCell<Option<PillPlacement>>>,
    placement: PillPlacement,
    cx: &mut App,
) {
    let value = placement.to_json();
    *cell.borrow_mut() = Some(placement);
    if let Some(store) = ShippingStore::get(cx) {
        cx.background_executor()
            .spawn(async move {
                if let Err(error) = store.set(UNLOCKED, MEETING_COMPANION_PLACEMENT, value) {
                    tracing::warn!(%error, "failed to save the meeting companion's position");
                }
            })
            .detach();
    }
}
