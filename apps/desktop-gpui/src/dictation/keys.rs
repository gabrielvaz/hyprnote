//! Unlocked fork: dictation keyboard shortcuts with two modes, "Hold to talk" and "Hands-free",
//! plus "Paste last dictation". A shortcut is stored as `+`-separated tokens: modifiers with an
//! optional side (`LeftAlt`, `RightSuper`, `Control`), `Fn`, and at most one DOM `code` key
//! (`Backquote`, `KeyV`, `Space`). Without a key it is a modifier-only shortcut. The legacy
//! accelerators (`Control+Alt+Space`, `Fn`, `RightCommand`) parse unchanged.
//!
//! Shortcuts a plain accelerator can express (any-side modifiers plus a key) go through the
//! shared global-hotkey registration; side-specific, `Fn` and modifier-only ones need the macOS
//! event tap, which this module's [`Matcher`] drives.

use std::collections::HashSet;

use serde::{Deserialize, Serialize};

use super::shortcut::{Action, ShortcutEvent};

/// Which physical key of a modifier pair a shortcut needs.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Side {
    Any,
    Left,
    Right,
}

/// Modifier families, in the order shortcuts are written.
const FAMILIES: [&str; 4] = ["Control", "Alt", "Shift", "Super"];

#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
pub struct Chord {
    /// Indexed like [`FAMILIES`]; `None` means that modifier must not be held.
    pub mods: [Option<Side>; 4],
    pub fn_key: bool,
    /// A DOM `KeyboardEvent.code`; `None` for a modifier-only shortcut.
    pub key: Option<String>,
}

/// The modifiers held right now, per side. Only the macOS event tap and recorder know sides.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Held {
    pub left: [bool; 4],
    pub right: [bool; 4],
    pub fn_key: bool,
}

impl Held {
    pub fn is_empty(&self) -> bool {
        !self.fn_key && !self.left.iter().chain(&self.right).any(|held| *held)
    }

    pub fn union(self, other: Held) -> Held {
        let mut held = self;
        for i in 0..4 {
            held.left[i] |= other.left[i];
            held.right[i] |= other.right[i];
        }
        held.fn_key |= other.fn_key;
        held
    }
}

fn family(token: &str) -> Option<usize> {
    Some(match token {
        "Control" | "Ctrl" => 0,
        "Alt" | "Option" => 1,
        "Shift" => 2,
        "Super" | "Command" | "Cmd" | "Meta" => 3,
        "CommandOrControl" | "CmdOrCtrl" => {
            if cfg!(target_os = "macos") {
                3
            } else {
                0
            }
        }
        _ => return None,
    })
}

/// `(code, label, macOS virtual key code)` for every key a shortcut may use.
const KEYS: &[(&str, &str, Option<u16>)] = &[
    ("KeyA", "A", Some(0x00)),
    ("KeyS", "S", Some(0x01)),
    ("KeyD", "D", Some(0x02)),
    ("KeyF", "F", Some(0x03)),
    ("KeyH", "H", Some(0x04)),
    ("KeyG", "G", Some(0x05)),
    ("KeyZ", "Z", Some(0x06)),
    ("KeyX", "X", Some(0x07)),
    ("KeyC", "C", Some(0x08)),
    ("KeyV", "V", Some(0x09)),
    ("KeyB", "B", Some(0x0B)),
    ("KeyQ", "Q", Some(0x0C)),
    ("KeyW", "W", Some(0x0D)),
    ("KeyE", "E", Some(0x0E)),
    ("KeyR", "R", Some(0x0F)),
    ("KeyY", "Y", Some(0x10)),
    ("KeyT", "T", Some(0x11)),
    ("KeyO", "O", Some(0x1F)),
    ("KeyU", "U", Some(0x20)),
    ("KeyI", "I", Some(0x22)),
    ("KeyP", "P", Some(0x23)),
    ("KeyL", "L", Some(0x25)),
    ("KeyJ", "J", Some(0x26)),
    ("KeyK", "K", Some(0x28)),
    ("KeyN", "N", Some(0x2D)),
    ("KeyM", "M", Some(0x2E)),
    ("Digit1", "1", Some(0x12)),
    ("Digit2", "2", Some(0x13)),
    ("Digit3", "3", Some(0x14)),
    ("Digit4", "4", Some(0x15)),
    ("Digit5", "5", Some(0x17)),
    ("Digit6", "6", Some(0x16)),
    ("Digit7", "7", Some(0x1A)),
    ("Digit8", "8", Some(0x1C)),
    ("Digit9", "9", Some(0x19)),
    ("Digit0", "0", Some(0x1D)),
    ("Backquote", "`", Some(0x32)),
    ("Minus", "-", Some(0x1B)),
    ("Equal", "=", Some(0x18)),
    ("BracketLeft", "[", Some(0x21)),
    ("BracketRight", "]", Some(0x1E)),
    ("Backslash", "\\", Some(0x2A)),
    ("Semicolon", ";", Some(0x29)),
    ("Quote", "'", Some(0x27)),
    ("Comma", ",", Some(0x2B)),
    ("Period", ".", Some(0x2F)),
    ("Slash", "/", Some(0x2C)),
    ("Space", "Space", Some(0x31)),
    ("Enter", "Enter", Some(0x24)),
    ("Tab", "Tab", Some(0x30)),
    ("Backspace", "Backspace", Some(0x33)),
    ("Delete", "Delete", Some(0x75)),
    ("Escape", "Esc", Some(0x35)),
    ("Home", "Home", Some(0x73)),
    ("End", "End", Some(0x77)),
    ("PageUp", "Page Up", Some(0x74)),
    ("PageDown", "Page Down", Some(0x79)),
    ("Insert", "Insert", Some(0x72)),
    ("ArrowLeft", "←", Some(0x7B)),
    ("ArrowRight", "→", Some(0x7C)),
    ("ArrowDown", "↓", Some(0x7D)),
    ("ArrowUp", "↑", Some(0x7E)),
    ("F1", "F1", Some(0x7A)),
    ("F2", "F2", Some(0x78)),
    ("F3", "F3", Some(0x63)),
    ("F4", "F4", Some(0x76)),
    ("F5", "F5", Some(0x60)),
    ("F6", "F6", Some(0x61)),
    ("F7", "F7", Some(0x62)),
    ("F8", "F8", Some(0x64)),
    ("F9", "F9", Some(0x65)),
    ("F10", "F10", Some(0x6D)),
    ("F11", "F11", Some(0x67)),
    ("F12", "F12", Some(0x6F)),
    ("F13", "F13", Some(0x69)),
    ("F14", "F14", Some(0x6B)),
    ("F15", "F15", Some(0x71)),
    ("F16", "F16", Some(0x6A)),
    ("F17", "F17", Some(0x40)),
    ("F18", "F18", Some(0x4F)),
    ("F19", "F19", Some(0x50)),
    ("F20", "F20", Some(0x5A)),
    ("F21", "F21", None),
    ("F22", "F22", None),
    ("F23", "F23", None),
    ("F24", "F24", None),
];

fn key_entry(code: &str) -> Option<&'static (&'static str, &'static str, Option<u16>)> {
    KEYS.iter().find(|(known, _, _)| *known == code)
}

/// The macOS virtual key code for a DOM `code`.
pub fn mac_keycode(code: &str) -> Option<u16> {
    key_entry(code).and_then(|(_, _, keycode)| *keycode)
}

impl Chord {
    pub fn parse(text: &str) -> Result<Chord, String> {
        let text = text.trim();
        if text.is_empty() {
            return Err("Choose a shortcut.".into());
        }
        let mut chord = Chord::default();
        for token in text.split('+').map(str::trim) {
            if token.is_empty() {
                return Err(format!("“{text}” is not a valid shortcut."));
            }
            if token == "Fn" {
                chord.fn_key = true;
                continue;
            }
            let (side, name) = if let Some(rest) = token.strip_prefix("Left") {
                (Side::Left, rest)
            } else if let Some(rest) = token.strip_prefix("Right")
                && family(rest).is_some()
            {
                (Side::Right, rest)
            } else {
                (Side::Any, token)
            };
            if let Some(index) = family(name) {
                if chord.mods[index].is_some() {
                    return Err(format!("“{text}” repeats a modifier."));
                }
                chord.mods[index] = Some(side);
                continue;
            }
            // "ArrowLeft"/"ArrowRight" never start with a side prefix, so only keys remain.
            if side != Side::Any || key_entry(token).is_none() {
                return Err(format!("“{token}” is not a key a shortcut can use."));
            }
            if chord.key.replace(token.to_owned()).is_some() {
                return Err("A shortcut can use only one key besides modifiers.".into());
            }
        }
        Ok(chord)
    }

    /// The rules every stored shortcut must follow, on top of parsing.
    pub fn validate(&self) -> Result<(), String> {
        if self.key.as_deref() == Some("Escape") {
            return Err("Escape is reserved for cancelling dictation. Choose another key.".into());
        }
        if !self.fn_key && self.mods.iter().all(Option::is_none) {
            return Err("Choose a shortcut with Control, Option, Shift, Command or Fn.".into());
        }
        if self.needs_tap() && !cfg!(target_os = "macos") && self.accelerator().is_none() {
            return Err("Modifier-only and Fn shortcuts are available on macOS only.".into());
        }
        Ok(())
    }

    pub fn modifier_only(&self) -> bool {
        self.key.is_none()
    }

    /// Side-specific, `Fn` and modifier-only shortcuts need the macOS event tap.
    pub fn needs_tap(&self) -> bool {
        self.fn_key
            || self.key.is_none()
            || self
                .mods
                .iter()
                .any(|side| matches!(side, Some(Side::Left | Side::Right)))
    }

    /// The global-hotkey accelerator with sides dropped, when one can express this shortcut.
    pub fn accelerator(&self) -> Option<String> {
        if self.fn_key || self.key.is_none() {
            return None;
        }
        let mut any = self.clone();
        for side in any.mods.iter_mut().flatten() {
            *side = Side::Any;
        }
        Some(any.to_string())
    }

    /// The accelerator prefix of this shortcut's modifiers (`Control+Alt`), for Escape combos.
    pub fn modifier_accelerator(&self) -> Option<String> {
        let parts = FAMILIES
            .iter()
            .zip(&self.mods)
            .filter(|(_, side)| side.is_some())
            .map(|(name, _)| *name)
            .collect::<Vec<_>>();
        (!parts.is_empty()).then(|| parts.join("+"))
    }

    pub fn from_held(held: Held, key: Option<String>) -> Chord {
        let mut chord = Chord {
            fn_key: held.fn_key,
            key,
            ..Chord::default()
        };
        for i in 0..4 {
            chord.mods[i] = match (held.left[i], held.right[i]) {
                (true, true) => Some(Side::Any),
                (true, false) => Some(Side::Left),
                (false, true) => Some(Side::Right),
                (false, false) => None,
            };
        }
        chord
    }

    /// Whether the held modifiers are exactly this shortcut's.
    pub fn mods_match(&self, held: &Held) -> bool {
        self.fn_key == held.fn_key
            && self.mods.iter().enumerate().all(|(i, side)| {
                let (left, right) = (held.left[i], held.right[i]);
                match side {
                    None => !left && !right,
                    Some(Side::Any) => left || right,
                    Some(Side::Left) => left && !right,
                    Some(Side::Right) => right && !left,
                }
            })
    }

    fn mods_compatible(&self, other: &Chord) -> bool {
        self.fn_key == other.fn_key
            && self.mods.iter().zip(&other.mods).all(|pair| match pair {
                (None, None) => true,
                (Some(a), Some(b)) => a == b || *a == Side::Any || *b == Side::Any,
                _ => false,
            })
    }

    /// Whether one key press could trigger both shortcuts: the same keys (a side-less modifier
    /// covers both sides), or a modifier-only shortcut whose modifiers start the other.
    pub fn overlaps(&self, other: &Chord) -> bool {
        self.mods_compatible(other)
            && (self.key == other.key || self.key.is_none() || other.key.is_none())
    }

    /// Key caps for the settings page, like "left ⌥" and "`".
    pub fn labels(&self) -> Vec<String> {
        let mac = cfg!(target_os = "macos");
        let names: [&str; 4] = if mac {
            ["⌃", "⌥", "⇧", "⌘"]
        } else {
            ["Ctrl", "Alt", "Shift", "Super"]
        };
        let mut labels = Vec::new();
        for (name, side) in names.iter().zip(&self.mods) {
            let Some(side) = side else { continue };
            labels.push(match (side, mac) {
                (Side::Any, _) => (*name).to_owned(),
                (Side::Left, true) => format!("left {name}"),
                (Side::Right, true) => format!("right {name}"),
                (Side::Left, false) => format!("Left {name}"),
                (Side::Right, false) => format!("Right {name}"),
            });
        }
        if self.fn_key {
            labels.push("fn".into());
        }
        if let Some(key) = &self.key {
            labels.push(
                key_entry(key)
                    .map(|(_, label, _)| (*label).to_owned())
                    .unwrap_or_else(|| key.clone()),
            );
        }
        labels
    }
}

impl std::fmt::Display for Chord {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let mut parts = Vec::new();
        for (name, side) in FAMILIES.iter().zip(&self.mods) {
            match side {
                Some(Side::Any) => parts.push((*name).to_owned()),
                Some(Side::Left) => parts.push(format!("Left{name}")),
                Some(Side::Right) => parts.push(format!("Right{name}")),
                None => {}
            }
        }
        if self.fn_key {
            parts.push("Fn".into());
        }
        if let Some(key) = &self.key {
            parts.push(key.clone());
        }
        f.write_str(&parts.join("+"))
    }
}

/// Parses and validates a stored shortcut, returning its canonical form.
pub fn validate(text: &str) -> Result<Chord, String> {
    let chord = Chord::parse(text)?;
    chord.validate()?;
    Ok(chord)
}

/// The labels for a stored shortcut; unparseable text shows as typed.
pub fn labels(text: &str) -> Vec<String> {
    Chord::parse(text)
        .map(|chord| chord.labels())
        .unwrap_or_else(|_| vec![text.to_owned()])
}

pub const HOLD_KEY: &str = "dictation_hold_shortcuts";
pub const HANDS_FREE_KEY: &str = "dictation_handsfree_shortcuts";
pub const PASTE_KEY: &str = "dictation_paste_last_shortcut";
pub const LEGACY_KEY: &str = "dictation_shortcut";
pub const LEGACY_HANDS_FREE_KEY: &str = "dictation_hands_free";

/// The hold-to-talk shortcut a fresh install (and "Reset") uses; the legacy default.
pub const DEFAULT_HOLD: &str = "Control+Alt+Space";
pub const DEFAULT_PASTE: &str = "LeftControl+LeftSuper+KeyV";

/// One hands-free shortcut: `start` begins voice typing, `stop` finishes it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct HandsFree {
    pub start: String,
    pub stop: String,
}

impl<'de> Deserialize<'de> for HandsFree {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        #[serde(untagged)]
        enum Stored {
            Same(String),
            Pair { start: String, stop: Option<String> },
        }
        Ok(match Stored::deserialize(deserializer)? {
            Stored::Same(start) => HandsFree {
                stop: start.clone(),
                start,
            },
            Stored::Pair { start, stop } => HandsFree {
                stop: stop
                    .filter(|stop| !stop.is_empty())
                    .unwrap_or(start.clone()),
                start,
            },
        })
    }
}

impl HandsFree {
    pub fn same(shortcut: impl Into<String>) -> Self {
        let start = shortcut.into();
        Self {
            stop: start.clone(),
            start,
        }
    }

    /// Start and stop are the same keys, so one press toggles.
    pub fn toggles(&self) -> bool {
        match (Chord::parse(&self.start), Chord::parse(&self.stop)) {
            (Ok(start), Ok(stop)) => start == stop,
            _ => self.start == self.stop,
        }
    }
}

/// The three shortcut rows of the Dictation settings page.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ShortcutSettings {
    pub hold: Vec<String>,
    pub hands_free: Vec<HandsFree>,
    pub paste: Option<String>,
}

impl ShortcutSettings {
    /// Reads the stored settings. Until either list has been saved, the legacy single shortcut
    /// moves into the list its `dictation_hands_free` mode chose; the page then saves both.
    pub fn resolve(
        hold: &str,
        hands_free: &str,
        paste: &str,
        legacy: &str,
        legacy_hands_free: bool,
    ) -> Self {
        let paste = Some(paste.trim())
            .filter(|paste| !paste.is_empty())
            .map(str::to_owned);
        if hold.trim().is_empty() && hands_free.trim().is_empty() {
            let legacy = legacy.trim();
            let mut settings = Self {
                paste,
                ..Self::default()
            };
            if !legacy.is_empty() {
                if legacy_hands_free {
                    settings.hands_free.push(HandsFree::same(legacy));
                } else {
                    settings.hold.push(legacy.to_owned());
                }
            }
            return settings;
        }
        Self {
            hold: serde_json::from_str(hold).unwrap_or_default(),
            hands_free: serde_json::from_str(hands_free).unwrap_or_default(),
            paste,
        }
    }

    pub fn hold_json(&self) -> String {
        serde_json::to_string(&self.hold).unwrap_or_else(|_| "[]".into())
    }

    pub fn hands_free_json(&self) -> String {
        serde_json::to_string(&self.hands_free).unwrap_or_else(|_| "[]".into())
    }

    /// Every stored shortcut with the row it belongs to, for conflicts and bindings.
    fn slots(&self) -> Vec<(&'static str, &str, Action)> {
        let mut slots = Vec::new();
        for shortcut in &self.hold {
            slots.push(("Hold to talk", shortcut.as_str(), Action::Hold));
        }
        for pair in &self.hands_free {
            if pair.toggles() {
                slots.push(("Hands-free", pair.start.as_str(), Action::Toggle));
            } else {
                slots.push(("Hands-free", pair.start.as_str(), Action::ToggleStart));
                slots.push(("Hands-free", pair.stop.as_str(), Action::ToggleStop));
            }
        }
        if let Some(paste) = &self.paste {
            slots.push(("Paste last dictation", paste.as_str(), Action::PasteLast));
        }
        slots
    }

    /// Inline warnings for shortcuts that are invalid or that one key press would share.
    pub fn conflicts(&self) -> Vec<String> {
        let mut warnings = Vec::new();
        let mut seen: Vec<(&str, Chord)> = Vec::new();
        for (row, text, _) in self.slots() {
            let chord = match validate(text) {
                Ok(chord) => chord,
                Err(error) => {
                    warnings.push(format!("{row}: {error}"));
                    continue;
                }
            };
            if let Some((other, _)) = seen.iter().find(|(_, other)| other.overlaps(&chord)) {
                let keys = chord.labels().join(" + ");
                warnings.push(if *other == row {
                    format!("{row} uses {keys} more than once.")
                } else {
                    format!("{keys} is used by both {other} and {row}. Only {other} will work.")
                });
            }
            seen.push((row, chord));
        }
        warnings.dedup();
        warnings
    }

    /// What dictation listens for: valid shortcuts, dropping any that overlap an earlier one.
    pub fn bindings(&self) -> Vec<Binding> {
        let mut bindings: Vec<Binding> = Vec::new();
        for (_, text, action) in self.slots() {
            let Ok(chord) = validate(text) else { continue };
            if bindings
                .iter()
                .any(|binding| binding.chord.overlaps(&chord))
            {
                continue;
            }
            bindings.push(Binding { chord, action });
        }
        bindings
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Binding {
    pub chord: Chord,
    pub action: Action,
}

/// What the macOS event tap saw.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Input {
    Down(u16),
    Up(u16),
    /// A modifier was pressed or released.
    Flags,
}

/// Matches the event tap's key stream against the tap-only shortcuts.
pub struct Matcher {
    entries: Vec<Entry>,
    down: HashSet<u16>,
}

struct Entry {
    chord: Chord,
    keycode: Option<u16>,
    action: Action,
    active: bool,
    interrupted: bool,
}

impl Matcher {
    pub fn new(bindings: &[Binding]) -> Self {
        let entries = bindings
            .iter()
            .filter_map(|binding| {
                let keycode = match &binding.chord.key {
                    Some(key) => Some(mac_keycode(key)?),
                    None => None,
                };
                Some(Entry {
                    chord: binding.chord.clone(),
                    keycode,
                    action: binding.action,
                    active: false,
                    interrupted: false,
                })
            })
            .collect();
        Self {
            entries,
            down: HashSet::new(),
        }
    }

    /// The shortcut events for one tap event, and whether to swallow it so the shortcut's key
    /// is not typed into the focused app. Key releases are never swallowed.
    pub fn handle(&mut self, input: Input, held: Held) -> (Vec<ShortcutEvent>, bool) {
        let mut events = Vec::new();
        let mut consume = false;
        match input {
            Input::Down(keycode) => {
                if !self.down.insert(keycode) {
                    // Auto-repeat: keep swallowing an active shortcut's key.
                    let active = self
                        .entries
                        .iter()
                        .any(|entry| entry.active && entry.keycode == Some(keycode));
                    return (events, active);
                }
                for entry in &mut self.entries {
                    if entry.active && entry.keycode.is_none() && !entry.interrupted {
                        entry.interrupted = true;
                        events.push(ShortcutEvent::Interrupted(entry.action));
                    }
                }
                if let Some(entry) = self.entries.iter_mut().find(|entry| {
                    !entry.active && entry.keycode == Some(keycode) && entry.chord.mods_match(&held)
                }) {
                    entry.active = true;
                    events.push(ShortcutEvent::Pressed(entry.action));
                    consume = true;
                }
            }
            Input::Up(keycode) => {
                self.down.remove(&keycode);
                for entry in &mut self.entries {
                    if entry.active && entry.keycode == Some(keycode) {
                        entry.active = false;
                        events.push(ShortcutEvent::Released(entry.action));
                    }
                }
            }
            Input::Flags => {
                for entry in &mut self.entries {
                    if entry.active && !entry.chord.mods_match(&held) {
                        entry.active = false;
                        events.push(ShortcutEvent::Released(entry.action));
                    }
                }
                if let Some(entry) = self.entries.iter_mut().find(|entry| {
                    !entry.active && entry.keycode.is_none() && entry.chord.mods_match(&held)
                }) {
                    entry.active = true;
                    entry.interrupted = false;
                    events.push(ShortcutEvent::Pressed(entry.action));
                    consume = true;
                }
            }
        }
        (events, consume)
    }
}

/// The modifiers held right now, with sides, from the HID state; `None` where sides are not
/// known, so the recorder stores side-less modifiers there.
#[cfg(target_os = "macos")]
pub fn held_now(fn_key: bool) -> Option<Held> {
    // `[family] = (left, right)` virtual key codes.
    const SIDES: [(u16, u16); 4] = [(0x3B, 0x3E), (0x3A, 0x3D), (0x38, 0x3C), (0x37, 0x36)];
    #[link(name = "CoreGraphics", kind = "framework")]
    unsafe extern "C" {
        fn CGEventSourceKeyState(state_id: i32, key: u16) -> bool;
    }
    // kCGEventSourceStateHIDSystemState
    let down = |key: u16| unsafe { CGEventSourceKeyState(1, key) };
    let mut held = Held {
        fn_key,
        ..Held::default()
    };
    for (i, (left, right)) in SIDES.into_iter().enumerate() {
        held.left[i] = down(left);
        held.right[i] = down(right);
    }
    Some(held)
}

#[cfg(not(target_os = "macos"))]
pub fn held_now(_fn_key: bool) -> Option<Held> {
    None
}

/// The tap's decoded modifier flags with sides from the HID state; a family the flags report
/// without a physical key down (a synthetic event) counts as its left key.
#[cfg(target_os = "macos")]
pub fn held_from_flags(control: bool, alt: bool, shift: bool, command: bool, fn_key: bool) -> Held {
    let mut held = held_now(fn_key).unwrap_or_default();
    for (i, flag) in [control, alt, shift, command].into_iter().enumerate() {
        if !flag {
            held.left[i] = false;
            held.right[i] = false;
        } else if !held.left[i] && !held.right[i] {
            held.left[i] = true;
        }
    }
    held
}

#[cfg(test)]
mod tests {
    use super::*;

    fn chord(text: &str) -> Chord {
        Chord::parse(text).unwrap()
    }

    fn held(left: &[usize], right: &[usize]) -> Held {
        let mut held = Held::default();
        for i in left {
            held.left[*i] = true;
        }
        for i in right {
            held.right[*i] = true;
        }
        held
    }

    #[test]
    fn shortcuts_parse_sides_and_round_trip_in_canonical_order() {
        let alt_backquote = chord("LeftAlt+Backquote");
        assert_eq!(alt_backquote.mods, [None, Some(Side::Left), None, None]);
        assert_eq!(alt_backquote.key.as_deref(), Some("Backquote"));
        assert_eq!(alt_backquote.to_string(), "LeftAlt+Backquote");
        assert_eq!(
            chord("KeyV+LeftSuper+LeftControl").to_string(),
            DEFAULT_PASTE
        );
        assert_eq!(chord("Control+Alt+Space").to_string(), "Control+Alt+Space");
        assert_eq!(chord("Option+Cmd+KeyD").to_string(), "Alt+Super+KeyD");
        // The legacy macOS-only choices.
        assert_eq!(chord("RightCommand").to_string(), "RightSuper");
        assert!(chord("RightCommand").modifier_only());
        assert!(chord("Fn").fn_key);
        assert_eq!(chord("ArrowLeft+Shift").to_string(), "Shift+ArrowLeft");
        for invalid in [
            "",
            "+",
            "Control+",
            "Control+Control+KeyA",
            "KeyA+KeyB",
            "Hyper+KeyA",
        ] {
            assert!(Chord::parse(invalid).is_err(), "{invalid}");
        }
    }

    #[test]
    fn validation_keeps_the_legacy_rules() {
        assert!(validate("Control+Alt+Space").is_ok());
        assert!(validate("KeyD").is_err());
        assert!(validate("Control+Escape").is_err());
        assert_eq!(validate("Fn").is_ok(), cfg!(target_os = "macos"));
        assert_eq!(validate("LeftAlt").is_ok(), cfg!(target_os = "macos"));
        // A side-specific shortcut with a key degrades to an accelerator elsewhere.
        assert!(validate("LeftAlt+Backquote").is_ok());
    }

    #[test]
    fn only_side_specific_fn_and_modifier_only_shortcuts_need_the_tap() {
        assert!(!chord("Control+Alt+Space").needs_tap());
        assert!(chord("LeftAlt+Backquote").needs_tap());
        assert!(chord("RightSuper").needs_tap());
        assert!(chord("Fn").needs_tap());
        assert_eq!(
            chord(DEFAULT_PASTE).accelerator().as_deref(),
            Some("Control+Super+KeyV")
        );
        assert_eq!(chord("Fn").accelerator(), None);
        assert_eq!(
            chord("LeftControl+Shift+KeyD")
                .modifier_accelerator()
                .as_deref(),
            Some("Control+Shift")
        );
    }

    #[test]
    fn labels_show_sides_like_the_reference() {
        if cfg!(target_os = "macos") {
            assert_eq!(chord("LeftAlt+Backquote").labels(), ["left ⌥", "`"]);
            assert_eq!(chord(DEFAULT_PASTE).labels(), ["left ⌃", "left ⌘", "V"]);
            assert_eq!(labels("Control+Alt+KeyD"), ["⌃", "⌥", "D"]);
        }
        assert_eq!(labels("Fn"), ["fn"]);
    }

    #[test]
    fn overlapping_shortcuts_are_the_same_keys_or_a_modifier_only_prefix() {
        assert!(chord("Alt+Space").overlaps(&chord("LeftAlt+Space")));
        assert!(!chord("LeftAlt+Space").overlaps(&chord("RightAlt+Space")));
        assert!(!chord("Alt+Space").overlaps(&chord("Alt+Shift+Space")));
        assert!(chord("LeftAlt").overlaps(&chord("LeftAlt+Backquote")));
        assert!(!chord("LeftAlt").overlaps(&chord("LeftControl+Backquote")));
    }

    #[test]
    fn legacy_settings_migrate_into_the_matching_list() {
        let hold = ShortcutSettings::resolve("", "", DEFAULT_PASTE, "Control+Alt+Space", false);
        assert_eq!(hold.hold, ["Control+Alt+Space"]);
        assert!(hold.hands_free.is_empty());
        assert_eq!(hold.paste.as_deref(), Some(DEFAULT_PASTE));

        let free = ShortcutSettings::resolve("", "", "", "Fn", true);
        assert!(free.hold.is_empty());
        assert_eq!(free.hands_free, [HandsFree::same("Fn")]);
        assert_eq!(free.paste, None);

        // Once either list is saved the legacy value is ignored, even an empty list.
        let saved = ShortcutSettings::resolve("[]", "", "", "Control+Alt+Space", false);
        assert_eq!(saved, ShortcutSettings::default());
    }

    #[test]
    fn lists_serialize_as_json_and_accept_shorthand_hands_free_entries() {
        let settings = ShortcutSettings {
            hold: vec!["LeftAlt+Backquote".into(), "Control+Alt+Space".into()],
            hands_free: vec![
                HandsFree::same("LeftAlt+Space"),
                HandsFree {
                    start: "F13".into(),
                    stop: "Shift+F13".into(),
                },
            ],
            paste: None,
        };
        assert_eq!(
            settings.hold_json(),
            r#"["LeftAlt+Backquote","Control+Alt+Space"]"#
        );
        let round = ShortcutSettings::resolve(
            &settings.hold_json(),
            &settings.hands_free_json(),
            "",
            "",
            false,
        );
        assert_eq!(round, settings);
        let shorthand =
            ShortcutSettings::resolve("[]", r#"["Fn", {"start": "LeftAlt+Space"}]"#, "", "", false);
        assert_eq!(
            shorthand.hands_free,
            [HandsFree::same("Fn"), HandsFree::same("LeftAlt+Space")]
        );
        assert!(
            ShortcutSettings::resolve("not json", "[]", "", "", false)
                .hold
                .is_empty()
        );
    }

    #[test]
    fn bindings_merge_same_start_and_stop_and_drop_conflicts() {
        let settings = ShortcutSettings {
            hold: vec!["LeftAlt+Backquote".into(), "KeyD".into()],
            hands_free: vec![
                HandsFree::same("Alt+Backquote"),
                HandsFree {
                    start: "Control+Alt+KeyS".into(),
                    stop: "Control+Alt+KeyX".into(),
                },
            ],
            paste: Some(DEFAULT_PASTE.into()),
        };
        let actions = settings
            .bindings()
            .into_iter()
            .map(|binding| (binding.chord.to_string(), binding.action))
            .collect::<Vec<_>>();
        assert_eq!(
            actions,
            [
                ("LeftAlt+Backquote".to_owned(), Action::Hold),
                ("Control+Alt+KeyS".to_owned(), Action::ToggleStart),
                ("Control+Alt+KeyX".to_owned(), Action::ToggleStop),
                (DEFAULT_PASTE.to_owned(), Action::PasteLast),
            ]
        );
        let warnings = settings.conflicts();
        assert_eq!(warnings.len(), 2, "{warnings:?}");
        assert!(warnings[0].starts_with("Hold to talk:"));
        assert!(warnings[1].contains("both Hold to talk and Hands-free"));
        assert!(
            ShortcutSettings {
                hands_free: vec![HandsFree::same("Control+Alt+Space")],
                ..Default::default()
            }
            .conflicts()
            .is_empty()
        );
    }

    #[test]
    fn matcher_presses_on_key_down_and_releases_on_key_up_or_lost_modifier() {
        let mut matcher = Matcher::new(&[
            Binding {
                chord: chord("LeftAlt+Backquote"),
                action: Action::Hold,
            },
            Binding {
                chord: chord(DEFAULT_PASTE),
                action: Action::PasteLast,
            },
        ]);
        let left_alt = held(&[1], &[]);
        let backquote = mac_keycode("Backquote").unwrap();
        // The right Option key does not match a left-Option shortcut.
        assert_eq!(
            matcher.handle(Input::Down(backquote), held(&[], &[1])),
            (vec![], false)
        );
        matcher.handle(Input::Up(backquote), held(&[], &[1]));
        assert_eq!(matcher.handle(Input::Flags, left_alt), (vec![], false));
        assert_eq!(
            matcher.handle(Input::Down(backquote), left_alt),
            (vec![ShortcutEvent::Pressed(Action::Hold)], true)
        );
        // Auto-repeat is swallowed without another press.
        assert_eq!(
            matcher.handle(Input::Down(backquote), left_alt),
            (vec![], true)
        );
        assert_eq!(
            matcher.handle(Input::Up(backquote), left_alt),
            (vec![ShortcutEvent::Released(Action::Hold)], false)
        );
        // Releasing Option before the key also finishes.
        matcher.handle(Input::Down(backquote), left_alt);
        assert_eq!(
            matcher.handle(Input::Flags, Held::default()),
            (vec![ShortcutEvent::Released(Action::Hold)], false)
        );
        assert_eq!(
            matcher.handle(Input::Up(backquote), Held::default()),
            (vec![], false)
        );
        // An extra modifier is a different chord.
        assert_eq!(
            matcher.handle(Input::Down(backquote), held(&[1, 2], &[])),
            (vec![], false)
        );
        matcher.handle(Input::Up(backquote), Held::default());
        let v = mac_keycode("KeyV").unwrap();
        assert_eq!(
            matcher.handle(Input::Down(v), held(&[0, 3], &[])),
            (vec![ShortcutEvent::Pressed(Action::PasteLast)], true)
        );
    }

    #[test]
    fn modifier_only_shortcuts_press_on_the_modifier_and_report_typing_as_interruption() {
        let mut matcher = Matcher::new(&[Binding {
            chord: chord("RightSuper"),
            action: Action::Toggle,
        }]);
        let right_command = held(&[], &[3]);
        assert_eq!(
            matcher.handle(Input::Flags, held(&[3], &[])),
            (vec![], false)
        );
        matcher.handle(Input::Flags, Held::default());
        assert_eq!(
            matcher.handle(Input::Flags, right_command),
            (vec![ShortcutEvent::Pressed(Action::Toggle)], true)
        );
        let c = mac_keycode("KeyC").unwrap();
        assert_eq!(
            matcher.handle(Input::Down(c), right_command),
            (vec![ShortcutEvent::Interrupted(Action::Toggle)], false)
        );
        assert_eq!(matcher.handle(Input::Up(c), right_command), (vec![], false));
        assert_eq!(
            matcher.handle(Input::Flags, Held::default()),
            (vec![ShortcutEvent::Released(Action::Toggle)], false)
        );
    }

    #[test]
    fn recorded_held_keys_become_side_specific_shortcuts() {
        assert_eq!(
            Chord::from_held(held(&[1], &[]), Some("Backquote".into())).to_string(),
            "LeftAlt+Backquote"
        );
        assert_eq!(
            Chord::from_held(held(&[0], &[0, 3]), None).to_string(),
            "Control+RightSuper"
        );
        assert!(held(&[1], &[]).union(held(&[], &[3])).right[3]);
        assert!(Held::default().is_empty());
    }
}
