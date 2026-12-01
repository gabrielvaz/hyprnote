use gpui::{
    App, FontStyle, FontWeight, Global, SharedString, TextSystem, Window, WindowAppearance, font,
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
