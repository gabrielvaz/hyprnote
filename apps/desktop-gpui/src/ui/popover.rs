//! Unlocked fork: the shared look of floating menus and popovers (recent chats, the note's
//! "⋯" menu, Meeting info, the summary template picker): 12px corners that clip their
//! contents, one subtle 1px border and one soft shadow, in light and dark.

use gpui::{BoxShadow, Styled, point, px};

use super::theme::Theme;

/// The corner radius of a menu row's hover and highlight background.
pub const ROW_RADIUS: f32 = 8.;

/// The popover's single soft shadow, stronger in dark mode (`crate::ui::theme::is_dark`) so
/// it still reads.
pub fn shadow(dark: bool) -> BoxShadow {
    BoxShadow {
        color: gpui::black().opacity(if dark { 0.32 } else { 0.08 }),
        offset: point(px(0.), px(4.)),
        blur_radius: px(16.),
        spread_radius: px(0.),
        inset: false,
    }
}

/// Styles `element` as a popover surface. Callers add their own padding and size.
pub fn surface<E: Styled>(element: E, colors: &Theme, dark: bool) -> E {
    element
        .rounded(px(12.))
        .overflow_hidden()
        .border_1()
        .border_color(colors.border.opacity(0.7))
        .bg(colors.app_floating_panel)
        .shadow(vec![shadow(dark)])
}
