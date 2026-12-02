//! Unlocked fork: when to read who Teams shows speaking from its window.
//!
//! Accessibility comes first (`MeetingApps::active_speakers`); when it names nobody, the Teams
//! call window is captured and the outlined tiles' names read (`MeetingApps::teams_screen_speakers`).
//! A capture is only worth it when someone remote starts talking, so [`ScreenSpeakerTrigger`]
//! watches the system-audio level the recorder already reports (`CaptureService::speaker_level`)
//! and asks for one capture shortly after each remote talk-turn starts (Teams' outline lags the
//! voice a little), at most once a second. Once captures keep showing only voices already known
//! well, it backs off to one capture per 15 s of remote speech; a name it has not seen puts it
//! back on every turn. Nothing here touches the screen; it only decides when.

use std::{
    collections::{HashMap, VecDeque},
    time::{Duration, Instant},
};

/// How often the meeting loop feeds the level in.
pub const POLL_INTERVAL: Duration = Duration::from_millis(100);
/// Level (0–1000 over -60–0 dBFS) above which the remote channel counts as speech (≈ -45 dBFS)…
const SPEECH_LEVEL: u16 = 250;
/// …and below which it counts as quiet again (≈ -51 dBFS).
const QUIET_LEVEL: u16 = 150;
/// Quiet this long ends a talk-turn; shorter gaps are pauses inside one.
const TURN_GAP: Duration = Duration::from_millis(600);
/// Teams lights the tile a moment after the voice starts.
const ONSET_DELAY: Duration = Duration::from_millis(400);
const MIN_CAPTURE_GAP: Duration = Duration::from_secs(1);
/// Backing off is only considered after this much of the recording.
const WARM_UP: Duration = Duration::from_secs(120);
/// Turn captures in a row that must add nothing new before backing off.
const SETTLED_CAPTURES: usize = 8;
/// Times a name must have been seen lit alone to count as known.
const KNOWN_SIGHTINGS: u32 = 3;
/// Captures while backed off, and refreshes during one long turn, come per this much speech.
const SPEECH_PER_CAPTURE: Duration = Duration::from_secs(15);
/// Accessibility naming someone this recently makes captures unnecessary.
const ACCESSIBILITY_GRACE: Duration = Duration::from_secs(30);

/// What one capture added.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Outcome {
    /// Only names already seen lit alone often enough.
    Known,
    /// No lit tile, or nothing readable on it.
    Empty,
    /// A name not yet known well.
    New,
}

#[derive(Debug)]
pub struct ScreenSpeakerTrigger {
    started: Instant,
    last_tick: Option<Instant>,
    /// The remote channel is in a talk-turn.
    speaking: bool,
    quiet_since: Option<Instant>,
    /// A capture is due once this instant is `ONSET_DELAY` old.
    pending: Option<Instant>,
    last_capture: Option<Instant>,
    /// Remote speech since the last capture.
    speech_since_capture: Duration,
    backed_off: bool,
    recent: VecDeque<Outcome>,
    /// Times each name was the only lit tile.
    sightings: HashMap<String, u32>,
    /// Who the last capture showed, while the turn it was taken in lasts.
    current: Vec<String>,
    accessibility_named_at: Option<Instant>,
}

impl ScreenSpeakerTrigger {
    pub fn new(now: Instant) -> Self {
        Self {
            started: now,
            last_tick: None,
            speaking: false,
            quiet_since: None,
            pending: None,
            last_capture: None,
            speech_since_capture: Duration::ZERO,
            backed_off: false,
            recent: VecDeque::new(),
            sightings: HashMap::new(),
            current: Vec::new(),
            accessibility_named_at: None,
        }
    }

    /// Accessibility showed someone speaking: it works, so captures can wait.
    pub fn accessibility_named(&mut self, now: Instant) {
        self.accessibility_named_at = Some(now);
        self.pending = None;
    }

    /// Feeds the remote channel's level; true when the window should be captured now.
    pub fn tick(&mut self, now: Instant, speaker_level: u16) -> bool {
        let elapsed = self
            .last_tick
            .map_or(Duration::ZERO, |last| now.saturating_duration_since(last));
        self.last_tick = Some(now);
        if speaker_level >= SPEECH_LEVEL {
            self.quiet_since = None;
            if !self.speaking {
                self.speaking = true;
                if !self.backed_off {
                    self.pending = Some(now);
                }
            }
        } else if self.speaking && speaker_level < QUIET_LEVEL {
            let quiet_since = *self.quiet_since.get_or_insert(now);
            if now.saturating_duration_since(quiet_since) >= TURN_GAP {
                self.speaking = false;
                self.quiet_since = None;
                self.pending = None;
                self.current.clear();
            }
        }
        if self.speaking {
            self.speech_since_capture += elapsed;
            if self.speech_since_capture >= SPEECH_PER_CAPTURE && self.pending.is_none() {
                // Already well into speech: no need to wait for the outline.
                self.pending = Some(now.checked_sub(ONSET_DELAY).unwrap_or(now));
            }
        }
        if self
            .accessibility_named_at
            .is_some_and(|at| now.saturating_duration_since(at) < ACCESSIBILITY_GRACE)
        {
            self.pending = None;
            return false;
        }
        let due = self.speaking
            && self.quiet_since.is_none()
            && self
                .pending
                .is_some_and(|onset| now.saturating_duration_since(onset) >= ONSET_DELAY)
            && self
                .last_capture
                .is_none_or(|last| now.saturating_duration_since(last) >= MIN_CAPTURE_GAP);
        if due {
            self.pending = None;
            self.last_capture = Some(now);
            self.speech_since_capture = Duration::ZERO;
        }
        due
    }

    /// What the capture `tick` asked for showed.
    pub fn observed(&mut self, now: Instant, names: &[String]) {
        let outcome = if names.is_empty() {
            Outcome::Empty
        } else if names.iter().all(|name| {
            self.sightings
                .get(name)
                .is_some_and(|count| *count >= KNOWN_SIGHTINGS)
        }) {
            Outcome::Known
        } else {
            Outcome::New
        };
        if let [name] = names {
            *self.sightings.entry(name.clone()).or_default() += 1;
        }
        self.current = if self.speaking {
            names.to_vec()
        } else {
            Vec::new()
        };
        if outcome == Outcome::New {
            self.backed_off = false;
            self.recent.clear();
            return;
        }
        if self.backed_off {
            return;
        }
        self.recent.push_back(outcome);
        while self.recent.len() > SETTLED_CAPTURES {
            self.recent.pop_front();
        }
        if self.recent.len() == SETTLED_CAPTURES
            && now.saturating_duration_since(self.started) >= WARM_UP
        {
            self.backed_off = true;
            self.recent.clear();
        }
    }

    /// Who Teams showed speaking in the current remote talk-turn, if a capture saw anyone.
    pub fn current_names(&self) -> &[String] {
        &self.current
    }

    pub fn backed_off(&self) -> bool {
        self.backed_off
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MS: Duration = Duration::from_millis(1);

    /// Feeds `level` every 100 ms for `duration`; returns the instants a capture was asked for.
    fn feed(
        trigger: &mut ScreenSpeakerTrigger,
        now: &mut Instant,
        level: u16,
        duration: Duration,
    ) -> Vec<Instant> {
        let mut captures = Vec::new();
        let end = *now + duration;
        while *now < end {
            *now += POLL_INTERVAL;
            if trigger.tick(*now, level) {
                captures.push(*now);
            }
        }
        captures
    }

    fn names(list: &[&str]) -> Vec<String> {
        list.iter().map(|name| (*name).to_owned()).collect()
    }

    #[test]
    fn a_remote_turn_asks_for_one_capture_after_the_outline_settles() {
        let start = Instant::now();
        let mut now = start;
        let mut trigger = ScreenSpeakerTrigger::new(start);
        assert!(feed(&mut trigger, &mut now, 0, 2000 * MS).is_empty());
        let onset = now + POLL_INTERVAL;
        let captures = feed(&mut trigger, &mut now, 600, 3000 * MS);
        assert_eq!(captures.len(), 1);
        let delay = captures[0] - onset;
        assert!(delay >= ONSET_DELAY && delay <= 500 * MS, "{delay:?}");
    }

    #[test]
    fn short_pauses_stay_in_one_turn_and_captures_are_a_second_apart() {
        let start = Instant::now();
        let mut now = start;
        let mut trigger = ScreenSpeakerTrigger::new(start);
        let mut captures = feed(&mut trigger, &mut now, 600, 1000 * MS);
        // A 300 ms breath is not a new turn.
        captures.extend(feed(&mut trigger, &mut now, 0, 300 * MS));
        captures.extend(feed(&mut trigger, &mut now, 600, 1000 * MS));
        assert_eq!(captures.len(), 1);
        // A real gap, then a quick new turn: allowed, but not within a second of the last.
        captures.extend(feed(&mut trigger, &mut now, 0, 700 * MS));
        captures.extend(feed(&mut trigger, &mut now, 600, 1000 * MS));
        assert_eq!(captures.len(), 2);
        assert!(captures[1] - captures[0] >= MIN_CAPTURE_GAP);
    }

    #[test]
    fn a_turn_too_short_to_light_a_tile_is_not_captured() {
        let start = Instant::now();
        let mut now = start;
        let mut trigger = ScreenSpeakerTrigger::new(start);
        assert!(feed(&mut trigger, &mut now, 600, 200 * MS).is_empty());
        assert!(feed(&mut trigger, &mut now, 0, 2000 * MS).is_empty());
    }

    #[test]
    fn names_hold_for_the_turn_they_were_seen_in() {
        let start = Instant::now();
        let mut now = start;
        let mut trigger = ScreenSpeakerTrigger::new(start);
        assert_eq!(feed(&mut trigger, &mut now, 600, 600 * MS).len(), 1);
        trigger.observed(now, &names(&["Juliana Villa Bedoya"]));
        feed(&mut trigger, &mut now, 600, 2000 * MS);
        assert_eq!(trigger.current_names(), names(&["Juliana Villa Bedoya"]));
        feed(&mut trigger, &mut now, 0, 1000 * MS);
        assert!(trigger.current_names().is_empty());
    }

    #[test]
    fn accessibility_naming_someone_suspends_captures() {
        let start = Instant::now();
        let mut now = start;
        let mut trigger = ScreenSpeakerTrigger::new(start);
        trigger.accessibility_named(now);
        assert!(feed(&mut trigger, &mut now, 600, 2000 * MS).is_empty());
        feed(&mut trigger, &mut now, 0, ACCESSIBILITY_GRACE);
        assert_eq!(feed(&mut trigger, &mut now, 600, 1000 * MS).len(), 1);
    }

    /// One turn of `level` speech for `turn`, a capture showing `shown`, then a gap.
    fn turn(
        trigger: &mut ScreenSpeakerTrigger,
        now: &mut Instant,
        turn_length: Duration,
        shown: &[&str],
    ) -> usize {
        let captures = feed(trigger, now, 600, turn_length);
        for _ in &captures {
            trigger.observed(*now, &names(shown));
        }
        feed(trigger, now, 0, 1000 * MS);
        captures.len()
    }

    #[test]
    fn known_voices_back_off_to_one_capture_per_15_seconds_of_speech() {
        let start = Instant::now();
        let mut now = start;
        let mut trigger = ScreenSpeakerTrigger::new(start);
        // Before the warm-up ends every turn is captured, however familiar.
        let mut index = 0;
        while !trigger.backed_off() {
            let who = if index % 2 == 0 { "Ana" } else { "Bruno" };
            assert_eq!(turn(&mut trigger, &mut now, 2000 * MS, &[who]), 1);
            index += 1;
            assert!(index < 100);
        }
        assert!(now - start >= WARM_UP);
        // Backed off: short turns are not captured until 15 s of speech add up.
        let mut captured = 0;
        for _ in 0..10 {
            captured += turn(&mut trigger, &mut now, 2000 * MS, &["Ana"]);
        }
        assert_eq!(captured, 1);
    }

    #[test]
    fn a_new_name_returns_to_capturing_every_turn() {
        let start = Instant::now();
        let mut now = start;
        let mut trigger = ScreenSpeakerTrigger::new(start);
        for _ in 0..45 {
            turn(&mut trigger, &mut now, 2000 * MS, &["Ana"]);
        }
        assert!(trigger.backed_off());
        // The 15 s capture shows someone new.
        feed(
            &mut trigger,
            &mut now,
            600,
            SPEECH_PER_CAPTURE + POLL_INTERVAL,
        );
        trigger.observed(now, &names(&["Carla"]));
        assert!(!trigger.backed_off());
        feed(&mut trigger, &mut now, 0, 1000 * MS);
        assert_eq!(turn(&mut trigger, &mut now, 2000 * MS, &["Carla"]), 1);
    }

    #[test]
    fn names_seen_only_together_keep_capturing() {
        let start = Instant::now();
        let mut now = start;
        let mut trigger = ScreenSpeakerTrigger::new(start);
        for _ in 0..45 {
            turn(&mut trigger, &mut now, 2000 * MS, &["Ana", "Bruno"]);
        }
        assert!(!trigger.backed_off());
    }

    #[test]
    fn nothing_readable_backs_off_too() {
        let start = Instant::now();
        let mut now = start;
        let mut trigger = ScreenSpeakerTrigger::new(start);
        for _ in 0..45 {
            turn(&mut trigger, &mut now, 2000 * MS, &[]);
        }
        assert!(trigger.backed_off());
    }
}
