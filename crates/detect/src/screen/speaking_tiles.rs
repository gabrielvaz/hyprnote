//! Unlocked fork: who a Microsoft Teams call shows speaking, read from the call window itself
//! when accessibility cannot tell (Teams hides its call from accessibility, or it is not
//! trusted). Teams outlines the tile of each participant speaking with a thin rounded line in
//! its accent colour and writes the participant's name at the tile's bottom-left, so the window
//! is captured, the outlined tiles found and their name labels read with Apple Vision. The
//! image only lives in memory for the duration of the call and is never written to disk.

use image::{RgbaImage, imageops};

/// A highlighted tile, in pixels of the captured image.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TileRect {
    pub x: u32,
    pub y: u32,
    pub width: u32,
    pub height: u32,
}

// A tile is a sizeable part of the call window; toolbar buttons and avatar rings are not.
const MIN_TILE_WIDTH_RATIO: f32 = 0.15;
const MIN_TILE_HEIGHT_RATIO: f32 = 0.10;
// An outline encloses the whole window only when it is the window's own focus ring.
const MAX_TILE_AREA_RATIO: f32 = 0.95;
// Share of the bounding box an outline may fill; a filled purple shape is a button or video.
const MAX_OUTLINE_FILL: f32 = 0.25;
// Share of each side (corners left out, since they are rounded) the outline must run along.
const MIN_SIDE_COVERAGE: f32 = 0.6;
// The name label sits in the tile's bottom-left corner.
const LABEL_HEIGHT_RATIO: f32 = 0.18;
const LABEL_WIDTH_RATIO: f32 = 0.70;
const MIN_LABEL_HEIGHT: u32 = 48;

/// Teams' speaking outline: #7F85F5 in the dark theme, #5B5FC7 in the light one, plus the
/// anti-aliased pixels along its edge. Both sit around hue 237° with medium saturation.
pub fn is_speaking_highlight(r: u8, g: u8, b: u8) -> bool {
    let (r, g, b) = (f32::from(r), f32::from(g), f32::from(b));
    let max = r.max(g).max(b);
    let min = r.min(g).min(b);
    if max != b || max < 110.0 {
        return false;
    }
    let chroma = max - min;
    let saturation = chroma / max;
    if chroma < 50.0 || !(0.28..=0.80).contains(&saturation) {
        return false;
    }
    // Blue is the maximum, so hue = 240 + 60 * (r - g) / chroma.
    let hue = 240.0 + 60.0 * (r - g) / chroma;
    (224.0..=252.0).contains(&hue)
}

/// The tiles outlined in the speaking colour: connected runs of highlight pixels whose bounding
/// box is tile-sized, that trace all four sides of it and leave its inside empty.
pub fn speaking_tiles(image: &RgbaImage) -> Vec<TileRect> {
    let (width, height) = image.dimensions();
    if width == 0 || height == 0 {
        return Vec::new();
    }
    let (w, h) = (width as usize, height as usize);
    let mut mask: Vec<bool> = image
        .pixels()
        .map(|pixel| is_speaking_highlight(pixel[0], pixel[1], pixel[2]))
        .collect();
    let mut tiles = Vec::new();
    let mut stack = Vec::new();
    let mut component = Vec::new();
    for start in 0..mask.len() {
        if !mask[start] {
            continue;
        }
        mask[start] = false;
        stack.push(start);
        component.clear();
        let (mut min_x, mut min_y, mut max_x, mut max_y) = (w, h, 0usize, 0usize);
        while let Some(index) = stack.pop() {
            component.push(index);
            let (x, y) = (index % w, index / w);
            min_x = min_x.min(x);
            max_x = max_x.max(x);
            min_y = min_y.min(y);
            max_y = max_y.max(y);
            for dy in -1isize..=1 {
                for dx in -1isize..=1 {
                    let (nx, ny) = (x as isize + dx, y as isize + dy);
                    if nx < 0 || ny < 0 || nx >= w as isize || ny >= h as isize {
                        continue;
                    }
                    let next = ny as usize * w + nx as usize;
                    if mask[next] {
                        mask[next] = false;
                        stack.push(next);
                    }
                }
            }
        }
        let rect = TileRect {
            x: min_x as u32,
            y: min_y as u32,
            width: (max_x - min_x + 1) as u32,
            height: (max_y - min_y + 1) as u32,
        };
        if is_tile_outline(rect, &component, width, height) {
            tiles.push(rect);
        }
    }
    tiles.sort_by_key(|tile| (tile.y, tile.x));
    tiles
}

fn is_tile_outline(rect: TileRect, pixels: &[usize], width: u32, height: u32) -> bool {
    let (image_w, image_h) = (width as f32, height as f32);
    if (rect.width as f32) < image_w * MIN_TILE_WIDTH_RATIO
        || (rect.height as f32) < image_h * MIN_TILE_HEIGHT_RATIO
    {
        return false;
    }
    let area = rect.width as f32 * rect.height as f32;
    if area > image_w * image_h * MAX_TILE_AREA_RATIO {
        return false;
    }
    if pixels.len() as f32 > area * MAX_OUTLINE_FILL {
        return false;
    }
    // Which positions along each side the outline passes through, within a thin band.
    let band = (rect.width.min(rect.height) / 40).max(4);
    let (rw, rh) = (rect.width as usize, rect.height as usize);
    let (mut top, mut bottom) = (vec![false; rw], vec![false; rw]);
    let (mut left, mut right) = (vec![false; rh], vec![false; rh]);
    for &index in pixels {
        let x = (index % width as usize) as u32 - rect.x;
        let y = (index / width as usize) as u32 - rect.y;
        if y < band {
            top[x as usize] = true;
        }
        if y >= rect.height.saturating_sub(band) {
            bottom[x as usize] = true;
        }
        if x < band {
            left[y as usize] = true;
        }
        if x >= rect.width.saturating_sub(band) {
            right[y as usize] = true;
        }
    }
    [top, bottom, left, right]
        .iter()
        .all(|side| side_coverage(side) >= MIN_SIDE_COVERAGE)
}

/// Covered share of a side, its rounded corners (the outer tenth at each end) left out.
fn side_coverage(side: &[bool]) -> f32 {
    let skip = side.len() / 10;
    let inner = &side[skip..side.len() - skip];
    if inner.is_empty() {
        return 0.0;
    }
    inner.iter().filter(|covered| **covered).count() as f32 / inner.len() as f32
}

/// Where a tile's name label is: the bottom-left of the tile, inside its outline.
pub fn name_label_region(tile: TileRect, image_width: u32, image_height: u32) -> TileRect {
    let inset = (tile.width.min(tile.height) / 100).max(3);
    let x = (tile.x + inset).min(image_width.saturating_sub(1));
    let bottom = (tile.y + tile.height)
        .saturating_sub(inset)
        .min(image_height);
    let height = ((tile.height as f32 * LABEL_HEIGHT_RATIO) as u32)
        .max(MIN_LABEL_HEIGHT)
        .min(tile.height)
        .min(bottom);
    let width = ((tile.width as f32 * LABEL_WIDTH_RATIO) as u32)
        .min(image_width.saturating_sub(x))
        .max(1);
    TileRect {
        x,
        y: bottom - height,
        width,
        height: height.max(1),
    }
}

/// Toolbar and status words Teams writes in its call window, never a participant.
const NOT_NAMES: &[&str] = &[
    "mic",
    "mute",
    "muted",
    "unmute",
    "camera",
    "share",
    "react",
    "chat",
    "people",
    "more",
    "leave",
    "view",
    "rooms",
    "apps",
    "raise",
    "notes",
    "record",
    "recording",
    "join",
    "end",
    "stop",
    "present",
    "presenting",
    "you",
    "speaker",
    "spotlight",
    "pin",
    "microfone",
    "câmera",
    "compartilhar",
    "reagir",
    "pessoas",
    "mais",
    "sair",
    "exibir",
    "gravando",
    "condividi",
    "persone",
    "altro",
    "esci",
];

/// Letters, plus what names are written with (apostrophes, hyphens, dots for initials).
fn is_name_char(c: char) -> bool {
    c.is_alphabetic() || matches!(c, '\'' | '’' | '-' | '.')
}

/// Signal bars on the user's own tile read as "ll", "|" or "ıl" before the name.
fn is_bars_glyph(token: &str) -> bool {
    !token.is_empty()
        && token.chars().count() <= 3
        && token
            .chars()
            .all(|c| matches!(c, 'l' | 'I' | 'i' | '|' | '1' | '!' | 'ı' | 'ǀ'))
}

/// The participant name in a label Vision read, without the icons around it ("ıll Gabriel
/// Vaz", "Richard MARRITT 🎙", "Ana (Guest)"), or `None` when it does not look like a name.
pub fn clean_participant_name(text: &str) -> Option<String> {
    let mut text = text.trim().to_owned();
    // "(Guest)", "(External)", "(Convidado)": a qualifier, not part of the name.
    while text.ends_with(')') {
        let Some(open) = text.rfind('(') else { break };
        text.truncate(open);
        text = text.trim_end().to_owned();
    }
    let mut tokens: Vec<String> = text
        .split_whitespace()
        .map(|token| {
            token
                .trim_matches(|c: char| !c.is_alphabetic() && c != '.')
                .trim_start_matches('.')
                .to_owned()
        })
        .filter(|token| token.chars().any(char::is_alphabetic))
        .collect();
    while tokens.len() > 1 && is_bars_glyph(&tokens[0]) {
        tokens.remove(0);
    }
    // A stray glyph after the name (a mic icon read as "s"), unless it is an initial ("D.").
    while tokens.len() > 1
        && tokens.last().is_some_and(|token| {
            token.chars().count() == 1 && !token.chars().all(char::is_uppercase)
        })
    {
        tokens.pop();
    }
    let name = tokens.join(" ");
    let length = name.chars().count();
    if !(2..=60).contains(&length) {
        return None;
    }
    let non_space: Vec<char> = name.chars().filter(|c| !c.is_whitespace()).collect();
    let letters = non_space.iter().filter(|c| c.is_alphabetic()).count();
    if non_space.iter().any(|c| !is_name_char(*c))
        || (letters as f32) < non_space.len() as f32 * 0.8
        || letters < 2
    {
        return None;
    }
    let lower = name.to_lowercase();
    if NOT_NAMES.contains(&lower.as_str()) {
        return None;
    }
    Some(name)
}

/// One line Vision read in a label crop: its text and the bottom-left corner of its box, in
/// Vision's normalised coordinates (origin at the bottom-left).
#[derive(Debug, Clone, PartialEq)]
pub struct ReadLine {
    pub text: String,
    pub x: f64,
    pub y: f64,
}

/// The name in a tile's label: of the lines that look like a name, the one nearest the
/// bottom-left corner, where Teams writes it.
pub fn label_name(lines: &[ReadLine]) -> Option<String> {
    lines
        .iter()
        .filter_map(|line| clean_participant_name(&line.text).map(|name| (name, line.x + line.y)))
        .min_by(|a, b| a.1.total_cmp(&b.1))
        .map(|(name, _)| name)
}

/// The names written on the tiles the captured Teams window shows speaking.
pub fn speaking_names_in_image(image: &RgbaImage) -> Result<Vec<String>, String> {
    let (width, height) = image.dimensions();
    let mut names = Vec::new();
    for tile in speaking_tiles(image) {
        let label = name_label_region(tile, width, height);
        let crop =
            imageops::crop_imm(image, label.x, label.y, label.width, label.height).to_image();
        let lines = super::ocr::read_lines(&crop)?;
        if let Some(name) = label_name(&lines)
            && !names.contains(&name)
        {
            names.push(name);
        }
    }
    Ok(names)
}

/// Captures a Teams call window and reads who it shows speaking. Nothing is saved.
pub fn speaking_names_from_window(
    pid: i32,
    window_title: Option<&str>,
) -> Result<Vec<String>, String> {
    let image = super::capture_meeting_window(pid, window_title)?;
    speaking_names_in_image(&image)
}

/// As `speaking_names_from_window`, for the call window of an app found by name.
pub fn speaking_names_from_app(app_name: &str) -> Result<Vec<String>, String> {
    let image = super::capture_app_meeting_window(app_name)?;
    speaking_names_in_image(&image)
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::Rgba;

    const DARK: Rgba<u8> = Rgba([32, 32, 32, 255]);
    const TILE: Rgba<u8> = Rgba([60, 60, 62, 255]);
    const PURPLE: Rgba<u8> = Rgba([127, 133, 245, 255]);
    const LIGHT_PURPLE: Rgba<u8> = Rgba([91, 95, 199, 255]);

    fn fill(image: &mut RgbaImage, rect: TileRect, color: Rgba<u8>) {
        for y in rect.y..rect.y + rect.height {
            for x in rect.x..rect.x + rect.width {
                image.put_pixel(x, y, color);
            }
        }
    }

    /// Whether a point lies inside a rounded rectangle of size `w`×`h` and corner `radius`.
    fn inside_rounded(x: i64, y: i64, w: i64, h: i64, radius: i64) -> bool {
        if x < 0 || y < 0 || x >= w || y >= h {
            return false;
        }
        let cx = x.clamp(radius, w - 1 - radius);
        let cy = y.clamp(radius, h - 1 - radius);
        (x - cx).pow(2) + (y - cy).pow(2) <= radius * radius
    }

    /// A rounded outline `thickness` pixels wide just inside `rect`.
    fn outline(image: &mut RgbaImage, rect: TileRect, thickness: u32, color: Rgba<u8>) {
        let (radius, t) = (8i64, i64::from(thickness));
        let (w, h) = (i64::from(rect.width), i64::from(rect.height));
        for y in rect.y..rect.y + rect.height {
            for x in rect.x..rect.x + rect.width {
                let (lx, ly) = (i64::from(x - rect.x), i64::from(y - rect.y));
                let outer = inside_rounded(lx, ly, w, h, radius);
                let inner = inside_rounded(lx - t, ly - t, w - 2 * t, h - 2 * t, radius - t);
                if outer && !inner {
                    image.put_pixel(x, y, color);
                }
            }
        }
    }

    fn rect(x: u32, y: u32, width: u32, height: u32) -> TileRect {
        TileRect {
            x,
            y,
            width,
            height,
        }
    }

    fn call_window() -> RgbaImage {
        let mut image = RgbaImage::from_pixel(1600, 1000, DARK);
        for tile in [
            rect(20, 100, 770, 420),
            rect(810, 100, 770, 420),
            rect(20, 540, 770, 420),
            rect(810, 540, 770, 420),
        ] {
            fill(&mut image, tile, TILE);
        }
        image
    }

    #[test]
    fn the_teams_accent_colours_are_highlights() {
        assert!(is_speaking_highlight(127, 133, 245));
        assert!(is_speaking_highlight(91, 95, 199));
        // Anti-aliased against the dark tile.
        assert!(is_speaking_highlight(95, 99, 170));
        // Greys, white text, Teams' red Leave button and a plain blue are not.
        assert!(!is_speaking_highlight(60, 60, 62));
        assert!(!is_speaking_highlight(255, 255, 255));
        assert!(!is_speaking_highlight(196, 49, 75));
        assert!(!is_speaking_highlight(0, 120, 212));
    }

    #[test]
    fn outlined_tiles_are_found_and_others_ignored() {
        let mut image = call_window();
        outline(&mut image, rect(20, 100, 770, 420), 3, PURPLE);
        outline(&mut image, rect(810, 540, 770, 420), 2, LIGHT_PURPLE);
        // A purple toolbar button and a purple avatar-sized blob inside an unlit tile.
        fill(&mut image, rect(1200, 20, 90, 50), PURPLE);
        fill(&mut image, rect(300, 650, 160, 160), PURPLE);
        let tiles = speaking_tiles(&image);
        assert_eq!(
            tiles,
            vec![rect(20, 100, 770, 420), rect(810, 540, 770, 420)]
        );
    }

    #[test]
    fn a_large_filled_purple_area_is_not_an_outline() {
        let mut image = call_window();
        fill(&mut image, rect(810, 100, 770, 420), PURPLE);
        assert!(speaking_tiles(&image).is_empty());
    }

    #[test]
    fn a_partial_line_is_not_an_outline() {
        let mut image = call_window();
        // Only the top and left edges: a divider, not a tile outline.
        fill(&mut image, rect(20, 100, 770, 3), PURPLE);
        fill(&mut image, rect(20, 100, 3, 420), PURPLE);
        assert!(speaking_tiles(&image).is_empty());
    }

    #[test]
    fn nothing_lit_finds_nothing() {
        assert!(speaking_tiles(&call_window()).is_empty());
        assert!(speaking_tiles(&RgbaImage::new(0, 0)).is_empty());
    }

    #[test]
    fn the_label_region_is_the_bottom_left_of_the_tile() {
        let label = name_label_region(rect(20, 100, 770, 420), 1600, 1000);
        assert_eq!(label.x, 24);
        assert_eq!(label.y + label.height, 516);
        assert_eq!(label.height, 75);
        assert_eq!(label.width, 539);
        // Small tiles still get a readable strip.
        let small = name_label_region(rect(0, 0, 200, 120), 1600, 1000);
        assert_eq!(small.height, MIN_LABEL_HEIGHT);
    }

    #[test]
    fn names_are_cleaned_of_icons() {
        assert_eq!(
            clean_participant_name("Juliana Villa Bedoya").as_deref(),
            Some("Juliana Villa Bedoya")
        );
        assert_eq!(
            clean_participant_name("Richard MARRITT %").as_deref(),
            Some("Richard MARRITT")
        );
        assert_eq!(
            clean_participant_name("ıll Gabriel Vaz").as_deref(),
            Some("Gabriel Vaz")
        );
        assert_eq!(
            clean_participant_name("| Gabriel Vaz").as_deref(),
            Some("Gabriel Vaz")
        );
        assert_eq!(
            clean_participant_name("Ana Souza (Guest)").as_deref(),
            Some("Ana Souza")
        );
        assert_eq!(
            clean_participant_name("John D.").as_deref(),
            Some("John D.")
        );
        assert_eq!(
            clean_participant_name("Joana D'Arc-Silva s").as_deref(),
            Some("Joana D'Arc-Silva")
        );
        assert_eq!(clean_participant_name("Zoë").as_deref(), Some("Zoë"));
    }

    #[test]
    fn toolbar_words_and_noise_are_not_names() {
        for text in [
            "Mic", "Camera", "Share", "React", "Chat", "People", "More", "Leave", "00:12:34", "",
            "a", "%", "§§ 12", "x9y8z7",
        ] {
            assert_eq!(clean_participant_name(text), None, "{text:?}");
        }
        assert_eq!(clean_participant_name(&"a".repeat(61)), None);
    }

    #[test]
    fn the_label_nearest_the_bottom_left_wins() {
        let lines = [
            ReadLine {
                text: "Quarterly review".into(),
                x: 0.4,
                y: 0.7,
            },
            ReadLine {
                text: "Juliana Villa Bedoya".into(),
                x: 0.02,
                y: 0.1,
            },
            ReadLine {
                text: "12:01".into(),
                x: 0.0,
                y: 0.0,
            },
        ];
        assert_eq!(label_name(&lines).as_deref(), Some("Juliana Villa Bedoya"));
        assert_eq!(label_name(&[]), None);
    }
}
