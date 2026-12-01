//! Drag and drop between the timeline, notes and chat: shipping's session drag
//! (`chat/context/session-drag.ts`) and its file drops (`packages/editor/src/plugins/
//! file-handler.ts`, `session/components/note-input/file-handler.ts`).

use std::path::{Path, PathBuf};

use desktop_runtime::SessionId;
use gpui::{Context, SharedString, Window, div, prelude::*, px};

use crate::ui::theme::theme;

/// A timeline note being dragged: chat adds it as context, the editor mentions it.
#[derive(Clone, Debug)]
pub struct SessionDrag {
    pub id: SessionId,
    pub title: SharedString,
}

impl SessionDrag {
    /// Shipping's `writeSessionContextDragData` labels an untitled note "Untitled".
    pub fn new(id: SessionId, title: &str) -> Self {
        let title = title.trim();
        Self {
            id,
            title: if title.is_empty() { "Untitled" } else { title }
                .to_owned()
                .into(),
        }
    }
}

/// The ghost under the pointer, like the browser's drag image of the timeline item.
impl Render for SessionDrag {
    fn render(&mut self, window: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let colors = theme(window);
        div()
            .max_w(px(240.))
            .px_3()
            .py_2()
            .rounded(crate::ui::theme::RADIUS_MD)
            .bg(colors.accent)
            .text_sm()
            .text_color(colors.foreground)
            .opacity(0.75)
            .truncate()
            .child(self.title.clone())
    }
}

/// Shipping's `AUDIO_EXTENSIONS` plus `qta`, the types a note accepts as its recording.
const AUDIO: [&str; 9] = [
    "wav", "mp3", "ogg", "mp4", "m4a", "flac", "webm", "aac", "qta",
];

pub fn is_audio(path: &Path) -> bool {
    path.extension()
        .and_then(|extension| extension.to_str())
        .is_some_and(|extension| AUDIO.contains(&extension.to_ascii_lowercase().as_str()))
}

/// The note itself takes a single dropped audio file as its recording, so the editor and
/// the chat composer leave such a drop alone.
pub fn note_audio_drop(paths: &[PathBuf]) -> bool {
    matches!(paths, [path] if is_audio(path))
}

/// Shipping's `getAudioDrop`: the first audio file belongs to the note's recording; every
/// other file is attached where it was dropped.
pub fn attachable(paths: &[PathBuf]) -> Vec<PathBuf> {
    let audio = paths.iter().position(|path| is_audio(path));
    paths
        .iter()
        .enumerate()
        .filter(|(index, _)| Some(*index) != audio)
        .map(|(_, path)| path.clone())
        .collect()
}

/// Text that is only existing file paths (one per line, plain or `file://`), as screenshot
/// tools and Finder copy them; `None` for any other text.
pub fn copied_files(text: &str) -> Option<Vec<PathBuf>> {
    let lines: Vec<&str> = text
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .collect();
    if lines.is_empty() || lines.len() > 20 {
        return None;
    }
    let mut paths = Vec::new();
    for line in lines {
        let raw = match line.strip_prefix("file://") {
            Some(rest) => percent_decode(rest),
            None => line.to_owned(),
        };
        let path = PathBuf::from(raw);
        if !path.is_absolute() || !path.is_file() {
            return None;
        }
        paths.push(path);
    }
    Some(paths)
}

fn percent_decode(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%'
            && i + 2 < bytes.len()
            && let Ok(byte) = u8::from_str_radix(&text[i + 1..i + 3], 16)
        {
            out.push(byte);
            i += 3;
            continue;
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn copied_file_paths_are_files_and_other_text_is_not() {
        let dir = std::env::temp_dir().join(format!("anarlog-copied-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("Screenshot at 15.36.07.png");
        std::fs::write(&file, b"png").unwrap();
        let plain = file.display().to_string();
        assert_eq!(copied_files(&plain), Some(vec![file.clone()]));
        let url = format!("file://{}", plain.replace(' ', "%20"));
        assert_eq!(copied_files(&url), Some(vec![file.clone()]));
        assert_eq!(copied_files("hello world"), None);
        assert_eq!(copied_files(&format!("{plain}\nnot a path")), None);
        assert_eq!(copied_files("/no/such/file.png"), None);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn audio_drops_follow_shipping_types_and_leave_the_rest_to_attach() {
        let paths = |names: &[&str]| names.iter().map(PathBuf::from).collect::<Vec<_>>();
        assert!(note_audio_drop(&paths(&["/tmp/Call.M4A"])));
        assert!(note_audio_drop(&paths(&["/tmp/voice.qta"])));
        assert!(!note_audio_drop(&paths(&["/tmp/photo.png"])));
        assert!(!note_audio_drop(&paths(&["/tmp/a.mp3", "/tmp/b.png"])));
        assert_eq!(
            attachable(&paths(&["/tmp/a.png", "/tmp/b.wav", "/tmp/c.mp3"])),
            paths(&["/tmp/a.png", "/tmp/c.mp3"])
        );
        assert_eq!(
            SessionDrag::new(SessionId("s".into()), "  ").title,
            "Untitled"
        );
    }
}
