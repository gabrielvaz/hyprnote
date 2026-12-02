//! Unlocked fork: names and regroups the remote voices of a two-channel call by voice.
//!
//! Diarization alone only says "Speaker 1, Speaker 2": it can split one person in two or fold
//! two people into one, and it never knows who anyone is. The meeting app knows names (who was
//! shown speaking, sampled about once a second) and the user's contacts may carry voiceprints
//! from earlier meetings. This pass turns both into speaker embeddings and assigns every remote
//! turn to the nearest known voice:
//!
//! 1. Clean audio per name: spans where exactly one remote name was lit and the remote channel
//!    had speech, trimmed at both ends for the indicator's lag. Each is embedded with the
//!    on-device WeSpeaker model the voiceprint store and the local diarizer already use, and the
//!    embeddings of one name are averaged into this meeting's voiceprint for that person.
//! 2. Every diarized speaker gets the voiceprint its speech is closest to, when the match is
//!    clear; then each longer turn whose own embedding clearly prefers another person moves to
//!    that person. Two speakers that are one person end up as one; a speaker that was two
//!    people is split.
//! 3. Speakers no meeting voiceprint claims are compared with the voiceprints stored on
//!    contacts, the note's participants first, with stricter thresholds.
//!
//! Everything stays on device. The outcome rides in the response metadata under
//! [`IDENTIFICATION_METADATA_KEY`] for the app to apply and remove before anything is saved.

use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;
use std::time::Instant;

use owhisper_interface::batch;

use super::diarize::{
    ChannelAudio, DIARIZATION_PROGRESS_START, Heartbeat, MixedAudioSource, SAMPLE_RATE,
};
use super::simple::resample_audio_to_channel_files_until;
use super::{BatchParams, BatchRunOutput};
use crate::BatchRuntime;

/// Response metadata key carrying a [`SpeakerIdentification`].
pub const IDENTIFICATION_METADATA_KEY: &str = "speaker_identification";
/// The embedding model behind every voiceprint this pass reads or produces; stored voiceprints
/// from another model must not be compared with these.
pub const VOICEPRINT_MODEL: &str = "wespeaker-resnet34-onnx";
/// The system-audio channel of a two-channel capture: every remote participant.
const REMOTE_CHANNEL: usize = 1;

/// Trimmed from both ends of a single-name run: the app's speaking indicator lags the voice.
pub(super) const EDGE_TRIM_MS: i64 = 300;
/// Shortest clean span worth embedding for a voiceprint.
pub(super) const MIN_CLEAN_MS: i64 = 1_500;
/// Longer spans and turns are embedded in pieces of at most this length.
pub(super) const MAX_PIECE_MS: i64 = 10_000;
/// A meeting voiceprint needs this many clean spans...
pub(super) const MIN_VOICEPRINT_SPANS: usize = 2;
/// ...or this much clean speech in total.
pub(super) const MIN_VOICEPRINT_MS: i64 = 4_000;
/// Clean spans embedded per name, longest first; more add cost, not accuracy.
pub(super) const MAX_SPANS_PER_NAME: usize = 24;
/// A clean span this far from the average of its name's other spans is a mislabel (the app lit the wrong tile).
pub(super) const OUTLIER_MAX_SIMILARITY: f32 = 0.3;
/// Words closer than this belong to one stretch of speech.
pub(super) const SPEECH_GAP_MS: i64 = 300;
/// Words of one speaker closer than this belong to one turn.
pub(super) const TURN_GAP_MS: i64 = 1_000;
/// Shortest turn piece that gets an embedding of its own.
pub(super) const MIN_EMBED_MS: i64 = 1_000;

/// Cosine similarity a speaker needs to this meeting's voiceprint of a person. The meeting's
/// own voiceprints come from the same call, line and codec, so they are trusted at a lower bar
/// than stored ones: WeSpeaker scores one voice ~0.6-0.85 and different voices ~0.0-0.4.
pub(super) const TIMELINE_MIN_SIMILARITY: f32 = 0.5;
/// Cosine similarity a speaker needs to a stored voiceprint of one of the note's participants.
pub(super) const PARTICIPANT_MIN_SIMILARITY: f32 = 0.6;
/// Cosine similarity a speaker needs to a stored voiceprint of any other contact.
pub(super) const CONTACT_MIN_SIMILARITY: f32 = 0.68;
/// The best meeting voiceprint must beat the runner-up by this much.
pub(super) const TIMELINE_MIN_MARGIN: f32 = 0.05;
/// The best stored voiceprint must beat the runner-up by this much.
pub(super) const STORED_MIN_MARGIN: f32 = 0.08;
/// A turn moves to another person only when it is at least this long...
pub(super) const REFINE_MIN_MS: i64 = 2_000;
/// ...and that person's voiceprint beats its current one by this much.
pub(super) const REFINE_MARGIN: f32 = 0.15;

/// What the app knows about who is speaking, sent with the batch and never to a provider.
#[derive(Debug, Clone, Default, PartialEq, serde::Serialize, serde::Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
pub struct SpeakerIdentificationHints {
    /// Remote names the meeting app showed speaking, in ms from the start of the recording.
    #[serde(default)]
    pub timeline: Vec<ShownSpeakers>,
    /// Voiceprints stored on contacts, to name voices the timeline cannot.
    #[serde(default)]
    pub voiceprints: Vec<StoredVoiceprint>,
}

impl SpeakerIdentificationHints {
    pub fn is_empty(&self) -> bool {
        self.voiceprints.is_empty() && !self.timeline.iter().any(|run| run.names.len() == 1)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
pub struct ShownSpeakers {
    pub start_ms: i64,
    pub end_ms: i64,
    pub names: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
pub struct StoredVoiceprint {
    pub human_id: String,
    pub name: String,
    pub embedding: Vec<f32>,
    /// One of the note's participants: matched first and at a lower bar.
    #[serde(default)]
    pub participant: bool,
}

/// The outcome: who the remote channel's (renumbered) speakers are, and the voiceprints this
/// meeting yielded for the people it identified.
#[derive(Debug, Clone, Default, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct SpeakerIdentification {
    pub channel: usize,
    pub speakers: Vec<IdentifiedSpeaker>,
    #[serde(default)]
    pub voiceprints: Vec<MeetingVoiceprint>,
}

impl SpeakerIdentification {
    /// Removes the outcome from a response's metadata: its voiceprints must not be saved with
    /// the transcript.
    pub fn take_from(response: &mut batch::Response) -> Option<Self> {
        let value = response
            .metadata
            .as_object_mut()?
            .remove(IDENTIFICATION_METADATA_KEY)?;
        serde_json::from_value(value).ok()
    }
}

#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct IdentifiedSpeaker {
    pub speaker_index: usize,
    /// The display name the meeting app showed, for a timeline match.
    #[serde(default)]
    pub name: Option<String>,
    /// The contact, for a stored-voiceprint match.
    #[serde(default)]
    pub human_id: Option<String>,
    pub similarity: f32,
    pub source: IdentificationSource,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum IdentificationSource {
    /// This meeting's voiceprint, built from the timeline.
    TimelineVoiceprint,
    /// A voiceprint stored on a contact.
    StoredVoiceprint,
}

/// One person's voiceprint from this meeting's clean audio.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct MeetingVoiceprint {
    pub name: String,
    pub embedding: Vec<f32>,
    pub seconds: f32,
    pub spans: usize,
}

/// A display name collapsed for comparison (as `anlg_transcript::active_speakers::name_key`).
pub(super) fn name_key(name: &str) -> String {
    name.split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_lowercase()
}

pub(super) fn unit(vector: &[f32]) -> Option<Vec<f32>> {
    let norm = vector
        .iter()
        .map(|value| f64::from(*value).powi(2))
        .sum::<f64>()
        .sqrt();
    (norm > 1e-9 && vector.iter().all(|value| value.is_finite())).then(|| {
        vector
            .iter()
            .map(|value| (f64::from(*value) / norm) as f32)
            .collect()
    })
}

fn similarity(left: &[f32], right: &[f32]) -> f32 {
    if left.len() != right.len() {
        return -1.0;
    }
    left.iter().zip(right).map(|(a, b)| a * b).sum()
}

/// Duration-weighted mean of unit embeddings, as a unit vector.
fn weighted_centroid<'a>(items: impl IntoIterator<Item = (&'a [f32], i64)>) -> Option<Vec<f32>> {
    let mut sum: Vec<f32> = Vec::new();
    for (embedding, ms) in items {
        let Some(embedding) = unit(embedding) else {
            continue;
        };
        if sum.is_empty() {
            sum.resize(embedding.len(), 0.0);
        } else if sum.len() != embedding.len() {
            continue;
        }
        let weight = ms.max(1) as f32 / 1000.0;
        for (acc, value) in sum.iter_mut().zip(&embedding) {
            *acc += value * weight;
        }
    }
    unit(&sum)
}

/// One remote word as this pass needs it, in ms from the start of the recording.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct WordSpan {
    pub(super) start_ms: i64,
    pub(super) end_ms: i64,
    pub(super) speaker: Option<usize>,
}

/// Stretches of remote speech: word spans merged across short gaps.
pub(super) fn speech_spans(words: &[WordSpan]) -> Vec<(i64, i64)> {
    let mut spans: Vec<(i64, i64)> = words
        .iter()
        .filter(|word| word.end_ms > word.start_ms)
        .map(|word| (word.start_ms, word.end_ms))
        .collect();
    spans.sort_unstable();
    let mut merged: Vec<(i64, i64)> = Vec::new();
    for (start, end) in spans {
        match merged.last_mut() {
            Some(last) if start - last.1 <= SPEECH_GAP_MS => last.1 = last.1.max(end),
            _ => merged.push((start, end)),
        }
    }
    merged
}

/// Splits `[start, end)` into near-equal pieces of at most [`MAX_PIECE_MS`].
fn pieces_of(start: i64, end: i64) -> Vec<(i64, i64)> {
    let length = end - start;
    if length <= 0 {
        return Vec::new();
    }
    let count = (length + MAX_PIECE_MS - 1) / MAX_PIECE_MS;
    let size = (length + count - 1) / count;
    (0..count)
        .map(|index| (start + index * size, (start + (index + 1) * size).min(end)))
        .filter(|(start, end)| end > start)
        .collect()
}

/// Clean spans per name (keyed by [`name_key`], with the first display name seen): where the
/// app lit exactly one remote name and the remote channel had speech, trimmed for the
/// indicator's lag, at least [`MIN_CLEAN_MS`] long. Longest first, at most
/// [`MAX_SPANS_PER_NAME`] per name.
pub(super) fn clean_spans(
    timeline: &[ShownSpeakers],
    speech: &[(i64, i64)],
) -> BTreeMap<String, (String, Vec<(i64, i64)>)> {
    let mut spans: BTreeMap<String, (String, Vec<(i64, i64)>)> = BTreeMap::new();
    for run in timeline {
        let [name] = run.names.as_slice() else {
            continue;
        };
        let key = name_key(name);
        if key.is_empty() {
            continue;
        }
        let start = run.start_ms + EDGE_TRIM_MS;
        let end = run.end_ms - EDGE_TRIM_MS;
        if end - start < MIN_CLEAN_MS {
            continue;
        }
        for &(speech_start, speech_end) in speech {
            let (from, to) = (start.max(speech_start), end.min(speech_end));
            if to - from < MIN_CLEAN_MS {
                continue;
            }
            let entry = spans
                .entry(key.clone())
                .or_insert_with(|| (name.trim().to_owned(), Vec::new()));
            entry.1.extend(
                pieces_of(from, to)
                    .into_iter()
                    .filter(|(from, to)| to - from >= MIN_CLEAN_MS),
            );
        }
    }
    for (_, list) in spans.values_mut() {
        list.sort_by_key(|(start, end)| (std::cmp::Reverse(end - start), *start));
        list.truncate(MAX_SPANS_PER_NAME);
    }
    spans
}

/// One person's voiceprint from embedded clean spans `(embedding, duration_ms)`, or `None` when
/// there is too little clean audio. Spans far from the rest (a tile lit for the wrong person)
/// are dropped before averaging. Returns the voiceprint, its seconds and its span count.
pub(super) fn meeting_voiceprint(spans: &[(Vec<f32>, i64)]) -> Option<(Vec<f32>, f32, usize)> {
    let enough = |items: &[&(Vec<f32>, i64)]| {
        let total: i64 = items.iter().map(|(_, ms)| *ms).sum();
        !items.is_empty() && (items.len() >= MIN_VOICEPRINT_SPANS || total >= MIN_VOICEPRINT_MS)
    };
    let all: Vec<&(Vec<f32>, i64)> = spans.iter().collect();
    if !enough(&all) {
        return None;
    }
    // Leave-one-out: each span against the average of the others, so one mislabelled span
    // cannot pull the reference towards itself.
    let kept: Vec<&(Vec<f32>, i64)> = if all.len() >= 3 {
        (0..all.len())
            .filter(|&index| {
                let others = weighted_centroid(
                    all.iter()
                        .enumerate()
                        .filter(|(other, _)| *other != index)
                        .map(|(_, (embedding, ms))| (embedding.as_slice(), *ms)),
                );
                match (unit(&all[index].0), others) {
                    (Some(embedding), Some(others)) => {
                        similarity(&embedding, &others) >= OUTLIER_MAX_SIMILARITY
                    }
                    _ => false,
                }
            })
            .map(|index| all[index])
            .collect()
    } else {
        all
    };
    if !enough(&kept) {
        return None;
    }
    let centroid = weighted_centroid(
        kept.iter()
            .map(|(embedding, ms)| (embedding.as_slice(), *ms)),
    )?;
    let seconds = kept.iter().map(|(_, ms)| *ms).sum::<i64>() as f32 / 1000.0;
    Some((centroid, seconds, kept.len()))
}

/// A stretch of one diarized speaker's words, the unit that gets embedded and labelled.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Piece {
    pub(super) start_ms: i64,
    pub(super) end_ms: i64,
    pub(super) speaker: Option<usize>,
    pub(super) words: std::ops::Range<usize>,
}

impl Piece {
    fn duration_ms(&self) -> i64 {
        self.end_ms - self.start_ms
    }
}

/// Consecutive words of one speaker, split at pauses over [`TURN_GAP_MS`] and, at a word
/// boundary, once a piece passes [`MAX_PIECE_MS`].
pub(super) fn pieces(words: &[WordSpan]) -> Vec<Piece> {
    let mut pieces: Vec<Piece> = Vec::new();
    for (index, word) in words.iter().enumerate() {
        if let Some(last) = pieces.last_mut()
            && last.speaker == word.speaker
            && word.start_ms - last.end_ms <= TURN_GAP_MS
            && last.end_ms - last.start_ms < MAX_PIECE_MS
        {
            last.end_ms = last.end_ms.max(word.end_ms);
            last.words.end = index + 1;
            continue;
        }
        pieces.push(Piece {
            start_ms: word.start_ms,
            end_ms: word.end_ms.max(word.start_ms),
            speaker: word.speaker,
            words: index..index + 1,
        });
    }
    pieces
}

/// A voice a speaker may be assigned to.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct Candidate {
    pub(super) identity: Identity,
    /// Unit length.
    pub(super) embedding: Vec<f32>,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub(super) enum Identity {
    /// This meeting's voiceprint of a name the app showed speaking.
    Shown { name: String },
    /// A voiceprint stored on a contact.
    Stored { human_id: String, participant: bool },
}

impl Identity {
    fn min_similarity(&self) -> f32 {
        match self {
            Identity::Shown { .. } => TIMELINE_MIN_SIMILARITY,
            Identity::Stored {
                participant: true, ..
            } => PARTICIPANT_MIN_SIMILARITY,
            Identity::Stored {
                participant: false, ..
            } => CONTACT_MIN_SIMILARITY,
        }
    }
}

/// Which voice each piece belongs to.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub(super) enum Label {
    Candidate(usize),
    /// Still the diarizer's speaker, unnamed.
    Speaker(Option<usize>),
}

/// The best candidate among `indices` for `embedding`, when it clears its own bar and beats the
/// runner-up among those `indices` by `margin`.
fn clear_match(
    embedding: &[f32],
    candidates: &[Candidate],
    indices: &[usize],
    margin: f32,
) -> Option<(usize, f32)> {
    let mut scored: Vec<(usize, f32)> = indices
        .iter()
        .map(|&index| (index, similarity(embedding, &candidates[index].embedding)))
        .collect();
    scored.sort_by(|left, right| right.1.total_cmp(&left.1));
    let (best, score) = *scored.first()?;
    if score < candidates[best].identity.min_similarity() {
        return None;
    }
    // Candidates that are one person (several stored prints of one contact) do not compete.
    let runner_up = scored
        .iter()
        .skip(1)
        .find(|(index, _)| candidates[*index].identity != candidates[best].identity)
        .map(|(_, score)| *score);
    if runner_up.is_some_and(|runner_up| score - runner_up < margin) {
        return None;
    }
    Some((best, score))
}

/// The plan: a label per piece, with the similarity that decided it (named pieces only).
#[derive(Debug, Clone, PartialEq)]
pub(super) struct Plan {
    pub(super) labels: Vec<Label>,
    pub(super) scores: Vec<Option<f32>>,
}

/// Assigns pieces to candidates. Each diarized speaker is matched as a whole against this
/// meeting's voiceprints, else against stored participants, else against other contacts. Then
/// every piece long enough to judge on its own moves to the meeting voiceprint it clearly
/// prefers. `None` when nothing was identified, so the diarizer's labels stand untouched.
pub(super) fn plan(
    pieces: &[Piece],
    embeddings: &[Option<Vec<f32>>],
    candidates: &[Candidate],
) -> Option<Plan> {
    if candidates.is_empty() || pieces.is_empty() {
        return None;
    }
    let shown: Vec<usize> = (0..candidates.len())
        .filter(|&index| matches!(candidates[index].identity, Identity::Shown { .. }))
        .collect();
    let participants: Vec<usize> = (0..candidates.len())
        .filter(|&index| {
            matches!(
                candidates[index].identity,
                Identity::Stored {
                    participant: true,
                    ..
                }
            )
        })
        .collect();
    let stored: Vec<usize> = (0..candidates.len())
        .filter(|&index| matches!(candidates[index].identity, Identity::Stored { .. }))
        .collect();

    // Whole speakers first.
    let mut by_speaker: BTreeMap<Option<usize>, Vec<usize>> = BTreeMap::new();
    for (index, piece) in pieces.iter().enumerate() {
        by_speaker.entry(piece.speaker).or_default().push(index);
    }
    let mut speaker_match: HashMap<Option<usize>, (usize, f32)> = HashMap::new();
    let mut speaker_centroid: HashMap<Option<usize>, Vec<f32>> = HashMap::new();
    for (speaker, members) in &by_speaker {
        let Some(centroid) = weighted_centroid(members.iter().filter_map(|&index| {
            embeddings[index]
                .as_deref()
                .map(|embedding| (embedding, pieces[index].duration_ms()))
        })) else {
            continue;
        };
        let found = clear_match(&centroid, candidates, &shown, TIMELINE_MIN_MARGIN)
            .or_else(|| clear_match(&centroid, candidates, &participants, STORED_MIN_MARGIN))
            .or_else(|| {
                // Any contact: participants compete too, so a near tie stays unnamed.
                clear_match(&centroid, candidates, &stored, STORED_MIN_MARGIN)
            });
        if let Some(found) = found {
            speaker_match.insert(*speaker, found);
        }
        speaker_centroid.insert(*speaker, centroid);
    }

    let mut labels = Vec::with_capacity(pieces.len());
    let mut scores = Vec::with_capacity(pieces.len());
    for (index, piece) in pieces.iter().enumerate() {
        let (mut label, mut score) = match speaker_match.get(&piece.speaker) {
            Some(&(candidate, score)) => (Label::Candidate(candidate), Some(score)),
            None => (Label::Speaker(piece.speaker), None),
        };
        if piece.duration_ms() >= REFINE_MIN_MS
            && let Some(embedding) = embeddings[index].as_deref().and_then(unit)
            && let Some((best, best_score)) =
                clear_match(&embedding, candidates, &shown, TIMELINE_MIN_MARGIN)
            && label != Label::Candidate(best)
        {
            let current = match label {
                Label::Candidate(candidate) => {
                    Some(similarity(&embedding, &candidates[candidate].embedding))
                }
                Label::Speaker(speaker) => speaker_centroid
                    .get(&speaker)
                    .map(|centroid| similarity(&embedding, centroid)),
            };
            if current.is_none_or(|current| best_score - current >= REFINE_MARGIN) {
                label = Label::Candidate(best);
                score = Some(best_score);
            }
        }
        labels.push(label);
        scores.push(score);
    }

    labels
        .iter()
        .any(|label| matches!(label, Label::Candidate(_)))
        .then_some(Plan { labels, scores })
}

/// A plan applied: a new speaker index per word (in the order of `pieces`' words), and who each
/// new index is. Indices are renumbered by first appearance; candidates that are one identity
/// (one name, one contact) share an index.
pub(super) fn relabel(
    pieces: &[Piece],
    plan: &Plan,
    candidates: &[Candidate],
    word_count: usize,
) -> (Vec<Option<usize>>, Vec<IdentifiedSpeaker>) {
    #[derive(PartialEq, Eq, Hash)]
    enum Voice<'a> {
        Identity(&'a Identity),
        Speaker(Option<usize>),
    }
    let mut order: Vec<(usize, i64)> = (0..pieces.len())
        .map(|index| (index, pieces[index].start_ms))
        .collect();
    order.sort_by_key(|(index, start)| (*start, *index));

    let mut index_of: HashMap<Voice<'_>, usize> = HashMap::new();
    let mut word_speakers = vec![None; word_count];
    let mut evidence: BTreeMap<usize, (f32, f32, &Identity)> = BTreeMap::new();
    for (piece_index, _) in order {
        let piece = &pieces[piece_index];
        let voice = match plan.labels[piece_index] {
            Label::Candidate(candidate) => Voice::Identity(&candidates[candidate].identity),
            Label::Speaker(speaker) => Voice::Speaker(speaker),
        };
        let next = index_of.len();
        let speaker_index = *index_of.entry(voice).or_insert(next);
        for word in piece.words.clone() {
            if let Some(slot) = word_speakers.get_mut(word) {
                *slot = Some(speaker_index);
            }
        }
        if let (Label::Candidate(candidate), Some(score)) =
            (plan.labels[piece_index], plan.scores[piece_index])
        {
            let weight = piece.duration_ms().max(1) as f32;
            let entry = evidence.entry(speaker_index).or_insert((
                0.0,
                0.0,
                &candidates[candidate].identity,
            ));
            entry.0 += score * weight;
            entry.1 += weight;
        }
    }

    let speakers = evidence
        .into_iter()
        .map(
            |(speaker_index, (weighted, weight, identity))| IdentifiedSpeaker {
                speaker_index,
                name: match identity {
                    Identity::Shown { name } => Some(name.clone()),
                    Identity::Stored { .. } => None,
                },
                human_id: match identity {
                    Identity::Shown { .. } => None,
                    Identity::Stored { human_id, .. } => Some(human_id.clone()),
                },
                similarity: if weight > 0.0 { weighted / weight } else { 0.0 },
                source: match identity {
                    Identity::Shown { .. } => IdentificationSource::TimelineVoiceprint,
                    Identity::Stored { .. } => IdentificationSource::StoredVoiceprint,
                },
            },
        )
        .collect();
    (word_speakers, speakers)
}

/// The candidates for one meeting: its own voiceprints, then stored ones for anyone the timeline
/// did not already cover by name.
pub(super) fn candidates(
    meeting: &[MeetingVoiceprint],
    stored: &[StoredVoiceprint],
) -> Vec<Candidate> {
    let mut list: Vec<Candidate> = meeting
        .iter()
        .filter_map(|voiceprint| {
            Some(Candidate {
                identity: Identity::Shown {
                    name: voiceprint.name.clone(),
                },
                embedding: unit(&voiceprint.embedding)?,
            })
        })
        .collect();
    let shown: std::collections::HashSet<String> = meeting
        .iter()
        .map(|voiceprint| name_key(&voiceprint.name))
        .collect();
    list.extend(
        stored
            .iter()
            .filter(|voiceprint| !shown.contains(&name_key(&voiceprint.name)))
            .filter_map(|voiceprint| {
                Some(Candidate {
                    identity: Identity::Stored {
                        human_id: voiceprint.human_id.clone(),
                        participant: voiceprint.participant,
                    },
                    embedding: unit(&voiceprint.embedding)?,
                })
            }),
    );
    list
}

/// Runs the pass on the remote channel of a two-channel capture, when the app sent hints.
pub(super) async fn identify_remote_speakers(
    runtime: Arc<dyn BatchRuntime>,
    params: &BatchParams,
    listen_params: &owhisper_interface::ListenParams,
    output: &mut BatchRunOutput,
) {
    let Some(hints) = params
        .speaker_identification
        .clone()
        .filter(|hints| !hints.is_empty())
    else {
        return;
    };
    let channels = &output.response.results.channels;
    if channels.len() != 2 || usize::from(listen_params.channels) != 2 {
        return;
    }
    let words: Vec<WordSpan> = channels[REMOTE_CHANNEL]
        .alternatives
        .first()
        .map(|alternative| {
            alternative
                .words
                .iter()
                .map(|word| WordSpan {
                    start_ms: (word.start * 1000.0).round() as i64,
                    end_ms: (word.end * 1000.0).round() as i64,
                    speaker: word.speaker,
                })
                .collect()
        })
        .unwrap_or_default();
    if words.is_empty() {
        return;
    }

    let session_id = params.session_id.clone();
    let file_path = params.file_path.clone();
    let started_at = Instant::now();
    let result = tokio::task::spawn_blocking({
        let runtime = runtime.clone();
        move || {
            let heartbeat = Heartbeat::new(runtime.as_ref(), session_id);
            identify(runtime.as_ref(), &heartbeat, &file_path, &words, &hints)
        }
    })
    .await;

    match result {
        Ok(Ok(Some((word_speakers, identification)))) => {
            let named = identification.speakers.len();
            let voiceprints = identification.voiceprints.len();
            apply(&mut output.response, &word_speakers, identification);
            tracing::info!(
                elapsed_ms = started_at.elapsed().as_millis() as u64,
                identification.speakers = named,
                identification.voiceprints = voiceprints,
                "remote_speaker_identification_completed"
            );
        }
        Ok(Ok(None)) => {
            tracing::info!(
                elapsed_ms = started_at.elapsed().as_millis() as u64,
                "remote_speaker_identification_found_nobody"
            );
        }
        Ok(Err(_error)) => {
            tracing::warn!(
                elapsed_ms = started_at.elapsed().as_millis() as u64,
                error.type = "remote_speaker_identification_failed",
                "remote_speaker_identification_failed"
            );
        }
        Err(_error) => {
            tracing::error!(
                error.type = "local_task_join_failed",
                "remote_speaker_identification_task_join_failed"
            );
        }
    }
}

fn identify(
    runtime: &dyn BatchRuntime,
    heartbeat: &Heartbeat<'_>,
    file_path: &str,
    words: &[WordSpan],
    hints: &SpeakerIdentificationHints,
) -> Result<Option<(Vec<Option<usize>>, SpeakerIdentification)>, String> {
    heartbeat.emit(DIARIZATION_PROGRESS_START);
    let source = anlg_audio_utils::source_from_path(file_path).map_err(|e| e.to_string())?;
    let channel_files = resample_audio_to_channel_files_until(file_path, source, || {
        heartbeat.beat(DIARIZATION_PROGRESS_START);
        runtime.is_cancelled()
    })?;
    if channel_files.len() != 2 {
        return Ok(None);
    }
    let mut audio =
        MixedAudioSource::for_audio(&channel_files, ChannelAudio::File(REMOTE_CHANNEL))?;
    let mut extractor = anlg_embedding::EmbeddingExtractor::new().map_err(|e| e.to_string())?;
    let mut buffer = Vec::new();
    let mut embed = |start_ms: i64, end_ms: i64| -> Result<Option<Vec<f32>>, String> {
        if runtime.is_cancelled() {
            return Err("cancelled".to_string());
        }
        heartbeat.beat(DIARIZATION_PROGRESS_START);
        let start = (start_ms.max(0) as usize) * SAMPLE_RATE / 1000;
        let end = (end_ms.max(0) as usize) * SAMPLE_RATE / 1000;
        if end <= start {
            return Ok(None);
        }
        buffer.resize(end - start, 0.0);
        anlg_pyannote_local::AudioSource::read(&mut audio, start, &mut buffer)
            .map_err(|e| e.to_string())?;
        extractor
            .compute_optional(&buffer)
            .map_err(|e| e.to_string())
    };

    // This meeting's voiceprints, from the timeline.
    let speech = speech_spans(words);
    let mut meeting = Vec::new();
    for (_, (name, spans)) in clean_spans(&hints.timeline, &speech) {
        let mut embedded = Vec::new();
        for (start, end) in spans {
            if let Some(embedding) = embed(start, end)? {
                embedded.push((embedding, end - start));
            }
        }
        if let Some((embedding, seconds, spans)) = meeting_voiceprint(&embedded) {
            meeting.push(MeetingVoiceprint {
                name,
                embedding,
                seconds,
                spans,
            });
        }
    }

    let candidates = candidates(&meeting, &hints.voiceprints);
    if candidates.is_empty() {
        return Ok(None);
    }
    let pieces = pieces(words);
    let mut embeddings = Vec::with_capacity(pieces.len());
    for piece in &pieces {
        embeddings.push(if piece.duration_ms() >= MIN_EMBED_MS {
            embed(piece.start_ms, piece.end_ms)?
        } else {
            None
        });
    }
    let Some(plan) = plan(&pieces, &embeddings, &candidates) else {
        return Ok(None);
    };
    let (word_speakers, speakers) = relabel(&pieces, &plan, &candidates, words.len());
    // Only the people this meeting actually identified teach their contact a voice.
    let identified: std::collections::HashSet<String> = speakers
        .iter()
        .filter_map(|speaker| speaker.name.as_deref().map(name_key))
        .collect();
    meeting.retain(|voiceprint| identified.contains(&name_key(&voiceprint.name)));
    Ok(Some((
        word_speakers,
        SpeakerIdentification {
            channel: REMOTE_CHANNEL,
            speakers,
            voiceprints: meeting,
        },
    )))
}

/// Writes the new speaker indices into the remote channel. The first alternative gets them word
/// by word; any other alternative follows each old speaker's most common new index.
fn apply(
    response: &mut batch::Response,
    word_speakers: &[Option<usize>],
    identification: SpeakerIdentification,
) {
    if let Some(channel) = response.results.channels.get_mut(REMOTE_CHANNEL) {
        relabel_channel(channel, word_speakers);
    }
    if let Some(metadata) = response.metadata.as_object_mut()
        && let Ok(value) = serde_json::to_value(&identification)
    {
        metadata.insert(IDENTIFICATION_METADATA_KEY.to_string(), value);
    }
}

fn relabel_channel(channel: &mut batch::Channel, word_speakers: &[Option<usize>]) {
    let mut votes: HashMap<Option<usize>, HashMap<Option<usize>, usize>> = HashMap::new();
    if let Some(first) = channel.alternatives.first_mut() {
        for (word, speaker) in first.words.iter_mut().zip(word_speakers) {
            *votes
                .entry(word.speaker)
                .or_default()
                .entry(*speaker)
                .or_default() += 1;
            word.speaker = *speaker;
        }
    }
    let mapping: HashMap<Option<usize>, Option<usize>> = votes
        .into_iter()
        .filter_map(|(old, counts)| {
            counts
                .into_iter()
                .max_by_key(|(new, count)| (*count, std::cmp::Reverse(*new)))
                .map(|(new, _)| (old, new))
        })
        .collect();
    for alternative in channel.alternatives.iter_mut().skip(1) {
        for word in &mut alternative.words {
            if let Some(new) = mapping.get(&word.speaker) {
                word.speaker = *new;
            }
        }
    }
}

#[cfg(test)]
mod tests;
