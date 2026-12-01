//! Unlocked fork: the shared look of floating menus and popovers (recent chats, the note's
//! "⋯" menu, Meeting info, the summary template picker, the folder picker): `RADIUS_LG`
//! corners that clip their contents, one subtle 1px border and the soft popover shadow, in
//! light and dark. See the shape tokens in `crate::ui::theme`.

use gpui::{BoxShadow, Pixels, Styled, px};

use super::theme::{RADIUS_LG, RADIUS_MD, Theme, shadow_popover};

/// The corner radius of a menu row's hover and highlight background.
pub const ROW_RADIUS: f32 = 8.;
/// `ROW_RADIUS` as pixels (`RADIUS_MD`).
pub const ROW: Pixels = RADIUS_MD;
/// The horizontal inset between a popover's edge and its rows' highlight.
pub const ROW_INSET: Pixels = px(4.);

/// The popover's soft layered shadow, stronger in dark mode (`crate::ui::theme::is_dark`).
pub fn shadow(dark: bool) -> Vec<BoxShadow> {
    shadow_popover(dark)
}

/// Styles `element` as a popover surface. Callers add their own padding and size.
pub fn surface<E: Styled>(element: E, colors: &Theme, dark: bool) -> E {
    element
        .rounded(RADIUS_LG)
        .overflow_hidden()
        .border_1()
        .border_color(colors.border.opacity(0.7))
        .bg(colors.app_floating_panel)
        .shadow(shadow(dark))
}
