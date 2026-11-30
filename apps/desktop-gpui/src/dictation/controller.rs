//! Shipping's `DictationController` (`dictation/controller.ts`) as a synchronous state
//! machine. Each input returns the work the host must start; the host reports completion back
//! (`started`, `released`, `finished`), so press/release/cancel ordering stays testable without
//! audio, providers or windows.
//!
//! Unlocked fork: each dictation remembers whether a hold-to-talk or a hands-free shortcut
//! started it, so both kinds of shortcut can be armed at once.

use std::time::Instant;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Phase {
    #[default]
    Idle,
    Starting,
    Recording,
    Transcribing,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Effect {
    /// Check permissions, capture the focused field and open the microphone.
    Start,
    /// Stop the recording, transcribe it and insert the text.
    Finish,
    /// Release the microphone without transcribing.
    Cancel,
    /// A hold shortcut was only tapped: the host cancels the dictation it just started.
    Discard,
}

/// How the current dictation ends: on the shortcut's release, or on another press.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Mode {
    #[default]
    Hold,
    HandsFree,
}

/// Recordings end on their own after five minutes, like shipping's `setTimeout`.
pub const MAX_RECORDING: std::time::Duration = std::time::Duration::from_secs(300);

/// A hold shortcut released sooner than this was a tap, not dictation; it is discarded.
pub const TAP: std::time::Duration = std::time::Duration::from_millis(250);

#[derive(Debug, Default)]
pub struct Controller {
    phase: Phase,
    mode: Mode,
    cancelled: bool,
    released: bool,
    /// When the shortcut that started this dictation went down.
    pressed_at: Option<Instant>,
    /// Identifies the current recording so a stale five-minute timer cannot finish a newer one.
    recording: u64,
}

impl Controller {
    pub fn phase(&self) -> Phase {
        self.phase
    }

    pub fn mode(&self) -> Mode {
        self.mode
    }

    /// Whether the user cancelled; late results and errors are then dropped.
    pub fn cancelled(&self) -> bool {
        self.cancelled
    }

    pub fn recording(&self) -> u64 {
        self.recording
    }

    /// Starts a dictation in `mode` when none is running.
    pub fn begin(&mut self, mode: Mode, now: Instant) -> Option<Effect> {
        if self.phase != Phase::Idle {
            return None;
        }
        self.cancelled = false;
        self.released = false;
        self.mode = mode;
        self.pressed_at = Some(now);
        self.phase = Phase::Starting;
        Some(Effect::Start)
    }

    /// A shortcut press: starts a dictation, or finishes a hands-free one.
    pub fn press(&mut self, mode: Mode, now: Instant) -> Option<Effect> {
        if self.phase == Phase::Idle {
            self.begin(mode, now)
        } else {
            self.stop()
        }
    }

    /// A hands-free stop shortcut; hold-to-talk dictation ends on its release instead.
    pub fn stop(&mut self) -> Option<Effect> {
        if self.mode == Mode::HandsFree && self.phase != Phase::Transcribing && !self.cancelled {
            self.complete()
        } else {
            None
        }
    }

    /// A hold shortcut's release finishes a hold-to-talk dictation, or discards it when the
    /// key was only tapped. Hands-free dictation ignores releases.
    pub fn release(&mut self, now: Instant) -> Option<Effect> {
        if self.mode != Mode::Hold || self.cancelled {
            return None;
        }
        if matches!(self.phase, Phase::Starting | Phase::Recording) && self.tapped(now) {
            return Some(Effect::Discard);
        }
        self.complete()
    }

    /// Typing right after a modifier-only shortcut went down: it was not meant for dictation.
    pub fn interrupted(&mut self, now: Instant) -> Option<Effect> {
        (matches!(self.phase, Phase::Starting | Phase::Recording)
            && !self.cancelled
            && self.tapped(now))
        .then_some(Effect::Discard)
    }

    fn tapped(&self, now: Instant) -> bool {
        self.pressed_at
            .is_some_and(|pressed| now.saturating_duration_since(pressed) < TAP)
    }

    /// Finishes now: the hands-free stop, the panel's Done button or the time limit.
    pub fn complete(&mut self) -> Option<Effect> {
        match self.phase {
            Phase::Starting => {
                self.released = true;
                None
            }
            Phase::Recording => {
                self.phase = Phase::Transcribing;
                Some(Effect::Finish)
            }
            _ => None,
        }
    }

    /// The five-minute limit for `recording`.
    pub fn timeout(&mut self, recording: u64) -> Option<Effect> {
        (recording == self.recording)
            .then(|| self.complete())
            .flatten()
    }

    pub fn cancel(&mut self) -> Option<Effect> {
        self.cancelled = true;
        if self.phase == Phase::Recording {
            // Stay busy until this recording has relinquished the microphone.
            self.phase = Phase::Starting;
            return Some(Effect::Cancel);
        }
        None
    }

    /// The start work finished; `ok` means the microphone is now recording.
    pub fn started(&mut self, ok: bool) -> Option<Effect> {
        if self.phase != Phase::Starting {
            return None;
        }
        if !ok {
            // A rejected start never owns the recorder (chat may already be using it).
            self.phase = Phase::Idle;
            return None;
        }
        if self.cancelled {
            return Some(Effect::Cancel);
        }
        self.phase = Phase::Recording;
        self.recording += 1;
        if self.released {
            self.phase = Phase::Transcribing;
            return Some(Effect::Finish);
        }
        None
    }

    /// The microphone was released after `Effect::Cancel`.
    pub fn released(&mut self) {
        self.phase = Phase::Idle;
    }

    /// The finish work ended, inserted or not.
    pub fn finished(&mut self) {
        self.phase = Phase::Idle;
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;

    fn at(ms: u64) -> Instant {
        static BASE: std::sync::OnceLock<Instant> = std::sync::OnceLock::new();
        *BASE.get_or_init(Instant::now) + Duration::from_millis(ms)
    }

    #[test]
    fn hold_to_talk_records_until_release_and_finishes_once() {
        let mut controller = Controller::default();
        assert_eq!(controller.press(Mode::Hold, at(0)), Some(Effect::Start));
        assert_eq!(controller.press(Mode::Hold, at(10)), None);
        assert_eq!(controller.started(true), None);
        assert_eq!(controller.phase(), Phase::Recording);
        assert_eq!(controller.release(at(1000)), Some(Effect::Finish));
        assert_eq!(controller.phase(), Phase::Transcribing);
        assert_eq!(controller.release(at(1100)), None);
        controller.finished();
        assert_eq!(controller.phase(), Phase::Idle);
    }

    #[test]
    fn a_short_tap_of_a_hold_shortcut_is_discarded() {
        let mut controller = Controller::default();
        controller.press(Mode::Hold, at(0));
        controller.started(true);
        assert_eq!(controller.release(at(100)), Some(Effect::Discard));
        // The host cancels; the release that follows does nothing.
        assert_eq!(controller.cancel(), Some(Effect::Cancel));
        assert_eq!(controller.release(at(120)), None);
        controller.released();
        assert_eq!(controller.press(Mode::Hold, at(500)), Some(Effect::Start));
        assert_eq!(controller.release(at(500 + 249)), Some(Effect::Discard));
    }

    #[test]
    fn releasing_while_the_microphone_opens_finishes_as_soon_as_it_records() {
        let mut controller = Controller::default();
        controller.press(Mode::Hold, at(0));
        assert_eq!(controller.release(at(400)), None);
        assert_eq!(controller.started(true), Some(Effect::Finish));
        assert_eq!(controller.phase(), Phase::Transcribing);
    }

    #[test]
    fn hands_free_ignores_release_and_finishes_on_the_second_press() {
        let mut controller = Controller::default();
        controller.press(Mode::HandsFree, at(0));
        controller.started(true);
        assert_eq!(controller.release(at(50)), None);
        assert_eq!(controller.release(at(5000)), None);
        assert_eq!(
            controller.press(Mode::HandsFree, at(6000)),
            Some(Effect::Finish)
        );
        // Pressing while transcribing does nothing; the next dictation starts after it ends.
        assert_eq!(controller.press(Mode::HandsFree, at(6100)), None);
        controller.finished();
        assert_eq!(
            controller.press(Mode::HandsFree, at(7000)),
            Some(Effect::Start)
        );
    }

    #[test]
    fn separate_hands_free_keys_start_and_stop_and_a_hold_key_also_finishes() {
        let mut controller = Controller::default();
        assert_eq!(controller.stop(), None);
        assert_eq!(
            controller.begin(Mode::HandsFree, at(0)),
            Some(Effect::Start)
        );
        assert_eq!(controller.begin(Mode::HandsFree, at(10)), None);
        controller.started(true);
        assert_eq!(controller.mode(), Mode::HandsFree);
        // A hold shortcut pressed during hands-free dictation finishes it.
        assert_eq!(controller.press(Mode::Hold, at(3000)), Some(Effect::Finish));
        controller.finished();
        controller.begin(Mode::HandsFree, at(4000));
        controller.started(true);
        assert_eq!(controller.stop(), Some(Effect::Finish));
    }

    #[test]
    fn a_hands_free_stop_does_not_end_hold_to_talk() {
        let mut controller = Controller::default();
        controller.press(Mode::Hold, at(0));
        controller.started(true);
        assert_eq!(controller.stop(), None);
        assert_eq!(controller.phase(), Phase::Recording);
    }

    #[test]
    fn typing_right_after_a_modifier_only_shortcut_discards_the_dictation() {
        let mut controller = Controller::default();
        controller.press(Mode::HandsFree, at(0));
        assert_eq!(controller.interrupted(at(80)), Some(Effect::Discard));
        let mut controller = Controller::default();
        controller.press(Mode::Hold, at(0));
        controller.started(true);
        assert_eq!(controller.interrupted(at(2000)), None);
    }

    #[test]
    fn cancel_releases_the_microphone_before_returning_to_idle() {
        let mut controller = Controller::default();
        controller.press(Mode::Hold, at(0));
        controller.started(true);
        assert_eq!(controller.cancel(), Some(Effect::Cancel));
        assert_eq!(controller.phase(), Phase::Starting);
        assert_eq!(controller.press(Mode::Hold, at(10)), None);
        controller.released();
        assert_eq!(controller.phase(), Phase::Idle);
        assert_eq!(controller.press(Mode::Hold, at(20)), Some(Effect::Start));
        assert!(!controller.cancelled());
    }

    #[test]
    fn cancel_while_starting_releases_the_microphone_once_it_opens() {
        let mut controller = Controller::default();
        controller.press(Mode::HandsFree, at(0));
        assert_eq!(controller.cancel(), None);
        assert_eq!(controller.started(true), Some(Effect::Cancel));
        controller.released();
        assert_eq!(controller.phase(), Phase::Idle);
    }

    #[test]
    fn a_failed_start_returns_to_idle_without_owning_the_recorder() {
        let mut controller = Controller::default();
        controller.press(Mode::Hold, at(0));
        controller.release(at(1000));
        assert_eq!(controller.started(false), None);
        assert_eq!(controller.phase(), Phase::Idle);
    }

    #[test]
    fn only_the_current_recordings_time_limit_finishes_it() {
        let mut controller = Controller::default();
        controller.press(Mode::Hold, at(0));
        controller.started(true);
        let first = controller.recording();
        controller.release(at(1000));
        controller.finished();
        controller.press(Mode::Hold, at(2000));
        controller.started(true);
        assert_eq!(controller.timeout(first), None);
        assert_eq!(
            controller.timeout(controller.recording()),
            Some(Effect::Finish)
        );
    }
}
