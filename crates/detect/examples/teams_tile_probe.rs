//! Unlocked fork: run during a Teams call to see what the screen fallback for naming who is
//! speaking reads. Captures the Teams call window once (in memory only), prints the tiles
//! outlined as speaking and the names read on them.
//!
//!   cargo run -p detect --features screen --example teams_tile_probe
//!   cargo run -p detect --features screen --example teams_tile_probe -- screenshot.png
//!
//! With a path, a saved screenshot is read instead of the live window (nothing is written).

fn main() {
    let image = match std::env::args().nth(1) {
        Some(path) => match image::open(&path) {
            Ok(image) => image.to_rgba8(),
            Err(error) => {
                eprintln!("couldn't open {path}: {error}");
                std::process::exit(1);
            }
        },
        None => {
            let teams = detect::inspect_meeting_accessibility()
                .into_iter()
                .find(|inspection| inspection.app.id.contains("com.microsoft.teams"));
            let captured = match &teams {
                Some(inspection) => {
                    println!(
                        "Teams pid={} title={:?} trusted={}",
                        inspection.pid, inspection.window_title, inspection.accessibility_trusted
                    );
                    detect::capture_meeting_window(
                        inspection.pid,
                        inspection.window_title.as_deref(),
                    )
                    .or_else(|_| detect::capture_app_meeting_window("Microsoft Teams"))
                }
                None => detect::capture_app_meeting_window("Microsoft Teams"),
            };
            match captured {
                Ok(image) => image,
                Err(error) => {
                    eprintln!("couldn't capture the Teams window: {error}");
                    std::process::exit(1);
                }
            }
        }
    };
    let (width, height) = image.dimensions();
    println!("window {width}x{height}");
    let tiles = detect::speaking_tiles(&image);
    if tiles.is_empty() {
        println!("no tile outlined as speaking");
    }
    for tile in &tiles {
        let label = detect::name_label_region(*tile, width, height);
        println!("lit tile {tile:?}, label area {label:?}");
    }
    match detect::speaking_names_in_image(&image) {
        Ok(names) => println!("names: {names:?}"),
        Err(error) => println!("couldn't read the names: {error}"),
    }
    let highlight = image
        .pixels()
        .filter(|pixel| detect::is_speaking_highlight(pixel[0], pixel[1], pixel[2]))
        .count();
    println!("highlight-coloured pixels: {highlight}");
}
