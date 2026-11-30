use gpui::{
    App, FontStyle, FontWeight, Global, SharedString, TextSystem, Window, WindowAppearance, font,
};

include!(concat!(env!("OUT_DIR"), "/tokens.rs"));

/// The primary accent (Tailwind blue-500) for non-recording highlights such as the dictation
/// pill's waveform. Recording indicators keep their own red. Switch it here to restyle them all.
pub const ACCENT_PRIMARY: u32 = 0x3b82f6;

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
        // Shipping's `system-ui` and `ui-monospace` are San Francisco and SF Mono. Core Text
        // resolves these private names, but they are absent from the listed families.
        let fonts = if cfg!(target_os = "macos") {
            Self {
                sans: ".SystemUIFont".into(),
                mono: ".AppleSystemUIFontMonospaced".into(),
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
