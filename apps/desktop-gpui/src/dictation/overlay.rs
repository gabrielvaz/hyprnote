//! The dictation panel: shipping's floating bar in dictation mode (`FloatingBarView.swift` with
//! `DictationTranscript.swift`). It is always dark, its stop control finishes the dictation
//! ("Done"), and the expand control toggles the live transcript preview.
//!
//! Styled as a fixed near-black capsule (it floats over any app, light or dark): round cancel
//! and confirm buttons around accent waveform bars, and the same dark rounded card when the
//! live preview is expanded.

use gpui::{
    Context, EventEmitter, HighlightStyle, Hsla, MouseButton, Render, ScrollHandle, SharedString,
    Size, StyledText, Window, div, prelude::*, px, rgb,
};

use super::controller::Phase;
use crate::meeting::{
    floating::{COMPACT_HEIGHT, EXPANDED_PADDING, HANDLE_RESERVED, INSET, container_size, icon},
    widgets::{dancing_bars, spinner},
};
use crate::platform::windows::{Frame, FrameWindow};
use crate::ui::a11y::Accessible;

/// Round buttons in the capsule.
const BUTTON: f32 = 26.;
/// The waveform's slot between cancel and confirm.
const BARS_WIDTH: f32 = 40.;
const GAP: f32 = 8.;
/// Space between the capsule's edge and its first and last button.
const SIDE_PADDING: f32 = (COMPACT_HEIGHT - BUTTON) / 2.;
/// cancel, bars, confirm, then the expand toggle.
const CONTROLS_WIDTH: f32 = BUTTON + GAP + BARS_WIDTH + GAP + BUTTON + GAP / 2. + BUTTON;
const COMPACT_WIDTH: f32 = CONTROLS_WIDTH + SIDE_PADDING * 2.;
const EXPANDED_RADIUS: f32 = 18.;

/// The fixed dark style, independent of the system appearance.
struct Style {
    surface: Hsla,
    border: Hsla,
    highlight: Hsla,
    content: Hsla,
    muted: Hsla,
    button: Hsla,
    button_hover: Hsla,
    confirm: Hsla,
    confirm_content: Hsla,
    chip: Hsla,
}

fn style() -> Style {
    let white = gpui::white();
    Style {
        surface: Hsla::from(rgb(0x141414)).opacity(0.97),
        border: white.opacity(0.12),
        highlight: white.opacity(0.05),
        content: white.opacity(0.94),
        muted: white.opacity(0.72),
        button: white.opacity(0.10),
        button_hover: white.opacity(0.20),
        confirm: white.opacity(0.94),
        confirm_content: rgb(0x141414).into(),
        chip: rgb(0x262626).into(),
    }
}

/// What shipping's `getDictationPanelState` hands the panel.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Panel {
    pub owner: String,
    pub phase: Phase,
    pub amplitude: f32,
    pub microphone: String,
    pub text: String,
    pub partial: String,
    pub preview_enabled: bool,
    pub preview_unavailable: bool,
    pub expanded: bool,
}

impl Panel {
    /// The transcript line's placeholder while no words have arrived.
    pub fn placeholder(&self) -> &'static str {
        if self.preview_unavailable {
            // Not an error: the selected model only transcribes when the dictation ends.
            "Your text will appear when you finish."
        } else if !self.preview_enabled {
            "Enable Live transcript preview in Settings → Dictation to see words as you speak."
        } else {
            match self.phase {
                Phase::Transcribing => "Finishing…",
                Phase::Starting => "Starting…",
                _ => "Listening…",
            }
        }
    }
}

/// The panel window's size: the capsule (or the expanded card) plus the inset and the
/// handle reserve the floating bar keeps, so the window sits where it always did.
pub fn size(expanded: bool) -> Size<gpui::Pixels> {
    if expanded {
        container_size(true, true)
    } else {
        gpui::size(
            px(COMPACT_WIDTH + INSET * 2.),
            px(COMPACT_HEIGHT + HANDLE_RESERVED + INSET * 2.),
        )
    }
}

/// The panel's next native frame (bottom-left origin, y up): same bottom edge and horizontal
/// center, scaled from the viewport to the wanted size, kept below the screen's top.
pub fn grow_from_bottom(
    frame: Frame,
    viewport: Size<gpui::Pixels>,
    wanted: Size<gpui::Pixels>,
    visible: Frame,
) -> Frame {
    let scale = |native: f32, from: gpui::Pixels, to: gpui::Pixels| {
        let from = from.as_f32();
        if from > 0. {
            native * to.as_f32() / from
        } else {
            to.as_f32()
        }
    };
    let width = scale(frame.width, viewport.width, wanted.width);
    let height = scale(frame.height, viewport.height, wanted.height);
    let top = visible.y + visible.height;
    Frame {
        x: frame.x + (frame.width - width) / 2.,
        y: frame.y.min(top - height),
        width,
        height,
    }
}

pub enum BarEvent {
    Cancel,
    Finish,
    ToggleExpanded,
}

pub struct DictationBar {
    panel: Panel,
    /// The native frame on macOS, resized with the pill's bottom edge fixed so it stays put.
    native: Option<std::rc::Rc<dyn FrameWindow>>,
    hovered: Option<&'static str>,
    pinned: bool,
    scroll: ScrollHandle,
}

impl EventEmitter<BarEvent> for DictationBar {}

impl DictationBar {
    pub fn new(panel: Panel) -> Self {
        Self {
            panel,
            native: None,
            hovered: None,
            pinned: true,
            scroll: ScrollHandle::new(),
        }
    }

    /// Resizes through the native frame so the pill keeps its place on screen.
    pub fn with_native(mut self, native: Option<Box<dyn FrameWindow>>) -> Self {
        self.native = native.map(std::rc::Rc::from);
        self
    }

    pub fn set(&mut self, panel: Panel, cx: &mut Context<Self>) {
        if panel == self.panel {
            return;
        }
        let words_changed = panel.text != self.panel.text || panel.partial != self.panel.partial;
        if panel.expanded && !self.panel.expanded {
            self.pinned = true;
        }
        self.panel = panel;
        if self.pinned && words_changed {
            self.scroll.scroll_to_bottom();
        }
        cx.notify();
    }

    fn transcript(&self, color: Hsla) -> impl IntoElement {
        let panel = &self.panel;
        let (text, highlight): (SharedString, _) =
            if panel.text.is_empty() && panel.partial.is_empty() {
                let placeholder = panel.placeholder();
                (placeholder.into(), 0..placeholder.len())
            } else {
                let separator = if panel.text.is_empty() || panel.partial.is_empty() {
                    ""
                } else {
                    " "
                };
                let line = format!("{}{separator}{}", panel.text, panel.partial);
                let partial = line.len() - panel.partial.len()..line.len();
                (line.into(), partial)
            };
        div()
            .w_full()
            .px(px(4.))
            .text_size(px(15.))
            // SwiftUI's 15pt system line plus its 5pt `lineSpacing`.
            .line_height(px(23.))
            .text_color(color)
            .child(StyledText::new(text).with_highlights([(
                highlight,
                // Highlight colors blend over the line's color, so dim with alpha instead.
                HighlightStyle {
                    fade_out: Some(0.4),
                    ..HighlightStyle::default()
                },
            )]))
    }

    fn expanded_panel(
        &self,
        content: Hsla,
        chip: (Hsla, Hsla),
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let has_words = !self.panel.text.is_empty() || !self.panel.partial.is_empty();
        div()
            .size_full()
            .relative()
            .p(px(EXPANDED_PADDING))
            .child(
                div()
                    .id("dictation-transcript")
                    .size_full()
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .overflow_y_scroll()
                    .track_scroll(&self.scroll)
                    .on_scroll(cx.listener(|this, _, _, cx| {
                        let pinned = this.scroll.max_offset().y + this.scroll.offset().y < px(20.);
                        if this.pinned != pinned {
                            this.pinned = pinned;
                            cx.notify();
                        }
                    }))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .child(self.transcript(content))
                            .child(div().h(px(EXPANDED_PADDING))),
                    ),
            )
            .when(!self.pinned && has_words, |view| {
                view.child(
                    div()
                        .absolute()
                        .bottom(px(EXPANDED_PADDING))
                        .left_0()
                        .right_0()
                        .flex()
                        .justify_center()
                        .child(
                            div()
                                .id("dictation-bottom")
                                .a11y_button("Go to bottom")
                                .flex()
                                .items_center()
                                .gap(px(6.))
                                .px(px(12.))
                                .py(px(7.))
                                .rounded_full()
                                .bg(chip.0)
                                .border(px(0.5))
                                .border_color(chip.1)
                                .text_color(content)
                                .text_size(px(11.))
                                .font_weight(crate::ui::theme::MEDIUM)
                                .cursor_pointer()
                                .child(icon("meeting/ArrowDown02Icon.svg", 10., content))
                                .child("Go to bottom")
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.pinned = true;
                                    this.scroll.scroll_to_bottom();
                                    cx.notify();
                                })),
                        ),
                )
            })
    }
}

impl DictationBar {
    fn hover(&self, id: &'static str) -> bool {
        self.hovered == Some(id)
    }

    /// A round icon button; `fill` and `hover` are its background at rest and under the pointer.
    fn round_button(
        &self,
        id: &'static str,
        label: &'static str,
        fill: (Hsla, Hsla),
        cx: &mut Context<Self>,
    ) -> gpui::Stateful<gpui::Div> {
        div()
            .id(id)
            .a11y_button(label)
            .flex_shrink_0()
            .size(px(BUTTON))
            .rounded_full()
            .flex()
            .items_center()
            .justify_center()
            .bg(if self.hover(id) { fill.1 } else { fill.0 })
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_hover(cx.listener(move |this, hovered: &bool, _, cx| {
                let next = if *hovered {
                    Some(id)
                } else if this.hovered == Some(id) {
                    None
                } else {
                    this.hovered
                };
                if next != this.hovered {
                    this.hovered = next;
                    cx.notify();
                }
            }))
    }

    fn controls(&self, style: &Style, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let expanded = self.panel.expanded;
        let transcribing = self.panel.phase == Phase::Transcribing;
        let amplitude = if self.panel.phase == Phase::Recording {
            self.panel.amplitude
        } else {
            0.
        };
        let accent: Hsla = rgb(crate::ui::theme::ACCENT_ON_DARK).into();
        let cancel = self
            .round_button(
                "dictation-cancel",
                "Cancel dictation",
                (style.button, style.button_hover),
                cx,
            )
            .cursor_pointer()
            .child(icon("meeting/Cancel01Icon.svg", 13., style.content))
            .on_click(cx.listener(|_, _, _, cx| cx.emit(BarEvent::Cancel)));
        let confirm = self
            .round_button(
                "dictation-done",
                if transcribing {
                    "Finishing dictation"
                } else {
                    "Finish dictation"
                },
                (style.confirm, gpui::white()),
                cx,
            )
            .a11y_disabled(transcribing)
            .map(|button| {
                if transcribing {
                    button.child(spinner("dictation-finishing", 14., style.confirm_content))
                } else {
                    button
                        .cursor_pointer()
                        .child(icon("meeting/Tick02Icon.svg", 15., style.confirm_content))
                        .on_click(cx.listener(|_, _, _, cx| cx.emit(BarEvent::Finish)))
                }
            });
        let toggle = self
            .round_button(
                "dictation-expand",
                if expanded { "Collapse" } else { "Expand" },
                (gpui::transparent_black(), style.button),
                cx,
            )
            .aria_expanded(expanded)
            .cursor_pointer()
            .child(icon(
                if expanded {
                    "meeting/ArrowShrinkIcon.svg"
                } else {
                    "meeting/ArrowExpandIcon.svg"
                },
                13.,
                style.muted,
            ))
            .on_click(cx.listener(|_, _, _, cx| cx.emit(BarEvent::ToggleExpanded)));
        div()
            .w(px(CONTROLS_WIDTH))
            .h(px(COMPACT_HEIGHT))
            .flex()
            .items_center()
            .child(cancel)
            .child(
                div()
                    .w(px(BARS_WIDTH))
                    .mx(px(GAP))
                    .flex()
                    .justify_center()
                    .child(dancing_bars("dictation-bars", amplitude, accent)),
            )
            .child(confirm)
            .child(div().w(px(GAP / 2.)))
            .child(toggle)
    }
}

impl Render for DictationBar {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let style = style();
        let expanded = self.panel.expanded;
        let container = size(expanded);
        let viewport = window.viewport_size();
        if viewport != container {
            match self.native.clone() {
                // AppKit's content resize keeps the top edge, which would drop the pill when
                // the preview collapses and push it off screen when it expands. Grow upward
                // from the pill instead, outside this update (AppKit reports it synchronously).
                Some(native) => {
                    if let (Ok(frame), Ok(visible)) = (native.frame(), native.visible_frame()) {
                        let next = grow_from_bottom(frame, viewport, container, visible);
                        if next != frame {
                            cx.spawn(async move |_, _| native.set_frame(next)).detach();
                        }
                    }
                }
                None => window.defer(cx, move |window, _| window.resize(container)),
            }
        }
        let width = container.width - px(INSET * 2.);
        let body = container.height - px(INSET * 2. + HANDLE_RESERVED);
        let radius = if expanded {
            px(EXPANDED_RADIUS)
        } else {
            px(COMPACT_HEIGHT / 2.)
        };
        let controls = self.controls(&style, cx);
        div()
            .id("dictation-bar")
            .a11y_group(gpui::Role::Toolbar, "Dictation")
            .size_full()
            .relative()
            .on_mouse_down(MouseButton::Left, |_, window, _| window.start_window_move())
            .child(
                div()
                    .absolute()
                    .left(px(INSET))
                    .bottom(px(INSET))
                    .w(width)
                    .h(body)
                    .overflow_hidden()
                    .rounded(radius)
                    .bg(style.surface)
                    .border(px(1.))
                    .border_color(style.border)
                    .shadow_lg()
                    .child(
                        // A faint top highlight, so the dark capsule reads on dark wallpapers.
                        div()
                            .absolute()
                            .top(px(1.))
                            .left(px(1.))
                            .right(px(1.))
                            .bottom(px(1.))
                            .rounded(radius - px(1.))
                            .border_t(px(1.))
                            .border_color(style.highlight),
                    )
                    .when(expanded, |view| {
                        view.child(
                            div()
                                .absolute()
                                .top_0()
                                .left_0()
                                .w(width)
                                .h(body - px(COMPACT_HEIGHT))
                                .child(self.expanded_panel(
                                    style.content,
                                    (style.chip, style.border),
                                    cx,
                                )),
                        )
                    })
                    .child(
                        div()
                            .absolute()
                            .left_0()
                            .right_0()
                            .bottom_0()
                            .h(px(COMPACT_HEIGHT))
                            .flex()
                            .justify_center()
                            .when(expanded, |row| {
                                row.border_t(px(1.)).border_color(style.highlight)
                            })
                            .child(controls),
                    ),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_panel_grows_upward_from_the_pill_and_collapses_back_to_it() {
        let visible = Frame {
            x: 0.,
            y: 0.,
            width: 1440.,
            height: 900.,
        };
        let pill = Frame {
            x: 600.,
            y: 8.,
            width: 200.,
            height: 50.,
        };
        let (compact, expanded) = (size(false), size(true));
        let open = grow_from_bottom(pill, compact, expanded, visible);
        assert_eq!(open.y, pill.y);
        assert_eq!(open.x + open.width / 2., pill.x + pill.width / 2.);
        assert!(open.height > pill.height);
        assert_eq!(grow_from_bottom(open, expanded, compact, visible), pill);
        // Near the top of the screen it moves down only as far as it must.
        let high = Frame { y: 880., ..pill };
        let open = grow_from_bottom(high, compact, expanded, visible);
        assert_eq!(open.y + open.height, 900.);
    }
}
