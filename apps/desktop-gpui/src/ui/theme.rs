use gpui::{
    App, BoxShadow, FontStyle, FontWeight, Global, Pixels, SharedString, TextSystem, Window,
    WindowAppearance, font, point, px,
};

include!(concat!(env!("OUT_DIR"), "/tokens.rs"));

/// The primary accent for non-recording highlights such as the summary loader. Recording
/// indicators keep their own red. Unlocked fork: the Anarlog logo's colors instead of
/// Tailwind blue, its dark brown glyph on light surfaces and its yellow on dark ones.
pub const ACCENT_PRIMARY: u32 = 0x4f3d1e;
/// The logo's yellow, for the accent on dark surfaces (the dictation pill, dark mode).
pub const ACCENT_ON_DARK: u32 = 0xffe08b;

/// The logo accent that reads on `background`.
pub fn accent_on(background: gpui::Hsla) -> gpui::Hsla {
    if background.l < 0.5 {
        gpui::rgb(ACCENT_ON_DARK).into()
    } else {
        gpui::rgb(ACCENT_PRIMARY).into()
    }
}

// Unlocked fork: shape and elevation tokens. Upstream draws every corner square; the fork
// rounds corners and lifts floating surfaces with soft shadows (Granola/Notion-like).
//
// Radii, by role:
// - `RADIUS_SM` (6px): small controls such as checkboxes, tags, kbd keys, small icon buttons.
// - `RADIUS_MD` (8px): buttons, inputs, search fields, non-pill chips, row hover highlights.
// - `RADIUS_LG` (12px): cards, popovers, menus, panels, toasts, boxes.
// - `RADIUS_XL` (16px): dialogs, modals and large floating panels.
// Things that already are pills stay `rounded_full`. A nested element uses its container's
// radius minus the padding between them (`inner_radius`), so no square field sits in a
// rounded box. GPUI's `overflow_hidden` clips to a rectangle, not to the rounded corners, so
// a child whose fill touches the container's edge rounds its own matching corners.
//
// Shadows, by role, each a wide faint ambient layer plus a tight contact layer, stronger in
// dark mode so they still read, never a hard dark edge:
// - `shadow_popover`: popovers, menus, dropdowns, pickers, tooltips.
// - `shadow_dialog`: modals and dialogs.
// - `shadow_card`: raised cards, toasts and floating widgets.

/// Small controls: checkboxes, tags, kbd keys, small icon buttons.
pub const RADIUS_SM: Pixels = px(6.);
/// Buttons, inputs, search fields, non-pill chips, list and menu row highlights.
pub const RADIUS_MD: Pixels = px(8.);
/// Cards, popovers, menus, panels, toasts, boxes.
pub const RADIUS_LG: Pixels = px(12.);
/// Dialogs, modals and large floating panels.
pub const RADIUS_XL: Pixels = px(16.);

/// The radius of an element inset by `padding` inside a container rounded by `outer`, so
/// both curves stay concentric. Never below `RADIUS_SM / 2`.
pub fn inner_radius(outer: Pixels, padding: Pixels) -> Pixels {
    (outer - padding).max(px(3.))
}

fn layer(alpha: f32, y: f32, blur: f32, spread: f32) -> BoxShadow {
    BoxShadow {
        color: gpui::black().opacity(alpha),
        offset: point(px(0.), px(y)),
        blur_radius: px(blur),
        spread_radius: px(spread),
        inset: false,
    }
}

/// Popovers, menus, dropdowns, pickers and tooltips (`is_dark` for `dark`).
pub fn shadow_popover(dark: bool) -> Vec<BoxShadow> {
    if dark {
        vec![layer(0.36, 8., 24., -4.), layer(0.32, 1., 3., 0.)]
    } else {
        vec![layer(0.1, 8., 24., -4.), layer(0.06, 1., 3., 0.)]
    }
}

/// Modals and dialogs (`is_dark` for `dark`).
pub fn shadow_dialog(dark: bool) -> Vec<BoxShadow> {
    if dark {
        vec![layer(0.48, 24., 64., -8.), layer(0.36, 2., 6., 0.)]
    } else {
        vec![layer(0.16, 24., 64., -8.), layer(0.08, 2., 6., 0.)]
    }
}

/// Raised cards, toasts and floating widgets (`is_dark` for `dark`).
pub fn shadow_card(dark: bool) -> Vec<BoxShadow> {
    if dark {
        vec![layer(0.32, 8., 16., -4.), layer(0.3, 1., 3., 0.)]
    } else {
        vec![layer(0.08, 8., 16., -4.), layer(0.06, 1., 2., 0.)]
    }
}

/// Tailwind's `font-medium`. font-kit reads San Francisco's Medium face as weight 530, so a
/// 500 request would fall back to Regular there.
pub const MEDIUM: FontWeight = FontWeight(if cfg!(target_os = "macos") {
    530.
} else {
    500.
});

pub struct UiFonts {
    sans: SharedString,
    mono: SharedString,
    /// The note title's display serif: New York on macOS, else Georgia or a system serif.
    serif: SharedString,
}

impl Global for UiFonts {}

impl UiFonts {
    pub fn init(cx: &mut App) {
        // Shipping's `system-ui` is San Francisco. Core Text resolves this private name, but it
        // is absent from the listed families. Unlocked fork: the Mac app uses only SF Pro and
        // New York, so code, shortcuts and times also use SF Pro instead of SF Mono.
        let fonts = if cfg!(target_os = "macos") {
            Self {
                sans: ".SystemUIFont".into(),
                mono: ".SystemUIFont".into(),
                serif: resolve_serif(
                    cx.text_system(),
                    &[
                        ".AppleSystemUIFontSerif",
                        "New York",
                        "Georgia",
                        "Times New Roman",
                    ],
                ),
            }
        } else {
            let text_system = cx.text_system();
            Self {
                sans: resolve_family(
                    text_system,
                    &[
                        if cfg!(target_os = "windows") {
                            "Segoe UI"
                        } else {
                            "sans-serif"
                        },
                        "Noto Sans",
                        "DejaVu Sans",
                        "Liberation Sans",
                        "Arial",
                    ],
                ),
                mono: resolve_family(
                    text_system,
                    &[
                        "monospace",
                        "Consolas",
                        "DejaVu Sans Mono",
                        "Liberation Mono",
                    ],
                ),
                serif: resolve_serif(
                    text_system,
                    &[
                        "Georgia",
                        "serif",
                        "Noto Serif",
                        "DejaVu Serif",
                        "Liberation Serif",
                    ],
                ),
            }
        };
        cx.set_global(fonts);
    }
}

fn resolve_family(text_system: &TextSystem, families: &[&'static str]) -> SharedString {
    let available = text_system.all_font_names();
    for family in families {
        if !available.iter().any(|name| name == family) {
            continue;
        }
        let normal = text_system.resolve_font(&font(*family));
        let mut variant = text_system
            .get_font_for_id(normal)
            .expect("resolved system font");
        variant.style = FontStyle::Normal;
        variant.weight = FontWeight::NORMAL;
        let family = variant.family.clone();
        variant.style = FontStyle::Italic;
        let italic = text_system.resolve_font(&variant);
        variant.weight = FontWeight::BOLD;
        let bold_italic = text_system.resolve_font(&variant);
        variant.style = FontStyle::Normal;
        let bold = text_system.resolve_font(&variant);
        if normal != italic && bold != bold_italic && normal != bold && italic != bold_italic {
            return family;
        }
    }
    let id = text_system.resolve_font(&font(families[0]));
    text_system
        .get_font_for_id(id)
        .expect("resolved system font")
        .family
}

/// The first family that resolves to a real face rather than the text system's fallback.
fn resolve_serif(text_system: &TextSystem, families: &[&'static str]) -> SharedString {
    let fallback = text_system.resolve_font(&font("anarlog-missing-font-probe"));
    families
        .iter()
        .find(|family| text_system.resolve_font(&font(**family)) != fallback)
        .map(|family| SharedString::from(*family))
        .unwrap_or_else(|| "Georgia".into())
}

pub fn serif_font(cx: &App) -> SharedString {
    cx.global::<UiFonts>().serif.clone()
}

pub fn system_font(cx: &App) -> SharedString {
    cx.global::<UiFonts>().sans.clone()
}

/// San Francisco's tabular figures (`tnum`): times and counts keep their columns aligned in
/// the UI font, so they need not switch to the monospace font.
pub fn tabular_numbers() -> gpui::FontFeatures {
    gpui::FontFeatures(std::sync::Arc::new(vec![("tnum".into(), 1)]))
}

pub fn monospace_font(cx: &App) -> SharedString {
    cx.global::<UiFonts>().mono.clone()
}

pub fn is_dark(window: &Window) -> bool {
    matches!(
        window.appearance(),
        WindowAppearance::Dark | WindowAppearance::VibrantDark
    )
}

pub fn theme(window: &Window) -> Theme {
    if is_dark(window) {
        Theme::dark()
    } else {
        Theme::light()
    }
}

#[cfg(test)]
mod shape_tests {
    use super::*;

    #[test]
    fn radii_keep_their_order() {
        assert!(RADIUS_SM < RADIUS_MD);
        assert!(RADIUS_MD < RADIUS_LG);
        assert!(RADIUS_LG < RADIUS_XL);
        assert_eq!(inner_radius(RADIUS_LG, px(4.)), RADIUS_MD);
        assert_eq!(inner_radius(RADIUS_MD, px(8.)), px(3.));
    }

    #[test]
    fn shadows_are_soft_and_layered() {
        for dark in [false, true] {
            for layers in [shadow_popover(dark), shadow_card(dark), shadow_dialog(dark)] {
                assert_eq!(layers.len(), 2);
                assert!(layers[0].blur_radius > layers[1].blur_radius);
                assert!(layers.iter().all(|layer| layer.color.a < 0.5));
            }
        }
    }
}
