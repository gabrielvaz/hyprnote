//! The dictation shortcuts, as shipping's `plugins/shortcut` registers them: accelerators such
//! as `Control+Alt+Space` through the shared global-hotkey registration, and on macOS the
//! side-specific, Fn and modifier-only shortcuts through the native event tap
//! (`crates/shortcut-macos`). Escape (and the shortcuts' modifiers with Escape) cancel only
//! while a dictation is active.
//!
//! Unlocked fork: several shortcuts at once, each with an [`Action`] (hold to talk, hands-free
//! toggle or start/stop, paste last dictation); see [`super::keys`].

use std::{cell::RefCell, collections::HashSet, rc::Rc, sync::Mutex};

use desktop_runtime::{Result, ServiceError};
use futures::channel::mpsc::{UnboundedReceiver, UnboundedSender, unbounded};

use super::keys::{self, Binding};
use crate::platform::shortcuts::{NativeShortcuts, Shortcut, ShortcutAdapter};

/// What a shortcut does.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Action {
    /// Hold to start voice typing; release to finish.
    Hold,
    /// Hands-free with the same start and stop keys: press to start, press again to finish.
    Toggle,
    /// Hands-free with separate keys.
    ToggleStart,
    ToggleStop,
    /// Insert the last dictation again.
    PasteLast,
}

impl Action {
    const ALL: [Action; 5] = [
        Action::Hold,
        Action::Toggle,
        Action::ToggleStart,
        Action::ToggleStop,
        Action::PasteLast,
    ];

    fn id(self) -> &'static str {
        match self {
            Action::Hold => "hold",
            Action::Toggle => "toggle",
            Action::ToggleStart => "start",
            Action::ToggleStop => "stop",
            Action::PasteLast => "paste",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ShortcutEvent {
    Pressed(Action),
    Released(Action),
    /// Another key was pressed while a modifier-only shortcut was held (the user is typing).
    Interrupted(Action),
    Cancelled,
}

/// The OS side of the shortcuts; tests use a recording fake. An empty list disarms.
pub trait Shortcuts {
    fn configure(&mut self, bindings: &[Binding]) -> Result<()>;
    fn set_active(&mut self, active: bool) -> Result<()>;
}

const PREFIX: &str = "dictation:";
const CANCEL_ID: &str = "dictation-cancel";

fn failed(message: impl Into<String>) -> ServiceError {
    ServiceError::Failed(message.into().into())
}

/// Shipping's `validate` command, without registering anything.
pub fn validate(shortcut: &str) -> Result<()> {
    keys::validate(shortcut).map(|_| ()).map_err(failed)
}

/// The global-hotkey bindings for `registered`; Escape cancels only while dictating, alone or
/// with the modifiers of any dictation shortcut (`all`) still held.
fn bindings(registered: &[Binding], all: &[Binding], active: bool) -> Vec<Shortcut> {
    let binding = |id: String, accelerator: String| Shortcut {
        id: id.into(),
        accelerator: accelerator.into(),
        active_during_capture_only: false,
    };
    let mut shortcuts = Vec::new();
    for (index, registered) in registered.iter().enumerate() {
        if let Some(accelerator) = registered.chord.accelerator() {
            shortcuts.push(binding(
                format!("{PREFIX}{}:{index}", registered.action.id()),
                accelerator,
            ));
        }
    }
    if active {
        shortcuts.push(binding(CANCEL_ID.into(), "Escape".into()));
        let mut modifiers = HashSet::new();
        for chord in all.iter().map(|binding| &binding.chord) {
            if let Some(prefix) = chord.modifier_accelerator()
                && modifiers.insert(prefix.clone())
            {
                shortcuts.push(binding(
                    format!("{CANCEL_ID}-{}", modifiers.len()),
                    format!("{prefix}+Escape"),
                ));
            }
        }
    }
    shortcuts
}

fn action(id: &str) -> Option<Action> {
    let name = id.strip_prefix(PREFIX)?.split(':').next()?;
    Action::ALL.into_iter().find(|action| action.id() == name)
}

/// Routes the shared global-hotkey handler's dictation events; `false` for other shortcuts.
/// Repeated presses and releases are dropped, like shipping's `down.swap`.
pub fn router(sender: UnboundedSender<ShortcutEvent>) -> impl Fn(&str, bool) -> bool + Send + Sync {
    let down = Mutex::new(HashSet::<String>::new());
    move |id, pressed| {
        if id == CANCEL_ID || id.starts_with(&format!("{CANCEL_ID}-")) {
            if pressed {
                let _ = sender.unbounded_send(ShortcutEvent::Cancelled);
            }
            return true;
        }
        let Some(action) = action(id) else {
            return false;
        };
        let mut down = down.lock().unwrap_or_else(|error| error.into_inner());
        let changed = if pressed {
            down.insert(id.to_owned())
        } else {
            down.remove(id)
        };
        if changed {
            let _ = sender.unbounded_send(if pressed {
                ShortcutEvent::Pressed(action)
            } else {
                ShortcutEvent::Released(action)
            });
        }
        true
    }
}

pub fn channel() -> (
    UnboundedSender<ShortcutEvent>,
    UnboundedReceiver<ShortcutEvent>,
) {
    unbounded()
}

/// The application's native shortcut registration, handed to dictation once at startup.
pub struct NativeHotkeys {
    pub shortcuts: Rc<RefCell<NativeShortcuts>>,
    /// The application's own bindings, kept when dictation changes its keys.
    pub base: Vec<Shortcut>,
    pub sender: UnboundedSender<ShortcutEvent>,
    pub events: UnboundedReceiver<ShortcutEvent>,
}

impl gpui::Global for NativeHotkeys {}

pub struct NativePort {
    shortcuts: Rc<RefCell<NativeShortcuts>>,
    base: Vec<Shortcut>,
    // Only the macOS event tap sends through it; elsewhere it keeps the channel open.
    #[cfg_attr(not(target_os = "macos"), allow(dead_code))]
    sender: UnboundedSender<ShortcutEvent>,
    /// Shortcuts registered as global hotkeys.
    registered: Vec<Binding>,
    /// Every armed shortcut, for the Escape combinations.
    all: Vec<Binding>,
    active: bool,
    #[cfg(target_os = "macos")]
    tap: Option<anlg_shortcut_macos::EventTap>,
}

impl NativePort {
    pub fn new(hotkeys: NativeHotkeys) -> (Self, UnboundedReceiver<ShortcutEvent>) {
        (
            Self {
                shortcuts: hotkeys.shortcuts,
                base: hotkeys.base,
                sender: hotkeys.sender,
                registered: Vec::new(),
                all: Vec::new(),
                active: false,
                #[cfg(target_os = "macos")]
                tap: None,
            },
            hotkeys.events,
        )
    }

    fn apply(&mut self, active: bool) -> Result<()> {
        let mut all = self.base.clone();
        all.extend(bindings(&self.registered, &self.all, active));
        self.shortcuts.borrow_mut().replace(&all)
    }

    #[cfg(target_os = "macos")]
    fn listen(&mut self, tapped: &[Binding]) -> Result<()> {
        use anlg_shortcut_macos::{EventTap, Modifier, TapEvent};
        let matcher = Mutex::new(keys::Matcher::new(tapped));
        let sender = self.sender.clone();
        let tap = EventTap::start_filtered(move |event| {
            let (input, event) = match event {
                TapEvent::Key(event) => (
                    event.key.map_or(keys::Input::Flags, keys::Input::Down),
                    event,
                ),
                TapEvent::KeyUp(event) => {
                    let Some(key) = event.key else { return false };
                    (keys::Input::Up(key), event)
                }
                TapEvent::MouseClick => return false,
            };
            let modifiers = event.modifiers;
            let held = keys::held_from_flags(
                modifiers.contains(Modifier::Control),
                modifiers.contains(Modifier::Option),
                modifiers.contains(Modifier::Shift),
                modifiers.contains(Modifier::Command) || modifiers.contains(Modifier::RightCommand),
                modifiers.contains(Modifier::Fn),
            );
            let (events, consume) = matcher
                .lock()
                .unwrap_or_else(|error| error.into_inner())
                .handle(input, held);
            for event in events {
                let _ = sender.unbounded_send(event);
            }
            consume
        })
        .map_err(|error| failed(error.to_string()))?;
        self.tap = Some(tap);
        Ok(())
    }

    #[cfg(not(target_os = "macos"))]
    fn listen(&mut self, _: &[Binding]) -> Result<()> {
        Err(failed("Keyboard monitoring is available on macOS only."))
    }
}

impl Shortcuts for NativePort {
    fn configure(&mut self, bindings: &[Binding]) -> Result<()> {
        self.active = false;
        #[cfg(target_os = "macos")]
        self.tap.take();
        self.registered.clear();
        self.all.clear();
        self.apply(false)?;
        if bindings.is_empty() {
            return Ok(());
        }
        let (tapped, mut registered): (Vec<_>, Vec<_>) = bindings
            .iter()
            .cloned()
            .partition(|binding| binding.chord.needs_tap());
        let mut unavailable = None;
        if !tapped.is_empty()
            && let Err(error) = self.listen(&tapped)
        {
            // Without the tap, a side-specific shortcut still works as its side-less accelerator.
            tracing::warn!(%error, "dictation keyboard monitoring unavailable");
            for binding in tapped {
                if binding.chord.accelerator().is_some() {
                    registered.push(binding);
                } else {
                    unavailable = Some(error.to_string());
                }
            }
        }
        self.all = bindings.to_vec();
        self.registered = registered;
        self.apply(false).map_err(|error| {
            failed(format!(
                "Could not register a dictation shortcut. It may be used by another app: {error}"
            ))
        })?;
        match unavailable {
            Some(error) => Err(failed(format!(
                "Modifier-only and Fn shortcuts need Accessibility access for Anarlog: {error}"
            ))),
            None => Ok(()),
        }
    }

    fn set_active(&mut self, active: bool) -> Result<()> {
        if self.active == active {
            return Ok(());
        }
        self.apply(active)?;
        self.active = active;
        Ok(())
    }
}

/// Used when the platform has no global shortcut registration (for example Wayland).
pub struct UnavailableShortcuts;

impl Shortcuts for UnavailableShortcuts {
    fn configure(&mut self, bindings: &[Binding]) -> Result<()> {
        if bindings.is_empty() {
            Ok(())
        } else {
            Err(failed(
                "Global shortcuts are unavailable in this desktop session.",
            ))
        }
    }

    fn set_active(&mut self, _: bool) -> Result<()> {
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use std::str::FromStr;

    use global_hotkey::hotkey::HotKey;

    use super::*;
    use crate::dictation::keys::Chord;

    fn binding(chord: &str, action: Action) -> Binding {
        Binding {
            chord: Chord::parse(chord).unwrap(),
            action,
        }
    }

    #[test]
    fn rejects_invalid_and_reserved_shortcuts() {
        for shortcut in ["", "KeyD", "not-a-shortcut", "Control+Escape"] {
            assert!(validate(shortcut).is_err(), "{shortcut}");
        }
        assert!(validate("Control+Alt+Space").is_ok());
        assert!(validate("Super+Shift+KeyD").is_ok());
        assert_eq!(validate("Fn").is_ok(), cfg!(target_os = "macos"));
    }

    #[test]
    fn cancel_keys_are_registered_only_while_dictating() {
        let ids = |bindings: Vec<Shortcut>| {
            bindings
                .into_iter()
                .map(|binding| format!("{}={}", binding.id, binding.accelerator))
                .collect::<Vec<_>>()
        };
        let hold = [binding("Control+Alt+Space", Action::Hold)];
        let all = [
            hold[0].clone(),
            binding("LeftControl+LeftAlt+Backquote", Action::Toggle),
            binding("Fn", Action::Hold),
            binding(keys::DEFAULT_PASTE, Action::PasteLast),
        ];
        assert_eq!(
            ids(bindings(&hold, &all, false)),
            ["dictation:hold:0=Control+Alt+Space"]
        );
        assert_eq!(
            ids(bindings(&hold, &all, true)),
            [
                "dictation:hold:0=Control+Alt+Space",
                "dictation-cancel=Escape",
                "dictation-cancel-1=Control+Alt+Escape",
                "dictation-cancel-2=Control+Super+Escape",
            ]
        );
        assert!(bindings(&[], &[], false).is_empty());
        for binding in bindings(&all, &all, true) {
            assert!(
                HotKey::from_str(&binding.accelerator).is_ok(),
                "{binding:?}"
            );
        }
    }

    #[test]
    fn router_forwards_each_shortcut_once_and_ignores_other_shortcuts() {
        let (sender, mut events) = channel();
        let route = router(sender);
        assert!(!route("show", true));
        assert!(route("dictation:hold:0", true));
        assert!(route("dictation:hold:0", true));
        assert!(route("dictation:toggle:1", true));
        assert!(route("dictation:hold:0", false));
        assert!(route(CANCEL_ID, false));
        assert!(route("dictation-cancel-1", true));
        assert!(route("dictation:paste:2", false));
        let mut received = Vec::new();
        while let Ok(event) = events.try_recv() {
            received.push(event);
        }
        assert_eq!(
            received,
            [
                ShortcutEvent::Pressed(Action::Hold),
                ShortcutEvent::Pressed(Action::Toggle),
                ShortcutEvent::Released(Action::Hold),
                ShortcutEvent::Cancelled
            ]
        );
    }
}
