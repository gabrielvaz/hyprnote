//! `settings/dictation-shortcut.tsx`: recording a dictation shortcut stores modifiers plus the
//! DOM `KeyboardEvent.code` ("Control+Alt+KeyD"), the format the shortcut plugin parses.
//!
//! Unlocked fork: the "Keyboard shortcuts" card with "Hold to talk", "Hands-free" and "Paste
//! last dictation" rows. On macOS the recorder stores which side's modifier was held
//! ("LeftAlt+Backquote") and modifier-only shortcuts ("RightSuper", "Fn").

use gpui::{
    AnyElement, ClickEvent, Context, KeyDownEvent, Keystroke, Modifiers, ModifiersChangedEvent,
    SharedString, Window, div, prelude::*, px,
};
use serde_json::json;

use super::{controls, preferences_view::PreferencesView};
use crate::{
    dictation::keys::{self, Chord, HandsFree, Held, ShortcutSettings, Side},
    ui::{a11y::Accessible, theme::Theme},
};

/// What a key press does while recording.
#[derive(Debug, PartialEq, Eq)]
pub enum Recorded {
    Cancel,
    Ignore,
    Shortcut(String),
}

/// Which shortcut the recorder fills; `None` indexes add a new one.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Target {
    Hold(Option<usize>),
    HandsFreeStart(Option<usize>),
    HandsFreeStop(usize),
    Paste,
}

/// The recorder's state between key events.
#[derive(Debug, Default)]
pub struct Capture {
    pub target: Option<Target>,
    /// Every modifier held since the last full release, for modifier-only shortcuts.
    peak: Option<Held>,
    key_seen: bool,
}

/// The shortcut for held modifiers plus `key`. GPUI's flags decide which modifiers count; the
/// HID state (macOS) adds their sides.
fn chord(modifiers: &Modifiers, held: Option<Held>, key: Option<String>) -> Chord {
    let flags = [
        modifiers.control,
        modifiers.alt,
        modifiers.shift,
        modifiers.platform,
    ];
    let mut chord = match held {
        Some(held) => Chord::from_held(held, key),
        None => Chord {
            key,
            ..Chord::default()
        },
    };
    for (side, flag) in chord.mods.iter_mut().zip(flags) {
        if !flag {
            *side = None;
        } else if side.is_none() {
            *side = Some(Side::Any);
        }
    }
    // macOS reports Fn with arrow and function keys; only modifier-only shortcuts use it.
    chord.fn_key = false;
    chord
}

pub fn record(keystroke: &Keystroke, held: Option<Held>) -> Recorded {
    let key = keystroke.key.as_str();
    if matches!(key, "escape" | "tab") {
        return Recorded::Cancel;
    }
    let Some(code) = code(key) else {
        return Recorded::Ignore;
    };
    Recorded::Shortcut(chord(&keystroke.modifiers, held, Some(code)).to_string())
}

/// A modifier-only shortcut once every modifier is released without a key in between. Only
/// recorded where sides are known (macOS), since only the event tap can listen for them.
pub fn record_modifiers(
    capture: &mut Capture,
    modifiers: &Modifiers,
    held: Option<Held>,
) -> Option<String> {
    let held = held?;
    let mut current = Held {
        fn_key: modifiers.function,
        ..Held::default()
    };
    let flags = [
        modifiers.control,
        modifiers.alt,
        modifiers.shift,
        modifiers.platform,
    ];
    for (i, flag) in flags.into_iter().enumerate() {
        if flag {
            current.left[i] = held.left[i] || !held.right[i];
            current.right[i] = held.right[i];
        }
    }
    if !current.is_empty() {
        capture.peak = Some(capture.peak.map_or(current, |peak| peak.union(current)));
        return None;
    }
    let typed = std::mem::take(&mut capture.key_seen);
    let peak = capture.peak.take()?;
    (!typed).then(|| Chord::from_held(peak, None).to_string())
}

/// The DOM `code` for a GPUI key name, or `None` for modifiers and unmapped keys.
fn code(key: &str) -> Option<String> {
    let mut chars = key.chars();
    if let (Some(c), None) = (chars.next(), chars.next()) {
        if c.is_ascii_alphabetic() {
            return Some(format!("Key{}", c.to_ascii_uppercase()));
        }
        if c.is_ascii_digit() {
            return Some(format!("Digit{c}"));
        }
        let named = match c {
            '-' => "Minus",
            '=' => "Equal",
            '[' => "BracketLeft",
            ']' => "BracketRight",
            '\\' => "Backslash",
            ';' => "Semicolon",
            '\'' => "Quote",
            ',' => "Comma",
            '.' => "Period",
            '/' => "Slash",
            '`' => "Backquote",
            _ => return None,
        };
        return Some(named.into());
    }
    if let Some(number) = key.strip_prefix('f')
        && number.parse::<u8>().is_ok_and(|n| (1..=24).contains(&n))
    {
        return Some(format!("F{number}"));
    }
    let named = match key {
        "space" => "Space",
        "enter" => "Enter",
        "backspace" => "Backspace",
        "delete" => "Delete",
        "home" => "Home",
        "end" => "End",
        "pageup" => "PageUp",
        "pagedown" => "PageDown",
        "left" => "ArrowLeft",
        "right" => "ArrowRight",
        "up" => "ArrowUp",
        "down" => "ArrowDown",
        "insert" => "Insert",
        _ => return None,
    };
    Some(named.into())
}

/// The key caps shown for a stored shortcut.
pub fn labels(shortcut: &str) -> Vec<String> {
    keys::labels(shortcut)
}

/// Puts a recorded shortcut where the recorder was started.
pub fn apply(settings: &mut ShortcutSettings, target: Target, shortcut: String) {
    match target {
        Target::Hold(Some(index)) => {
            if let Some(slot) = settings.hold.get_mut(index) {
                *slot = shortcut;
            }
        }
        Target::Hold(None) => {
            if !settings.hold.contains(&shortcut) {
                settings.hold.push(shortcut);
            }
        }
        Target::HandsFreeStart(Some(index)) => {
            if let Some(pair) = settings.hands_free.get_mut(index) {
                // Keys shared with stop keep moving together.
                if pair.toggles() {
                    pair.stop = shortcut.clone();
                }
                pair.start = shortcut;
            }
        }
        Target::HandsFreeStart(None) => settings.hands_free.push(HandsFree::same(shortcut)),
        Target::HandsFreeStop(index) => {
            if let Some(pair) = settings.hands_free.get_mut(index) {
                pair.stop = shortcut;
            }
        }
        Target::Paste => settings.paste = Some(shortcut),
    }
}

impl PreferencesView {
    fn shortcut_settings(&self) -> ShortcutSettings {
        ShortcutSettings::resolve(
            &self.text(keys::HOLD_KEY),
            &self.text(keys::HANDS_FREE_KEY),
            &self.text(keys::PASTE_KEY),
            &self.text(keys::LEGACY_KEY),
            self.flag(keys::LEGACY_HANDS_FREE_KEY),
        )
    }

    /// Saves all three rows, which also completes the move from the legacy single shortcut.
    fn save_shortcut_settings(&mut self, settings: ShortcutSettings, cx: &mut Context<Self>) {
        self.set(keys::HOLD_KEY, json!(settings.hold_json()), cx);
        self.set(keys::HANDS_FREE_KEY, json!(settings.hands_free_json()), cx);
        self.set(
            keys::PASTE_KEY,
            json!(settings.paste.clone().unwrap_or_default()),
            cx,
        );
    }

    fn edit_shortcuts(&mut self, cx: &mut Context<Self>, edit: impl FnOnce(&mut ShortcutSettings)) {
        let mut settings = self.shortcut_settings();
        edit(&mut settings);
        self.save_shortcut_settings(settings, cx);
    }

    /// Starts recording into `target`; clicking the same shortcut again stops.
    fn start_capture(&mut self, target: Target, window: &mut Window, cx: &mut Context<Self>) {
        if self.recording_shortcut && self.shortcut_capture.target == Some(target) {
            self.set_recording_shortcut(false, cx);
            cx.notify();
            return;
        }
        self.set_recording_shortcut(true, cx);
        self.shortcut_capture = Capture {
            target: Some(target),
            ..Capture::default()
        };
        self.shortcut_error = None;
        self.shortcut_focus.focus(window, cx);
        cx.notify();
    }

    fn capture_key(&mut self, event: &KeyDownEvent, cx: &mut Context<Self>) {
        if !self.recording_shortcut {
            return;
        }
        cx.stop_propagation();
        if event.is_held {
            return;
        }
        self.shortcut_capture.key_seen = true;
        match record(&event.keystroke, keys::held_now(false)) {
            Recorded::Cancel => {
                self.set_recording_shortcut(false, cx);
                cx.notify();
            }
            Recorded::Ignore => {}
            Recorded::Shortcut(shortcut) => self.finish_capture(shortcut, cx),
        }
    }

    fn capture_modifiers(&mut self, event: &ModifiersChangedEvent, cx: &mut Context<Self>) {
        if !self.recording_shortcut {
            return;
        }
        let held = keys::held_now(event.modifiers.function);
        if let Some(shortcut) = record_modifiers(&mut self.shortcut_capture, &event.modifiers, held)
        {
            self.finish_capture(shortcut, cx);
        }
    }

    /// Validates before saving, like the shortcut plugin; an invalid choice keeps the old one.
    fn finish_capture(&mut self, shortcut: String, cx: &mut Context<Self>) {
        let target = self.shortcut_capture.target;
        self.set_recording_shortcut(false, cx);
        match (keys::validate(&shortcut), target) {
            (Ok(chord), Some(target)) => {
                self.shortcut_error = None;
                self.edit_shortcuts(cx, |settings| apply(settings, target, chord.to_string()));
            }
            (Err(error), _) => self.shortcut_error = Some(error),
            (Ok(_), None) => {}
        }
        cx.notify();
    }

    /// The "Keyboard shortcuts" card of the Dictation page.
    pub(super) fn dictation_shortcuts(&self, colors: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let settings = self.shortcut_settings();
        let enabled = self.writable(keys::HOLD_KEY);
        let recording = self
            .recording_shortcut
            .then_some(self.shortcut_capture.target)
            .flatten();
        let warnings = settings.conflicts();

        let keys_button =
            |id: String, shortcut: Option<&str>, target: Target, cx: &mut Context<Self>| {
                let listening = recording == Some(target);
                let labels = shortcut.map(labels).unwrap_or_default();
                let label = if listening {
                    "Press keys… Esc to cancel".to_owned()
                } else {
                    format!("Change shortcut {}", labels.join(" + "))
                };
                let mut button = div()
                    .id(SharedString::from(id))
                    .a11y_button(label)
                    .h(px(28.))
                    .px_2()
                    .flex()
                    .items_center()
                    .gap_1()
                    .rounded(crate::ui::theme::RADIUS_MD)
                    .border_1()
                    .border_color(if listening {
                        colors.primary
                    } else {
                        colors.input
                    })
                    .bg(colors.background)
                    .shadow_xs()
                    .text_xs()
                    .font_weight(crate::ui::theme::MEDIUM);
                if listening {
                    button = button.child(
                        div()
                            .text_color(colors.muted_foreground)
                            .child("Press keys… (Esc to cancel)"),
                    );
                } else {
                    for (index, label) in labels.into_iter().enumerate() {
                        if index > 0 {
                            button =
                                button.child(div().text_color(colors.muted_foreground).child("+"));
                        }
                        button = button.child(
                            div()
                                .px(px(6.))
                                .py(px(1.))
                                .rounded(crate::ui::theme::RADIUS_SM)
                                .border_1()
                                .border_color(colors.border)
                                .bg(colors.muted)
                                .child(label),
                        );
                    }
                }
                if enabled {
                    button = button
                        .cursor_pointer()
                        .hover(|style| style.bg(colors.accent))
                        .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                            this.start_capture(target, window, cx)
                        }));
                }
                button
            };
        let remove_button =
            |id: String, remove: Box<dyn Fn(&mut ShortcutSettings)>, cx: &mut Context<Self>| {
                div()
                    .id(SharedString::from(id))
                    .a11y_button("Remove shortcut")
                    .rounded(crate::ui::theme::RADIUS_MD)
                    .size(px(28.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .when(enabled, |view| {
                        view.cursor_pointer()
                            .hover(|style| style.bg(colors.accent))
                            .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                                this.set_recording_shortcut(false, cx);
                                this.edit_shortcuts(cx, |settings| remove(settings));
                            }))
                    })
                    .child(controls::icon(
                        "product/XIcon.svg",
                        14.,
                        colors.muted_foreground,
                    ))
            };
        let add_button = |id: &'static str, target: Target, cx: &mut Context<Self>| {
            let open = cx.listener(move |this, _: &ClickEvent, window, cx| {
                this.start_capture(target, window, cx)
            });
            controls::outline_button(
                id,
                if recording == Some(target) {
                    "Press keys…"
                } else {
                    "Add shortcut"
                },
                enabled,
                colors,
                Some(Box::new(open)),
            )
            .h(px(28.))
            .px_3()
            .text_xs()
        };
        let row = |title: &'static str, detail: &'static str, body: gpui::Div| {
            div()
                .p_4()
                .flex()
                .flex_wrap()
                .items_start()
                .justify_between()
                .gap_4()
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap_1()
                        .min_w(px(180.))
                        .child(
                            div()
                                .text_sm()
                                .font_weight(crate::ui::theme::MEDIUM)
                                .child(title),
                        )
                        .child(
                            div()
                                .text_xs()
                                .text_color(colors.muted_foreground)
                                .child(detail),
                        ),
                )
                .child(body.flex().flex_col().items_end().gap_2())
        };

        let mut hold = div();
        for (index, shortcut) in settings.hold.iter().enumerate() {
            hold = hold.child(
                div()
                    .flex()
                    .items_center()
                    .gap_1()
                    .child(keys_button(
                        format!("dictation-hold-{index}"),
                        Some(shortcut),
                        Target::Hold(Some(index)),
                        cx,
                    ))
                    .child(remove_button(
                        format!("dictation-hold-remove-{index}"),
                        Box::new(move |settings| {
                            if index < settings.hold.len() {
                                settings.hold.remove(index);
                            }
                        }),
                        cx,
                    )),
            );
        }
        let reset = cx.listener(|this, _: &ClickEvent, _, cx| {
            this.set_recording_shortcut(false, cx);
            this.edit_shortcuts(cx, |settings| {
                settings.hold = vec![keys::DEFAULT_HOLD.to_owned()]
            });
        });
        hold = hold.child(
            div()
                .flex()
                .gap_2()
                .child(
                    controls::outline_button(
                        "dictation-hold-reset",
                        "Reset",
                        enabled,
                        colors,
                        Some(Box::new(reset)),
                    )
                    .h(px(28.))
                    .px_3()
                    .text_xs(),
                )
                .child(add_button("dictation-hold-add", Target::Hold(None), cx)),
        );

        let mut hands_free = div();
        for (index, pair) in settings.hands_free.iter().enumerate() {
            hands_free = hands_free.child(
                div()
                    .flex()
                    .items_center()
                    .gap_1()
                    .child(keys_button(
                        format!("dictation-free-start-{index}"),
                        Some(&pair.start),
                        Target::HandsFreeStart(Some(index)),
                        cx,
                    ))
                    .child(
                        div()
                            .px_1()
                            .text_xs()
                            .text_color(colors.muted_foreground)
                            .child("then"),
                    )
                    .child(keys_button(
                        format!("dictation-free-stop-{index}"),
                        Some(&pair.stop),
                        Target::HandsFreeStop(index),
                        cx,
                    ))
                    .child(remove_button(
                        format!("dictation-free-remove-{index}"),
                        Box::new(move |settings| {
                            if index < settings.hands_free.len() {
                                settings.hands_free.remove(index);
                            }
                        }),
                        cx,
                    )),
            );
        }
        hands_free = hands_free.child(add_button(
            "dictation-free-add",
            Target::HandsFreeStart(None),
            cx,
        ));

        let paste = match &settings.paste {
            Some(shortcut) => div().child(
                div()
                    .flex()
                    .items_center()
                    .gap_1()
                    .child(keys_button(
                        "dictation-paste".into(),
                        Some(shortcut),
                        Target::Paste,
                        cx,
                    ))
                    .child(remove_button(
                        "dictation-paste-remove".into(),
                        Box::new(|settings| settings.paste = None),
                        cx,
                    )),
            ),
            None => div().child(add_button("dictation-paste-add", Target::Paste, cx)),
        };

        div()
            .id("dictation-shortcuts")
            .track_focus(&self.shortcut_focus)
            .on_key_down(
                cx.listener(|this, event: &KeyDownEvent, _, cx| this.capture_key(event, cx)),
            )
            .on_modifiers_changed(cx.listener(|this, event: &ModifiersChangedEvent, _, cx| {
                this.capture_modifiers(event, cx)
            }))
            .flex()
            .flex_col()
            .gap_2()
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .child(
                        div()
                            .text_sm()
                            .font_weight(crate::ui::theme::MEDIUM)
                            .child("Keyboard shortcuts"),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(colors.muted_foreground)
                            .child("Choose the keys you press to voice type in any app."),
                    ),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .rounded(crate::ui::theme::RADIUS_LG)
                    .overflow_hidden()
                    .border_1()
                    .border_color(colors.border)
                    .child(row(
                        "Hold to talk",
                        "Hold to start voice typing. Release to finish.",
                        hold,
                    ))
                    .child(div().h(px(1.)).bg(colors.border))
                    .child(row(
                        "Hands-free",
                        "Press to start voice typing. Press again to finish.",
                        hands_free,
                    ))
                    .child(div().h(px(1.)).bg(colors.border))
                    .child(row(
                        "Paste last dictation",
                        "Paste your last dictation again, in any app.",
                        paste,
                    )),
            )
            .when_some(self.shortcut_error.clone(), |view, error| {
                view.child(
                    div()
                        .id("shortcut-error")
                        .a11y_status(error.clone(), true)
                        .text_sm()
                        .text_color(colors.destructive)
                        .child(error),
                )
            })
            .children(warnings.into_iter().enumerate().map(|(index, warning)| {
                div()
                    .id(SharedString::from(format!(
                        "dictation-shortcut-conflict-{index}"
                    )))
                    .a11y_status(warning.clone(), false)
                    .text_xs()
                    .text_color(colors.destructive)
                    .child(warning)
            }))
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn press(text: &'static str) -> Recorded {
        record(&Keystroke::parse(text).unwrap(), None)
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
    fn recorded_keys_use_dom_codes_and_validate_like_shipping() {
        assert_eq!(
            press("ctrl-alt-d"),
            Recorded::Shortcut("Control+Alt+KeyD".into())
        );
        assert_eq!(
            press("cmd-shift-space"),
            Recorded::Shortcut("Shift+Super+Space".into())
        );
        assert_eq!(press("escape"), Recorded::Cancel);
        assert_eq!(press("ctrl-escape"), Recorded::Cancel);
        let Recorded::Shortcut(plain) = press("d") else {
            panic!("a letter records");
        };
        assert!(crate::dictation::shortcut::validate(&plain).is_err());
        assert!(crate::dictation::shortcut::validate("Control+Alt+KeyD").is_ok());
        assert!(crate::dictation::shortcut::validate("Shift+Super+Space").is_ok());
        assert!(crate::dictation::shortcut::validate("not-a-shortcut").is_err());
        assert_eq!(labels("Control+Alt+KeyD")[2], "D");
    }

    #[test]
    fn recorded_keys_keep_the_held_side() {
        let keystroke = Keystroke::parse("alt-`").unwrap();
        assert_eq!(
            record(&keystroke, Some(held(&[1], &[]))),
            Recorded::Shortcut("LeftAlt+Backquote".into())
        );
        // A modifier GPUI reports without a known side stays side-less; stale sides are ignored.
        let keystroke = Keystroke::parse("ctrl-cmd-v").unwrap();
        assert_eq!(
            record(&keystroke, Some(held(&[0, 2], &[]))),
            Recorded::Shortcut("LeftControl+Super+KeyV".into())
        );
    }

    #[test]
    fn modifier_only_shortcuts_record_on_release_unless_a_key_was_typed() {
        let mut capture = Capture::default();
        let command = Modifiers {
            platform: true,
            ..Modifiers::default()
        };
        assert_eq!(
            record_modifiers(&mut capture, &command, Some(held(&[], &[3]))),
            None
        );
        assert_eq!(
            record_modifiers(&mut capture, &Modifiers::default(), Some(Held::default())),
            Some("RightSuper".into())
        );
        let fn_key = Modifiers {
            function: true,
            ..Modifiers::default()
        };
        record_modifiers(&mut capture, &fn_key, Some(Held::default()));
        assert_eq!(
            record_modifiers(&mut capture, &Modifiers::default(), Some(Held::default())),
            Some("Fn".into())
        );
        record_modifiers(&mut capture, &command, Some(held(&[3], &[])));
        capture.key_seen = true;
        assert_eq!(
            record_modifiers(&mut capture, &Modifiers::default(), Some(Held::default())),
            None
        );
        // Sides unknown: no modifier-only shortcuts.
        assert_eq!(record_modifiers(&mut capture, &command, None), None);
    }

    #[test]
    fn recorded_shortcuts_land_in_the_chosen_row() {
        let mut settings = ShortcutSettings::default();
        apply(
            &mut settings,
            Target::Hold(None),
            "LeftAlt+Backquote".into(),
        );
        apply(
            &mut settings,
            Target::Hold(None),
            "LeftAlt+Backquote".into(),
        );
        assert_eq!(settings.hold, ["LeftAlt+Backquote"]);
        apply(&mut settings, Target::Hold(Some(0)), "Fn".into());
        assert_eq!(settings.hold, ["Fn"]);
        apply(
            &mut settings,
            Target::HandsFreeStart(None),
            "LeftAlt+Space".into(),
        );
        assert_eq!(settings.hands_free, [HandsFree::same("LeftAlt+Space")]);
        apply(&mut settings, Target::HandsFreeStart(Some(0)), "F13".into());
        assert_eq!(settings.hands_free, [HandsFree::same("F13")]);
        apply(&mut settings, Target::HandsFreeStop(0), "Shift+F13".into());
        assert_eq!(settings.hands_free[0].stop, "Shift+F13");
        apply(&mut settings, Target::HandsFreeStart(Some(0)), "F14".into());
        assert_eq!(
            settings.hands_free[0],
            HandsFree {
                start: "F14".into(),
                stop: "Shift+F13".into()
            }
        );
        apply(&mut settings, Target::Paste, keys::DEFAULT_PASTE.into());
        assert_eq!(settings.paste.as_deref(), Some(keys::DEFAULT_PASTE));
    }
}
