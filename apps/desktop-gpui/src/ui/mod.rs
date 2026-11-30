pub mod a11y;
pub mod assets;
pub mod caret;
pub mod input;
pub mod popover;
pub mod scroll;
pub mod selection;
pub mod text;
pub mod theme;

use gpui::{App, FocusHandle, Pixels, Window, px};

/// The note body's readable column (title, summary, memo, transcript, chat bar), centered
/// in wide windows like Granola/Notion; narrower windows keep their own padding.
/// Space kept between note text and the window edge on narrow windows.
pub const NOTE_SIDE_PADDING: gpui::Pixels = gpui::px(24.);
pub const NOTE_MAX_WIDTH: Pixels = px(720.);

/// Unlocked fork: room below a note's last line so it scrolls clear of the floating chat bar
/// and the Record button beside it (50px tall, 12px off the bottom, plus breathing room).
pub const NOTE_BOTTOM_CLEARANCE: Pixels = px(104.);

#[derive(Clone)]
pub struct FocusReturn(pub FocusHandle);

impl FocusReturn {
    pub fn restore(&self, window: &mut Window, cx: &mut App) {
        self.0.focus(window, cx);
    }
}
