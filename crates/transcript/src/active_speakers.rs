//! Unlocked fork: names for the call's remote voices from who the meeting app showed speaking.
//!
//! While a meeting records, the desktop app samples the meeting app's accessibility tree about
//! once a second and keeps a timeline of the participant names it showed as speaking (Teams'
//! "<Name>, Speaking" tiles and similar). After the final transcript and its diarization land,
//! each remote voice (a diarized speaker on the system-audio channel) is named by a vote over
//! all of its speech: the name that was lit while it spoke, when one name clearly leads. A voice
//! is named as a whole, never word by word, and a voice the votes do not settle stays
//! "Speaker N". Callers apply the result as automatic assignments, so manual corrections win.
//!
//! All times here are wall-clock epoch milliseconds: the timeline's samples, and transcript words
//! once their transcript's `started_at_ms` is added.

use std::collections::{BTreeMap, HashMap};

/// The system-audio channel, which carries every remote participant.
pub const REMOTE_CHANNEL: i32 = 1;
/// How long one sample's names are trusted when no later sample arrives.
const SAMPLE_HOLD_MS: i64 = 1_500;
/// How far an app's speaking indicator trails the voice.
const INDICATOR_LAG_MS: i64 = 500;
/// A voice is named only when one name holds this share of its votes...
const NAME_SHARE: f64 = 0.6;
/// A remote channel the diarizer left whole is named only this unanimously.
const UNDIARIZED_NAME_SHARE: f64 = 0.9;
/// ...with at least this much voted speech...
const MIN_VOTED_SPEECH_MS: f64 = 2_000.0;
/// ...and the votes cover at least this share of everything the voice said.
const MIN_VOTED_COVERAGE: f64 = 0.25;
/// A name lit for less than this over the whole call does not count as a participant who spoke.
const MIN_PARTICIPANT_LIT_MS: i64 = 1_500;
const MAX_RUNS: usize = 20_000;
const MAX_NAMES_PER_SAMPLE: usize = 8;
const MAX_NAME_CHARS: usize = 120;

/// Names the meeting app showed speaking over `[start_ms, end_ms)`.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct ActiveSpeakerRun {
    pub start_ms: i64,
    pub end_ms: i64,
    pub names: Vec<String>,
}

/// One recording's active-speaker timeline, compacted into runs of unchanged names.
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct ActiveSpeakerTimeline {
    #[serde(default)]
    pub version: u32,
    /// When sampling started (the recording's start, give or take a sample).
    #[serde(default)]
    pub started_at_ms: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub platform: Option<String>,
    /// Names that are the local user (their own lit tile, their configured name): never voted.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub excluded_names: Vec<String>,
    #[serde(default)]
    pub runs: Vec<ActiveSpeakerRun>,
}

/// One transcript word as the naming needs it, in epoch milliseconds.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ClusterWord {
    pub channel: i32,
    pub speaker_index: Option<i32>,
    pub start_ms: i64,
    pub end_ms: i64,
}

/// The name a remote voice got, with how much of its speech the votes covered.
#[derive(Debug, Clone, PartialEq)]
pub struct NamedCluster {
    pub speaker_index: Option<i32>,
    pub name: String,
    pub share: f64,
    pub voted_ms: f64,
}

/// A display name collapsed for comparison: whitespace and case do not tell people apart.
pub fn name_key(name: &str) -> String {
    name.split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_lowercase()
}

fn clean_name(name: &str) -> Option<String> {
    let name = name.split_whitespace().collect::<Vec<_>>().join(" ");
    (!name.is_empty() && name.chars().any(char::is_alphabetic))
        .then(|| name.chars().take(MAX_NAME_CHARS).collect())
}

impl ActiveSpeakerTimeline {
    pub const VERSION: u32 = 1;

    pub fn new(started_at_ms: i64) -> Self {
        Self {
            version: Self::VERSION,
            started_at_ms,
            platform: None,
            excluded_names: Vec::new(),
            runs: Vec::new(),
        }
    }

    /// One sample: the names shown speaking at `at_ms` (empty when nobody was). A sample older
    /// than the last one is dropped; the timeline only moves forward.
    /// Marks `name` as the local user's: it never names a remote voice.
    pub fn exclude(&mut self, name: &str) {
        if let Some(name) = clean_name(name)
            && self.excluded_names.len() < MAX_NAMES_PER_SAMPLE
            && !self
                .excluded_names
                .iter()
                .any(|known| name_key(known) == name_key(&name))
        {
            self.excluded_names.push(name);
        }
    }

    pub fn record(&mut self, at_ms: i64, names: &[String]) {
        let mut lit: Vec<String> = Vec::new();
        for name in names.iter().filter_map(|name| clean_name(name)) {
            if lit.len() < MAX_NAMES_PER_SAMPLE
                && !lit.iter().any(|seen| name_key(seen) == name_key(&name))
            {
                lit.push(name);
            }
        }
        lit.sort_by_key(|name| name_key(name));
        if let Some(last) = self.runs.last_mut() {
            if at_ms < last.start_ms {
                return;
            }
            let same = last.names.len() == lit.len()
                && last
                    .names
                    .iter()
                    .zip(&lit)
                    .all(|(a, b)| name_key(a) == name_key(b));
            if same && at_ms <= last.end_ms {
                last.end_ms = last.end_ms.max(at_ms + SAMPLE_HOLD_MS);
                return;
            }
            // Something else is shown now: the previous run ends here at the latest.
            last.end_ms = last.end_ms.min(at_ms).max(last.start_ms);
            if last.end_ms == last.start_ms {
                self.runs.pop();
            }
        }
        if lit.is_empty() || self.runs.len() >= MAX_RUNS {
            return;
        }
        self.runs.push(ActiveSpeakerRun {
            start_ms: at_ms,
            end_ms: at_ms + SAMPLE_HOLD_MS,
            names: lit,
        });
    }

    /// Stored runs the naming can rely on: ordered, non-empty and not overlapping.
    pub fn sanitized(mut self) -> Self {
        self.runs
            .retain(|run| run.end_ms > run.start_ms && !run.names.is_empty());
        self.runs.sort_by_key(|run| run.start_ms);
        let mut previous_end = i64::MIN;
        for run in &mut self.runs {
            run.start_ms = run.start_ms.max(previous_end);
            previous_end = run.end_ms.max(run.start_ms);
        }
        self.runs.retain(|run| run.end_ms > run.start_ms);
        self.runs.truncate(MAX_RUNS);
        self
    }

    /// The other people the app showed speaking for a meaningful time, without `excluded`.
    pub fn remote_names(&self, excluded: &[String]) -> Vec<String> {
        let excluded: Vec<String> = excluded.iter().map(|name| name_key(name)).collect();
        let mut lit: BTreeMap<String, (String, i64)> = BTreeMap::new();
        for run in &self.runs {
            for name in &run.names {
                let key = name_key(name);
                if excluded.contains(&key) {
                    continue;
                }
                let entry = lit.entry(key).or_insert_with(|| (name.clone(), 0));
                entry.1 += run.end_ms - run.start_ms;
            }
        }
        lit.into_values()
            .filter(|(_, ms)| *ms >= MIN_PARTICIPANT_LIT_MS)
            .map(|(name, _)| name)
            .collect()
    }
}

/// A run's span, shifted for the indicator's lag, and its names as `(key, display)` pairs.
type VotingRun = (i64, i64, Vec<(String, String)>);

/// Names each remote voice (channel 1, one entry per provider speaker index) whose speech one
/// shown-speaking name clearly leads. `excluded` names (the local user) never vote. Voices the
/// timeline does not settle are left out.
pub fn name_remote_clusters(
    words: &[ClusterWord],
    timeline: &ActiveSpeakerTimeline,
    excluded: &[String],
) -> Vec<NamedCluster> {
    let excluded: Vec<String> = excluded
        .iter()
        .chain(&timeline.excluded_names)
        .map(|name| name_key(name))
        .collect();
    let remote_names = timeline.remote_names(&excluded).len();
    // Shifted back by the indicator's lag, so a run lines up with the speech that lit it.
    let runs: Vec<VotingRun> = timeline
        .runs
        .iter()
        .filter_map(|run| {
            let names: Vec<(String, String)> = run
                .names
                .iter()
                .map(|name| (name_key(name), name.clone()))
                .filter(|(key, _)| !excluded.contains(key))
                .collect();
            (!names.is_empty() && run.end_ms > run.start_ms).then(|| {
                (
                    run.start_ms - INDICATOR_LAG_MS,
                    run.end_ms - INDICATOR_LAG_MS,
                    names,
                )
            })
        })
        .collect();

    #[derive(Default)]
    struct Tally {
        spoken_ms: f64,
        votes: BTreeMap<String, f64>,
        display: HashMap<String, String>,
    }
    let mut tallies: BTreeMap<Option<i32>, Tally> = BTreeMap::new();
    for word in words.iter().filter(|word| word.channel == REMOTE_CHANNEL) {
        let spoken = (word.end_ms - word.start_ms) as f64;
        if spoken <= 0.0 {
            continue;
        }
        let tally = tallies.entry(word.speaker_index).or_default();
        tally.spoken_ms += spoken;
        let first = runs.partition_point(|(_, end, _)| *end <= word.start_ms);
        for (start, end, names) in runs[first..]
            .iter()
            .take_while(|(start, _, _)| *start < word.end_ms)
        {
            let overlap = (word.end_ms.min(*end) - word.start_ms.max(*start)) as f64;
            if overlap <= 0.0 {
                continue;
            }
            // Two lit at once share the vote.
            let each = overlap / names.len() as f64;
            for (key, name) in names {
                *tally.votes.entry(key.clone()).or_default() += each;
                tally
                    .display
                    .entry(key.clone())
                    .or_insert_with(|| name.clone());
            }
        }
    }

    tallies
        .into_iter()
        .filter_map(|(speaker_index, tally)| {
            let total: f64 = tally.votes.values().sum();
            let (key, leader) = tally
                .votes
                .iter()
                .max_by(|a, b| a.1.total_cmp(b.1))
                .map(|(key, ms)| (key.clone(), *ms))?;
            // An undiarized remote channel can hold several people: it is one person's only
            // when the app never showed anyone else speaking and that person holds its votes.
            let single_voice_ok = speaker_index.is_some()
                || (remote_names == 1 && leader >= UNDIARIZED_NAME_SHARE * total);
            let clear = single_voice_ok
                && total >= MIN_VOTED_SPEECH_MS
                && total >= MIN_VOTED_COVERAGE * tally.spoken_ms
                && leader >= NAME_SHARE * total;
            clear.then(|| NamedCluster {
                speaker_index,
                name: tally.display.get(&key).cloned().unwrap_or(key),
                share: leader / total,
                voted_ms: total,
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    const T0: i64 = 1_800_000_000_000;

    fn names(list: &[&str]) -> Vec<String> {
        list.iter().map(|name| name.to_string()).collect()
    }

    /// One sample per second from `from_s` (inclusive) to `to_s` (exclusive).
    fn speak(timeline: &mut ActiveSpeakerTimeline, from_s: i64, to_s: i64, lit: &[&str]) {
        for second in from_s..to_s {
            timeline.record(T0 + second * 1_000, &names(lit));
        }
    }

    fn word(speaker: Option<i32>, from_s: f64, to_s: f64) -> ClusterWord {
        ClusterWord {
            channel: REMOTE_CHANNEL,
            speaker_index: speaker,
            start_ms: T0 + (from_s * 1_000.0) as i64,
            end_ms: T0 + (to_s * 1_000.0) as i64,
        }
    }

    /// Words of `speaker` filling `[from_s, to_s)` in half-second pieces.
    fn talk(words: &mut Vec<ClusterWord>, speaker: i32, from_s: i64, to_s: i64) {
        let mut at = from_s as f64;
        while at < to_s as f64 {
            words.push(word(Some(speaker), at, at + 0.4));
            at += 0.5;
        }
    }

    #[test]
    fn samples_compact_into_runs_and_end_when_the_indicator_changes() {
        let mut timeline = ActiveSpeakerTimeline::new(T0);
        speak(&mut timeline, 0, 5, &["Ana Souza"]);
        speak(&mut timeline, 5, 7, &[]);
        speak(&mut timeline, 7, 9, &["Bruno", "ana  souza"]);
        assert_eq!(timeline.runs.len(), 2);
        assert_eq!(timeline.runs[0].start_ms, T0);
        assert_eq!(timeline.runs[0].end_ms, T0 + 5_000);
        assert_eq!(timeline.runs[1].names, names(&["ana souza", "Bruno"]));
        // An older sample never rewrites the timeline.
        timeline.record(T0, &names(&["Late"]));
        assert_eq!(timeline.runs.len(), 2);
    }

    #[test]
    fn a_missed_sample_does_not_stretch_a_run_forever() {
        let mut timeline = ActiveSpeakerTimeline::new(T0);
        timeline.record(T0, &names(&["Ana"]));
        timeline.record(T0 + 10_000, &names(&["Ana"]));
        assert_eq!(timeline.runs.len(), 2);
        assert_eq!(timeline.runs[0].end_ms, T0 + SAMPLE_HOLD_MS);
    }

    #[test]
    fn each_remote_voice_takes_the_name_lit_over_most_of_its_speech() {
        let mut timeline = ActiveSpeakerTimeline::new(T0);
        speak(&mut timeline, 0, 20, &["Ana Souza"]);
        speak(&mut timeline, 20, 40, &["Bruno Lima"]);
        speak(&mut timeline, 40, 50, &["Ana Souza"]);
        let mut words = Vec::new();
        talk(&mut words, 0, 0, 20);
        talk(&mut words, 1, 20, 40);
        talk(&mut words, 0, 40, 50);
        let mut named = name_remote_clusters(&words, &timeline, &[]);
        named.sort_by_key(|cluster| cluster.speaker_index);
        assert_eq!(named.len(), 2);
        assert_eq!(
            (named[0].speaker_index, named[0].name.as_str()),
            (Some(0), "Ana Souza")
        );
        assert_eq!(
            (named[1].speaker_index, named[1].name.as_str()),
            (Some(1), "Bruno Lima")
        );
        assert!(named.iter().all(|cluster| cluster.share > 0.9));
    }

    #[test]
    fn a_voice_without_a_clear_majority_stays_unnamed() {
        let mut timeline = ActiveSpeakerTimeline::new(T0);
        speak(&mut timeline, 0, 10, &["Ana"]);
        speak(&mut timeline, 10, 20, &["Bruno"]);
        let mut words = Vec::new();
        talk(&mut words, 3, 0, 20);
        assert!(name_remote_clusters(&words, &timeline, &[]).is_empty());
    }

    #[test]
    fn too_little_overlap_names_nobody() {
        let mut timeline = ActiveSpeakerTimeline::new(T0);
        speak(&mut timeline, 0, 1, &["Ana"]);
        let mut words = Vec::new();
        talk(&mut words, 0, 0, 30);
        // One lit second over thirty spoken: below both the minimum and the coverage.
        assert!(name_remote_clusters(&words, &timeline, &[]).is_empty());
    }

    #[test]
    fn the_local_user_and_the_microphone_channel_never_vote() {
        let mut timeline = ActiveSpeakerTimeline::new(T0);
        speak(&mut timeline, 0, 20, &["Alex Rivera"]);
        let mut words = Vec::new();
        talk(&mut words, 0, 0, 20);
        let excluded = names(&["alex  rivera"]);
        assert!(name_remote_clusters(&words, &timeline, &excluded).is_empty());

        let mut timeline = ActiveSpeakerTimeline::new(T0);
        speak(&mut timeline, 0, 20, &["Ana"]);
        let mic: Vec<ClusterWord> = (0..20)
            .map(|second| ClusterWord {
                channel: 0,
                speaker_index: None,
                start_ms: T0 + second * 1_000,
                end_ms: T0 + second * 1_000 + 900,
            })
            .collect();
        assert!(name_remote_clusters(&mic, &timeline, &[]).is_empty());
    }

    #[test]
    fn an_undiarized_remote_channel_is_one_voice() {
        let mut timeline = ActiveSpeakerTimeline::new(T0);
        speak(&mut timeline, 0, 30, &["Ana"]);
        let words: Vec<ClusterWord> = (0..30)
            .map(|second| word(None, second as f64, second as f64 + 0.8))
            .collect();
        let named = name_remote_clusters(&words, &timeline, &[]);
        assert_eq!(named.len(), 1);
        assert_eq!(named[0].speaker_index, None);
        assert_eq!(named[0].name, "Ana");
    }

    #[test]
    fn an_undiarized_channel_in_a_group_call_stays_unnamed() {
        let mut timeline = ActiveSpeakerTimeline::new(T0);
        speak(&mut timeline, 0, 25, &["Ana"]);
        speak(&mut timeline, 25, 30, &["Bruno"]);
        let words: Vec<ClusterWord> = (0..30)
            .map(|second| word(None, second as f64, second as f64 + 0.8))
            .collect();
        assert!(name_remote_clusters(&words, &timeline, &[]).is_empty());
    }

    #[test]
    fn names_the_timeline_marks_as_the_user_never_vote() {
        let mut timeline = ActiveSpeakerTimeline::new(T0);
        timeline.exclude("Alex");
        speak(&mut timeline, 0, 20, &["Alex"]);
        let mut words = Vec::new();
        talk(&mut words, 0, 0, 20);
        assert!(name_remote_clusters(&words, &timeline, &[]).is_empty());
    }

    #[test]
    fn two_names_lit_together_split_their_vote() {
        let mut timeline = ActiveSpeakerTimeline::new(T0);
        speak(&mut timeline, 0, 10, &["Ana", "Bruno"]);
        speak(&mut timeline, 10, 30, &["Ana"]);
        let mut words = Vec::new();
        talk(&mut words, 0, 0, 30);
        let named = name_remote_clusters(&words, &timeline, &[]);
        assert_eq!(named.len(), 1);
        assert_eq!(named[0].name, "Ana");
    }

    #[test]
    fn remote_names_need_meaningful_lit_time_and_skip_the_user() {
        let mut timeline = ActiveSpeakerTimeline::new(T0);
        speak(&mut timeline, 0, 5, &["Ana"]);
        speak(&mut timeline, 5, 10, &["Alex"]);
        timeline.record(T0 + 10_000, &names(&["Flicker"]));
        timeline.record(T0 + 10_200, &[]);
        assert_eq!(timeline.remote_names(&names(&["alex"])), names(&["Ana"]));
    }

    #[test]
    fn stored_timelines_round_trip_and_bad_runs_are_dropped() {
        let mut timeline = ActiveSpeakerTimeline::new(T0);
        speak(&mut timeline, 0, 3, &["Ana"]);
        let stored = serde_json::to_value(&timeline).unwrap();
        let parsed: ActiveSpeakerTimeline = serde_json::from_value(stored).unwrap();
        assert_eq!(parsed, timeline);
        let messy = ActiveSpeakerTimeline {
            runs: vec![
                ActiveSpeakerRun {
                    start_ms: 5,
                    end_ms: 9,
                    names: names(&["B"]),
                },
                ActiveSpeakerRun {
                    start_ms: 0,
                    end_ms: 6,
                    names: names(&["A"]),
                },
                ActiveSpeakerRun {
                    start_ms: 7,
                    end_ms: 7,
                    names: names(&["C"]),
                },
                ActiveSpeakerRun {
                    start_ms: 9,
                    end_ms: 12,
                    names: vec![],
                },
            ],
            ..ActiveSpeakerTimeline::new(0)
        }
        .sanitized();
        assert_eq!(
            messy.runs,
            vec![
                ActiveSpeakerRun {
                    start_ms: 0,
                    end_ms: 6,
                    names: names(&["A"])
                },
                ActiveSpeakerRun {
                    start_ms: 6,
                    end_ms: 9,
                    names: names(&["B"])
                },
            ]
        );
    }
}
