//! Unlocked fork: remote speakers named from who the meeting app showed speaking.
//!
//! While a meeting records, `application::meeting_schedule` samples the meeting app's
//! accessibility tree about once a second (`MeetingApps::active_speakers`) and records the names
//! shown speaking here, in memory and every few seconds in the session's `metadata_json`
//! (`meeting_active_speakers`). Once the final transcript and its diarization are saved,
//! [`name_remote_speakers`] gives each remote voice on the system-audio channel the name that was
//! lit over most of its speech (`anlg_transcript::active_speakers`), as an
//! `automatic_speaker_assignment` to a person who is added to the meeting's participants. Manual
//! assignments are never touched and always win; unmatched voices stay "Speaker N".
//!
//! Before that, the batch pass in `anlg_listener2_core` (`identify`) turns the timeline into
//! per-person voiceprints and regroups the remote channel by voice
//! ([`identification_hints`] sends the timeline; [`remember_identification`] keeps the outcome
//! until naming). Its identities win over the overlap vote, which remains the fallback for
//! voices it could not place.

use std::{
    collections::{BTreeMap, HashMap, HashSet},
    sync::{LazyLock, Mutex, PoisonError},
    time::Duration,
};

use anlg_listener2_core::{
    IdentificationSource, ShownSpeakers, SpeakerIdentification, SpeakerIdentificationHints,
    StoredVoiceprint, VOICEPRINT_MODEL,
};
use anlg_transcript::active_speakers::{
    ActiveSpeakerTimeline, ClusterWord, REMOTE_CHANNEL, name_key, name_remote_clusters,
};
use desktop_runtime::{Result, RuntimeHandle, ServiceError, Services, SessionId};
use serde_json::{Value, json};

use super::model::{failure, hint_value};
use super::store::{self, statement};

pub const SAMPLE_INTERVAL: Duration = Duration::from_secs(1);
pub const PERSIST_EVERY: Duration = Duration::from_secs(10);
const METADATA_KEY: &str = "meeting_active_speakers";
const SOURCE: &str = "meeting_active_speaker";
/// Unlocked fork: a remote voice named by a contact's stored voiceprint.
const VOICEPRINT_SOURCE: &str = "meeting_voiceprint";
/// Stored voiceprints sent with one transcription, the note's participants first.
const MAX_STORED_VOICEPRINTS: i64 = 200;
/// A stored voiceprint averages about this many recent meetings; older ones fade.
const VOICEPRINT_MEMORY: i64 = 20;
const HINT_SUFFIX: &str = ":automatic_speaker_assignment:active_speaker";
/// Transcript start times before this are not wall-clock epoch milliseconds (imports use 0).
const MIN_EPOCH_MS: i64 = 1_000_000_000_000;

static TIMELINES: LazyLock<Mutex<HashMap<String, ActiveSpeakerTimeline>>> =
    LazyLock::new(Mutex::default);

/// Unlocked fork: each session's voice identification from its last batch transcription.
static IDENTIFICATIONS: LazyLock<Mutex<HashMap<String, SpeakerIdentification>>> =
    LazyLock::new(Mutex::default);

fn identifications() -> std::sync::MutexGuard<'static, HashMap<String, SpeakerIdentification>> {
    IDENTIFICATIONS
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
}

/// Keeps a batch transcription's voice identification for [`name_remote_speakers`]; `None`
/// forgets an older one, which described another transcript's speaker numbers.
pub fn remember_identification(session: &SessionId, identification: Option<SpeakerIdentification>) {
    let mut map = identifications();
    match identification {
        Some(identification) => {
            map.insert(session.0.to_string(), identification);
        }
        None => {
            map.remove(session.0.as_ref());
        }
    }
}

fn timelines() -> std::sync::MutexGuard<'static, HashMap<String, ActiveSpeakerTimeline>> {
    TIMELINES.lock().unwrap_or_else(PoisonError::into_inner)
}

/// One sample of the recording: the names shown speaking at `at_ms` and the local user's names.
/// True the first time this session's timeline shows anyone speaking.
pub fn record(
    session: &SessionId,
    at_ms: i64,
    platform: Option<String>,
    names: &[String],
    self_names: &[String],
) -> bool {
    let mut timelines = timelines();
    let timeline = timelines
        .entry(session.0.to_string())
        .or_insert_with(|| ActiveSpeakerTimeline::new(at_ms));
    let first = timeline.runs.is_empty() && !names.is_empty();
    for name in self_names {
        timeline.exclude(name);
    }
    if platform.is_some() {
        timeline.platform = platform;
    }
    timeline.record(at_ms, names);
    first
}

/// The recording's timeline so far, as stored.
pub fn snapshot(session: &SessionId) -> Option<ActiveSpeakerTimeline> {
    timelines().get(session.0.as_ref()).cloned()
}

/// A capture is starting: a timeline already stored for this note (an earlier recording) is
/// continued rather than overwritten.
pub async fn resume(runtime: &RuntimeHandle, session: &SessionId) {
    if snapshot(session).is_some() {
        return;
    }
    let id = session.clone();
    let stored = match runtime.submit(move |services| async move { stored(&services, &id).await }) {
        Ok(reply) => reply.receive().await.ok().flatten(),
        Err(_) => None,
    };
    if let Some(stored) = stored {
        timelines().entry(session.0.to_string()).or_insert(stored);
    }
}

/// Writes the in-memory timeline into the session's metadata.
pub async fn persist(runtime: &RuntimeHandle, session: &SessionId) -> Result<()> {
    let Some(timeline) = snapshot(session) else {
        return Ok(());
    };
    let session = session.clone();
    runtime
        .submit(move |services| async move {
            services
                .executor
                .execute_transaction(vec![persist_statement(&session, &timeline)?])
                .await
                .map(|_| ())
                .map_err(failure)
        })?
        .receive()
        .await
}

fn persist_statement(
    session: &SessionId,
    timeline: &ActiveSpeakerTimeline,
) -> Result<anlg_db_execute::TransactionStatement> {
    Ok(statement(
        "UPDATE sessions SET metadata_json = json_set(CASE WHEN json_valid(metadata_json) THEN metadata_json ELSE '{}' END, ?, json(?)) WHERE id = ? AND deleted_at IS NULL AND (locked = 0 OR id IN (SELECT value FROM json_each(?)))",
        vec![
            json!(format!("$.{METADATA_KEY}")),
            json!(serde_json::to_string(timeline).map_err(failure)?),
            json!(session),
            super::access::param(),
        ],
        None,
    ))
}

async fn stored(services: &Services, session: &SessionId) -> Result<Option<ActiveSpeakerTimeline>> {
    let rows = services
        .executor
        .execute(
            format!(
                "SELECT json_extract(metadata_json, '$.{METADATA_KEY}') AS timeline FROM sessions WHERE id = ? AND deleted_at IS NULL AND json_valid(metadata_json)"
            ),
            vec![json!(session)],
        )
        .await
        .map_err(failure)?;
    Ok(rows
        .first()
        .and_then(|row| row["timeline"].as_str())
        .and_then(|text| serde_json::from_str::<ActiveSpeakerTimeline>(text).ok())
        .map(ActiveSpeakerTimeline::sanitized))
}

/// How many other people the app showed speaking in this note's recording, as a lower bound on
/// the remote voices diarization should find. `None` when there is no timeline.
pub async fn remote_speaker_count(runtime: &RuntimeHandle, session: &SessionId) -> Option<u32> {
    let timeline = match snapshot(session) {
        Some(timeline) => Some(timeline),
        None => {
            let id = session.clone();
            runtime
                .submit(move |services| async move { stored(&services, &id).await })
                .ok()?
                .receive()
                .await
                .ok()
                .flatten()
        }
    }?;
    let count = timeline.remote_names(&[]).len();
    (count > 0).then(|| u32::try_from(count).unwrap_or(u32::MAX))
}

/// What the batch needs to identify this note's remote voices: the timeline in milliseconds from
/// the start of the recording, remote names only. `None` without anything to go on.
pub async fn identification_hints(
    runtime: &RuntimeHandle,
    session: &SessionId,
) -> Option<SpeakerIdentificationHints> {
    let id = session.clone();
    let memory = snapshot(session);
    runtime
        .submit(move |services| async move {
            let timeline = match memory {
                Some(timeline) => Some(timeline.sanitized()),
                None => stored(&services, &id).await?,
            };
            let start = match &timeline {
                Some(timeline) => recording_start(&services, &id, timeline).await?,
                None => 0,
            };
            let voiceprints = stored_voiceprints(&services, &id).await?;
            Ok(build_hints(timeline.as_ref(), start, voiceprints))
        })
        .ok()?
        .receive()
        .await
        .ok()
        .flatten()
}

/// Where the recording's audio starts in wall-clock time: the note's one earlier transcript (the
/// live one this batch replaces, whose start the saved batch keeps), else when sampling began.
async fn recording_start(
    services: &Services,
    session: &SessionId,
    timeline: &ActiveSpeakerTimeline,
) -> Result<i64> {
    let rows = services
        .executor
        .execute(
            "SELECT started_at_ms FROM transcripts WHERE session_id = ? AND deleted_at IS NULL"
                .into(),
            vec![json!(session)],
        )
        .await
        .map_err(failure)?;
    let started = match rows.as_slice() {
        [row] => row["started_at_ms"]
            .as_f64()
            .map(|value| value as i64)
            .filter(|&value| value >= MIN_EPOCH_MS),
        _ => None,
    };
    Ok(started.unwrap_or(timeline.started_at_ms))
}

fn build_hints(
    timeline: Option<&ActiveSpeakerTimeline>,
    start_ms: i64,
    voiceprints: Vec<StoredVoiceprint>,
) -> Option<SpeakerIdentificationHints> {
    let mut hints = SpeakerIdentificationHints {
        voiceprints,
        ..Default::default()
    };
    if let Some(timeline) = timeline {
        let excluded: HashSet<String> = timeline
            .excluded_names
            .iter()
            .map(|name| name_key(name))
            .collect();
        hints.timeline = timeline
            .runs
            .iter()
            .filter(|run| run.end_ms > start_ms)
            .map(|run| ShownSpeakers {
                start_ms: (run.start_ms - start_ms).max(0),
                end_ms: run.end_ms - start_ms,
                names: run
                    .names
                    .iter()
                    .filter(|name| !excluded.contains(&name_key(name)))
                    .cloned()
                    .collect(),
            })
            .collect();
    }
    (!hints.is_empty()).then_some(hints)
}

/// Voiceprints stored on the workspace's contacts, never the user's own, nor anyone removed from
/// this note; the note's participants are marked so they are matched first.
async fn stored_voiceprints(
    services: &Services,
    session: &SessionId,
) -> Result<Vec<StoredVoiceprint>> {
    let rows = services
        .executor
        .execute(
            format!(
                "SELECT h.id AS human_id, h.name, v.embedding_json, EXISTS (SELECT 1 FROM session_participants p WHERE p.session_id = s.id AND p.human_id = h.id AND p.deleted_at IS NULL) AS participant FROM sessions s JOIN humans h ON h.workspace_id = s.workspace_id AND h.deleted_at IS NULL JOIN contact_voiceprints v ON v.human_id = h.id AND v.model = ? WHERE s.id = ? AND s.deleted_at IS NULL AND h.id IS NOT ({}) AND NOT EXISTS (SELECT 1 FROM session_participants p WHERE p.session_id = s.id AND p.human_id = h.id AND p.deleted_at IS NULL AND p.source = 'excluded') ORDER BY participant DESC, v.updated_at DESC LIMIT ?",
                store::SELF_ID_SQL
            ),
            vec![
                json!(VOICEPRINT_MODEL),
                json!(session),
                json!(MAX_STORED_VOICEPRINTS),
            ],
        )
        .await
        .map_err(failure)?;
    Ok(rows
        .iter()
        .filter_map(|row| {
            Some(StoredVoiceprint {
                human_id: row["human_id"].as_str()?.to_owned(),
                name: row["name"].as_str().unwrap_or_default().to_owned(),
                embedding: serde_json::from_str(row["embedding_json"].as_str()?).ok()?,
                participant: row["participant"].as_i64() == Some(1),
            })
        })
        .filter(|voiceprint| voiceprint.embedding.len() == VOICEPRINT_DIMENSION)
        .collect())
}

/// WeSpeaker's embedding size: a stored row of any other length is from another model.
const VOICEPRINT_DIMENSION: usize = 256;

/// The running average after one more meeting: `stored` (from `count` meetings, the oldest
/// fading once past [`VOICEPRINT_MEMORY`]) moved towards this meeting's `heard`, as a unit vector.
fn updated_voiceprint(stored: Option<(&[f32], i64)>, heard: &[f32]) -> Option<Vec<f32>> {
    let unit = |vector: &[f32]| {
        let norm = vector.iter().map(|value| value * value).sum::<f32>().sqrt();
        (norm > 1e-6 && vector.iter().all(|value| value.is_finite())).then(|| {
            vector
                .iter()
                .map(|value| value / norm)
                .collect::<Vec<f32>>()
        })
    };
    let heard = unit(heard)?;
    let Some((stored, count)) = stored.filter(|(stored, _)| stored.len() == heard.len()) else {
        return Some(heard);
    };
    let Some(stored) = unit(stored) else {
        return Some(heard);
    };
    let weight = count.clamp(1, VOICEPRINT_MEMORY) as f32;
    unit(
        &stored
            .iter()
            .zip(&heard)
            .map(|(old, new)| old * weight + new)
            .collect::<Vec<f32>>(),
    )
}

/// Adds this meeting's voiceprint to the contact's stored one (the upsert joins `statements`).
async fn learn_voiceprint(
    services: &Services,
    human_id: &str,
    voiceprint: &anlg_listener2_core::MeetingVoiceprint,
    statements: &mut Vec<anlg_db_execute::TransactionStatement>,
) -> Result<()> {
    let rows = services
        .executor
        .execute(
            "SELECT embedding_json, sample_count FROM contact_voiceprints WHERE human_id = ? AND model = ?".into(),
            vec![json!(human_id), json!(VOICEPRINT_MODEL)],
        )
        .await
        .map_err(failure)?;
    let stored: Option<(Vec<f32>, i64)> = rows.first().and_then(|row| {
        Some((
            serde_json::from_str(row["embedding_json"].as_str()?).ok()?,
            row["sample_count"].as_i64().unwrap_or(0),
        ))
    });
    let Some(embedding) = updated_voiceprint(
        stored
            .as_ref()
            .map(|(embedding, count)| (embedding.as_slice(), *count)),
        &voiceprint.embedding,
    ) else {
        return Ok(());
    };
    // A row from another model is replaced, not averaged with.
    statements.push(statement(
        "INSERT INTO contact_voiceprints (human_id, model, embedding_json, sample_count, seconds, updated_at) VALUES (?, ?, ?, 1, ?, strftime('%Y-%m-%dT%H:%M:%fZ', 'now')) ON CONFLICT(human_id) DO UPDATE SET embedding_json = excluded.embedding_json, sample_count = CASE WHEN contact_voiceprints.model = excluded.model THEN contact_voiceprints.sample_count + 1 ELSE 1 END, seconds = CASE WHEN contact_voiceprints.model = excluded.model THEN contact_voiceprints.seconds + excluded.seconds ELSE excluded.seconds END, model = excluded.model, updated_at = excluded.updated_at",
        vec![
            json!(human_id),
            json!(VOICEPRINT_MODEL),
            json!(serde_json::to_string(&embedding).map_err(failure)?),
            json!(f64::from(voiceprint.seconds.max(0.0))),
        ],
        None,
    ));
    Ok(())
}

/// Who a remote voice is.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Who {
    /// A name the meeting app showed: the person of that name.
    Name(String),
    /// A contact recognised by a stored voiceprint.
    Human(String),
}

impl Who {
    fn key(&self) -> String {
        match self {
            Who::Name(name) => name_key(name),
            Who::Human(id) => format!("#{id}"),
        }
    }
}

/// One remote voice to name in one transcript.
struct Naming {
    speaker_index: Option<i32>,
    anchor: String,
    who: Who,
    source: &'static str,
}

/// Names the note's remote voices from its recording's timeline. Returns how many voices were
/// named. Without a timeline, or when nothing is settled, nothing is written.
pub async fn name_remote_speakers(runtime: &RuntimeHandle, session: SessionId) -> Result<usize> {
    let memory = snapshot(&session);
    let identification = identifications().remove(session.0.as_ref());
    let id = session.clone();
    let named = runtime
        .submit(move |services| async move {
            for _ in 0..3 {
                match name_once(&services, &id, memory.clone(), identification.as_ref()).await {
                    Err(ServiceError::Conflict) => continue,
                    result => return result,
                }
            }
            Err(ServiceError::Conflict)
        })?
        .receive()
        .await?;
    // The timeline is stored now; memory only served the recording.
    timelines().remove(session.0.as_ref());
    Ok(named)
}

async fn name_once(
    services: &Services,
    session: &SessionId,
    memory: Option<ActiveSpeakerTimeline>,
    identification: Option<&SpeakerIdentification>,
) -> Result<usize> {
    let mut statements = Vec::new();
    let timeline = match memory {
        Some(timeline) if !timeline.runs.is_empty() => {
            statements.push(persist_statement(session, &timeline)?);
            Some(timeline.sanitized())
        }
        Some(_) => None,
        None => stored(services, session).await?,
    }
    .filter(|timeline| !timeline.runs.is_empty());
    let identification = identification.filter(|identification| {
        identification.channel == REMOTE_CHANNEL as usize && !identification.speakers.is_empty()
    });
    if timeline.is_none() && identification.is_none() {
        return commit(services, statements).await.map(|_| 0);
    }

    // Newest first: the identification describes the batch transcript just saved.
    let rows = services
        .executor
        .execute(
            "SELECT id FROM transcripts WHERE session_id = ? AND deleted_at IS NULL ORDER BY created_at DESC, id".into(),
            vec![json!(session)],
        )
        .await
        .map_err(failure)?;
    let mut transcripts = Vec::new();
    for (position, row) in rows.iter().enumerate() {
        let Some(id) = row["id"].as_str() else {
            continue;
        };
        // A transcript that cannot be read (malformed, over the limit) keeps its labels.
        let Ok(snapshot) = store::load(services, id.into()).await else {
            continue;
        };
        let identified = if position == 0 { identification } else { None };
        let namings = plan(&snapshot, timeline.as_ref(), identified);
        if !namings.is_empty() || has_own_hints(&snapshot) {
            transcripts.push((snapshot, namings));
        }
    }
    if transcripts.is_empty() {
        return commit(services, statements).await.map(|_| 0);
    }

    // One person per distinct name, found among the note's people or the workspace's, else new;
    // a contact recognised by voice, when it is still there and may be named.
    let mut humans: BTreeMap<String, Option<String>> = BTreeMap::new();
    for (_, namings) in &transcripts {
        for naming in namings {
            let key = naming.who.key();
            if humans.contains_key(&key) {
                continue;
            }
            let human = match &naming.who {
                Who::Name(name) => resolve_human(services, session, name, &mut statements).await?,
                Who::Human(id) => resolve_contact(services, session, id, &mut statements).await?,
            };
            humans.insert(key, human);
        }
    }

    // Unlocked fork: each person this meeting identified by voice teaches their contact that
    // voice. resolve_human never returns the user's own contact.
    for voiceprint in identification
        .map(|identification| identification.voiceprints.as_slice())
        .unwrap_or_default()
    {
        if let Some(Some(human_id)) = humans.get(&name_key(&voiceprint.name)) {
            learn_voiceprint(services, human_id, voiceprint, &mut statements).await?;
        }
    }

    let mut named = 0;
    for (mut snapshot, namings) in transcripts {
        let before = snapshot.hints.clone();
        snapshot.hints.retain(|hint| {
            !hint["id"]
                .as_str()
                .is_some_and(|id| id.ends_with(HINT_SUFFIX))
        });
        for naming in &namings {
            let Some(Some(human_id)) = humans.get(&naming.who.key()) else {
                continue;
            };
            let value = json!({
                "human_id": human_id,
                "scope": "speaker",
                "channel": REMOTE_CHANNEL,
                "speaker_index": naming.speaker_index,
                "source": naming.source,
            });
            snapshot.hints.push(json!({
                "id": format!("{}{HINT_SUFFIX}", naming.anchor),
                "word_id": naming.anchor,
                "type": "automatic_speaker_assignment",
                "value": value.to_string(),
            }));
            named += 1;
        }
        if snapshot.hints != before {
            statements.extend(store::save_statements(&snapshot)?);
        }
    }
    commit(services, statements).await?;
    tracing::info!(
        named,
        "named remote speakers from the meeting's active-speaker timeline"
    );
    Ok(named)
}

async fn commit(
    services: &Services,
    statements: Vec<anlg_db_execute::TransactionStatement>,
) -> Result<()> {
    if statements.is_empty() {
        return Ok(());
    }
    services
        .executor
        .execute_transaction(statements)
        .await
        .map(|_| ())
        .map_err(|error| match error {
            anlg_db_execute::Error::UnexpectedRowsAffected { .. } => ServiceError::Conflict,
            error => failure(error),
        })
}

fn has_own_hints(snapshot: &super::model::Transcript) -> bool {
    snapshot.hints.iter().any(|hint| {
        hint["id"]
            .as_str()
            .is_some_and(|id| id.ends_with(HINT_SUFFIX))
    })
}

/// The voices of one transcript to name, skipping any a person assigned by hand: the voice
/// identification's people first, then the timeline's overlap vote for the voices it left.
fn plan(
    snapshot: &super::model::Transcript,
    timeline: Option<&ActiveSpeakerTimeline>,
    identification: Option<&SpeakerIdentification>,
) -> Vec<Naming> {
    let Ok(input) = snapshot.render_input() else {
        return Vec::new();
    };
    let speaker_of: HashMap<&str, Option<i32>> = input
        .words
        .iter()
        .filter(|word| word.channel == REMOTE_CHANNEL)
        .map(|word| (word.id.as_str(), word.speaker_index))
        .collect();
    let manual = manual_voices(&snapshot.hints, &speaker_of);
    let anchor = |speaker_index: Option<i32>| {
        input
            .words
            .iter()
            .find(|word| word.channel == REMOTE_CHANNEL && word.speaker_index == speaker_index)
            .map(|word| word.id.clone())
    };

    let mut namings = Vec::new();
    for speaker in identification
        .map(|identification| identification.speakers.as_slice())
        .unwrap_or_default()
    {
        let speaker_index = i32::try_from(speaker.speaker_index).ok();
        let who = match (&speaker.name, &speaker.human_id) {
            (Some(name), _) => Who::Name(name.clone()),
            (None, Some(id)) => Who::Human(id.clone()),
            (None, None) => continue,
        };
        let Some(anchor) = anchor(speaker_index) else {
            continue;
        };
        namings.push(Naming {
            speaker_index,
            anchor,
            who,
            source: match speaker.source {
                IdentificationSource::TimelineVoiceprint => SOURCE,
                IdentificationSource::StoredVoiceprint => VOICEPRINT_SOURCE,
            },
        });
    }

    if let Some(timeline) = timeline
        && snapshot.started_at >= MIN_EPOCH_MS
    {
        let words: Vec<ClusterWord> = input
            .words
            .iter()
            .map(|word| ClusterWord {
                channel: word.channel,
                speaker_index: word.speaker_index,
                start_ms: snapshot.started_at + word.start_ms,
                end_ms: snapshot.started_at + word.end_ms,
            })
            .collect();
        let named = name_remote_clusters(&words, timeline, &[]);
        tracing::debug!(
            voices = named.len(),
            runs = timeline.runs.len(),
            identified = namings.len(),
            "active-speaker naming plan"
        );
        let taken: HashSet<String> = namings.iter().map(|naming| naming.who.key()).collect();
        let voiced: HashSet<Option<i32>> =
            namings.iter().map(|naming| naming.speaker_index).collect();
        for cluster in named {
            let who = Who::Name(cluster.name);
            if voiced.contains(&cluster.speaker_index) || taken.contains(&who.key()) {
                continue;
            }
            if let Some(anchor) = anchor(cluster.speaker_index) {
                namings.push(Naming {
                    speaker_index: cluster.speaker_index,
                    anchor,
                    who,
                    source: SOURCE,
                });
            }
        }
    }

    namings
        .into_iter()
        .filter(|naming| match &manual {
            Manual::Channel => false,
            Manual::Voices(voices) => !voices.contains(&naming.speaker_index),
        })
        .collect()
}

enum Manual {
    /// The whole remote channel was assigned by hand.
    Channel,
    Voices(HashSet<Option<i32>>),
}

/// Remote voices a person assigned by hand, wholly or in part: those are never renamed.
fn manual_voices(hints: &[Value], speaker_of: &HashMap<&str, Option<i32>>) -> Manual {
    let mut voices = HashSet::new();
    for hint in hints
        .iter()
        .filter(|hint| hint["type"] == "user_speaker_assignment")
    {
        let Ok(value) = hint_value(hint) else {
            continue;
        };
        if value["scope"] == "segment" {
            for id in value["word_ids"].as_array().into_iter().flatten() {
                if let Some(speaker) = id.as_str().and_then(|id| speaker_of.get(id)) {
                    voices.insert(*speaker);
                }
            }
            continue;
        }
        let channel = value["channel"].as_i64().or_else(|| {
            hint["word_id"]
                .as_str()
                .filter(|id| speaker_of.contains_key(id))
                .map(|_| i64::from(REMOTE_CHANNEL))
        });
        if channel != Some(i64::from(REMOTE_CHANNEL)) {
            continue;
        }
        match value["speaker_index"].as_i64() {
            Some(index) => {
                voices.insert(i32::try_from(index).ok());
            }
            None if value.get("speaker_index").is_some_and(Value::is_null) => {
                return Manual::Channel;
            }
            None => {
                let anchor = hint["word_id"].as_str().and_then(|id| speaker_of.get(id));
                voices.insert(anchor.copied().flatten());
            }
        }
    }
    Manual::Voices(voices)
}

/// The person called `name`: the note's participant of that name, else the workspace's oldest
/// person of that name, else a new person (whose insert joins `statements`). The participant row
/// is added too. `None` when the user removed that person from this note.
async fn resolve_human(
    services: &Services,
    session: &SessionId,
    name: &str,
    statements: &mut Vec<anlg_db_execute::TransactionStatement>,
) -> Result<Option<String>> {
    // Unlocked fork: the user's own contact (or their name) never names a remote voice.
    let me = services
        .executor
        .execute(store::SELF_SQL.into(), vec![])
        .await
        .map_err(failure)?;
    let my_name = me
        .first()
        .and_then(|row| row["name"].as_str())
        .unwrap_or_default();
    if !my_name.trim().is_empty() && name_key(my_name) == name_key(name) {
        return Ok(None);
    }
    let rows = services.executor.execute(
        format!("SELECT h.id, EXISTS (SELECT 1 FROM session_participants p WHERE p.session_id = s.id AND p.human_id = h.id AND p.deleted_at IS NULL AND p.source = 'excluded') AS excluded, EXISTS (SELECT 1 FROM session_participants p WHERE p.session_id = s.id AND p.human_id = h.id AND p.deleted_at IS NULL) AS participant, h.id IS ({}) AS is_self FROM sessions s JOIN humans h ON h.workspace_id = s.workspace_id AND h.deleted_at IS NULL AND lower(trim(h.name)) = lower(?) WHERE s.id = ? AND s.deleted_at IS NULL ORDER BY participant DESC, h.created_at, h.id LIMIT 1", store::SELF_ID_SQL),
        vec![json!(name.trim()), json!(session)],
    ).await.map_err(failure)?;
    let human_id = match rows.first() {
        Some(row) if row["excluded"].as_i64() == Some(1) || row["is_self"].as_i64() == Some(1) => {
            return Ok(None);
        }
        Some(row) => store::string(row, "id")?.to_owned(),
        None => {
            let id = uuid::Uuid::new_v4().to_string();
            statements.push(statement(
                "INSERT INTO humans (id, workspace_id, owner_user_id, name, metadata_json) SELECT ?, workspace_id, owner_user_id, ?, ? FROM sessions WHERE id = ? AND deleted_at IS NULL AND (locked = 0 OR id IN (SELECT value FROM json_each(?)))",
                vec![
                    json!(id),
                    json!(name.trim()),
                    json!(json!({"source": SOURCE}).to_string()),
                    json!(session),
                    super::access::param(),
                ],
                Some(1),
            ));
            id
        }
    };
    statements.push(participant_statement(session, &human_id, SOURCE));
    Ok(Some(human_id))
}

/// A contact recognised by voice: still there, not the user, not removed from this note. Joins
/// the note's participants (the insert joins `statements`).
async fn resolve_contact(
    services: &Services,
    session: &SessionId,
    human_id: &str,
    statements: &mut Vec<anlg_db_execute::TransactionStatement>,
) -> Result<Option<String>> {
    let rows = services.executor.execute(
        format!("SELECT h.id, EXISTS (SELECT 1 FROM session_participants p WHERE p.session_id = s.id AND p.human_id = h.id AND p.deleted_at IS NULL AND p.source = 'excluded') AS excluded, h.id IS ({}) AS is_self FROM sessions s JOIN humans h ON h.workspace_id = s.workspace_id AND h.deleted_at IS NULL AND h.id = ? WHERE s.id = ? AND s.deleted_at IS NULL", store::SELF_ID_SQL),
        vec![json!(human_id), json!(session)],
    ).await.map_err(failure)?;
    match rows.first() {
        Some(row) if row["excluded"].as_i64() != Some(1) && row["is_self"].as_i64() != Some(1) => {}
        _ => return Ok(None),
    }
    statements.push(participant_statement(session, human_id, VOICEPRINT_SOURCE));
    Ok(Some(human_id.to_owned()))
}

fn participant_statement(
    session: &SessionId,
    human_id: &str,
    source: &str,
) -> anlg_db_execute::TransactionStatement {
    statement(
        "INSERT INTO session_participants (id, workspace_id, owner_user_id, session_id, human_id, display_name, source) SELECT ?, s.workspace_id, s.owner_user_id, s.id, h.id, h.name, ? FROM sessions s JOIN humans h ON h.id = ? AND h.deleted_at IS NULL WHERE s.id = ? AND s.deleted_at IS NULL AND (s.locked = 0 OR s.id IN (SELECT value FROM json_each(?))) AND NOT EXISTS (SELECT 1 FROM session_participants p WHERE p.session_id = s.id AND p.human_id = h.id AND p.deleted_at IS NULL)",
        vec![
            json!(uuid::Uuid::new_v4().to_string()),
            json!(source),
            json!(human_id),
            json!(session),
            super::access::param(),
        ],
        None,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hint(kind: &str, word: &str, value: Value) -> Value {
        json!({"id": format!("{word}:{kind}"), "word_id": word, "type": kind, "value": value.to_string()})
    }

    fn word(id: &str, start_ms: i64, channel: i32) -> super::super::model::Word {
        serde_json::from_value(json!({
            "id": id, "text": "hi", "start_ms": start_ms, "end_ms": start_ms + 500, "channel": channel,
        }))
        .unwrap()
    }

    fn speaker_hint(word: &str, speaker: i64) -> Value {
        json!({
            "id": format!("{word}:p"),
            "word_id": word,
            "type": "provider_speaker_index",
            "value": json!({"provider": "soniqo", "channel": 1, "speaker_index": speaker}).to_string(),
        })
    }

    fn identified(
        index: usize,
        name: Option<&str>,
        human: Option<&str>,
    ) -> anlg_listener2_core::IdentifiedSpeaker {
        anlg_listener2_core::IdentifiedSpeaker {
            speaker_index: index,
            name: name.map(str::to_owned),
            human_id: human.map(str::to_owned),
            similarity: 0.8,
            source: if name.is_some() {
                IdentificationSource::TimelineVoiceprint
            } else {
                IdentificationSource::StoredVoiceprint
            },
        }
    }

    #[test]
    fn voice_identities_name_voices_before_the_overlap_vote() {
        let started_at = 1_700_000_000_000;
        let snapshot = super::super::model::Transcript {
            id: "t".into(),
            started_at,
            revision: 0,
            sequence: 0,
            words: vec![
                word("m1", 0, 0),
                word("a", 1_000, 1),
                word("b", 5_000, 1),
                word("c", 9_000, 1),
            ],
            hints: vec![
                speaker_hint("a", 0),
                speaker_hint("b", 1),
                speaker_hint("c", 2),
                // The user put speaker 2 right by hand.
                hint(
                    "user_speaker_assignment",
                    "c",
                    json!({"human_id": "h", "scope": "speaker", "channel": 1, "speaker_index": 2}),
                ),
            ],
        };
        let identification = SpeakerIdentification {
            channel: 1,
            speakers: vec![
                identified(0, Some("Ana"), None),
                identified(1, None, Some("bruno-id")),
                identified(2, Some("Carla"), None),
            ],
            voiceprints: vec![],
        };
        // The timeline lit Ana over speaker 1's words too; the voice identity wins.
        let mut timeline = ActiveSpeakerTimeline::new(started_at);
        timeline.record(started_at, &["Ana".to_string()]);
        timeline.record(started_at + 12_000, &[]);

        let namings = plan(&snapshot, Some(&timeline), Some(&identification));

        assert_eq!(
            namings
                .iter()
                .map(|naming| (
                    naming.speaker_index,
                    naming.anchor.as_str(),
                    naming.who.clone(),
                    naming.source
                ))
                .collect::<Vec<_>>(),
            vec![
                (Some(0), "a", Who::Name("Ana".into()), SOURCE),
                (
                    Some(1),
                    "b",
                    Who::Human("bruno-id".into()),
                    VOICEPRINT_SOURCE
                ),
            ]
        );
    }

    #[test]
    fn hints_carry_remote_names_in_recording_time() {
        let mut timeline = ActiveSpeakerTimeline::new(10_000);
        timeline.exclude("Me Myself");
        timeline.record(10_000, &["Ana".to_string(), "me  myself".to_string()]);
        timeline.record(14_000, &["Bruno".to_string()]);
        timeline.record(18_000, &[]);

        let hints = build_hints(Some(&timeline), 9_000, Vec::new()).unwrap();

        // The user's own lit tile is not a remote name.
        assert_eq!(hints.timeline[0].names, vec!["Ana".to_string()]);
        assert_eq!(hints.timeline[0].start_ms, 1_000);
        assert_eq!(hints.timeline[1].names, vec!["Bruno".to_string()]);
        assert_eq!(hints.timeline[1].start_ms, 5_000);
        assert!(build_hints(None, 0, Vec::new()).is_none());
    }

    async fn db_rows(runtime: &RuntimeHandle, sql: &str) -> Vec<Value> {
        let sql = sql.to_owned();
        runtime
            .submit(move |services| async move {
                services
                    .executor
                    .execute(sql, vec![])
                    .await
                    .map_err(failure)
            })
            .unwrap()
            .receive()
            .await
            .unwrap()
    }

    #[tokio::test]
    async fn contact_voiceprints_are_learned_matched_and_forgotten_with_the_contact() {
        let directory = tempfile::tempdir().unwrap();
        let (runtime, ready) = RuntimeHandle::start(desktop_runtime::Profile {
            database: directory.path().join("voices.sqlite"),
        })
        .unwrap();
        ready.receive().await.unwrap();
        let me = runtime
            .submit(|services| async move {
                crate::workspace::contacts::me::ensure(services.db.pool()).await
            })
            .unwrap()
            .receive()
            .await
            .unwrap();
        let print = |value: f32| {
            let mut embedding = vec![0.0f32; VOICEPRINT_DIMENSION];
            embedding[0] = value;
            serde_json::to_string(&embedding).unwrap()
        };
        db_rows(
            &runtime,
            &format!(
                "INSERT INTO sessions (id, owner_user_id, title) VALUES ('s', 'owner', 'Call');
                 INSERT INTO humans (id, owner_user_id, name) VALUES ('ana', 'owner', 'Ana'), ('bruno', 'owner', 'Bruno'), ('carla', 'owner', 'Carla'), ('gone', 'owner', 'Gone');
                 UPDATE humans SET deleted_at = 'now' WHERE id = 'gone';
                 INSERT INTO session_participants (id, owner_user_id, session_id, human_id, display_name, source) VALUES ('p1', 'owner', 's', 'ana', 'Ana', 'manual'), ('p2', 'owner', 's', 'carla', 'Carla', 'excluded');
                 INSERT INTO contact_voiceprints (human_id, model, embedding_json, sample_count) VALUES ('ana', '{VOICEPRINT_MODEL}', '{0}', 1), ('bruno', '{VOICEPRINT_MODEL}', '{0}', 1), ('carla', '{VOICEPRINT_MODEL}', '{0}', 1), ('gone', '{VOICEPRINT_MODEL}', '{0}', 1), ('{me}', '{VOICEPRINT_MODEL}', '{0}', 1), ('old', 'another-model', '{0}', 1);",
                print(1.0)
            ),
        )
        .await;

        let session = SessionId("s".into());
        let id = session.clone();
        let loaded = runtime
            .submit(move |services| async move { stored_voiceprints(&services, &id).await })
            .unwrap()
            .receive()
            .await
            .unwrap();
        // The note's participant first; never the user, a removed participant or a deleted contact.
        assert_eq!(
            loaded
                .iter()
                .map(|voiceprint| (voiceprint.human_id.as_str(), voiceprint.participant))
                .collect::<Vec<_>>(),
            vec![("ana", true), ("bruno", false)]
        );

        let heard = anlg_listener2_core::MeetingVoiceprint {
            name: "Ana".into(),
            embedding: serde_json::from_str(&print(1.0)).unwrap(),
            seconds: 6.5,
            spans: 3,
        };
        runtime
            .submit(move |services| async move {
                let mut statements = Vec::new();
                learn_voiceprint(&services, "ana", &heard, &mut statements).await?;
                learn_voiceprint(&services, "bruno-new", &heard, &mut statements).await?;
                commit(&services, statements).await
            })
            .unwrap()
            .receive()
            .await
            .unwrap();
        let learned = db_rows(
            &runtime,
            "SELECT human_id, sample_count, seconds FROM contact_voiceprints WHERE human_id IN ('ana', 'bruno-new') ORDER BY human_id",
        )
        .await;
        assert_eq!(learned[0]["sample_count"], 2);
        assert_eq!(learned[0]["seconds"], 6.5);
        assert_eq!(learned[1]["sample_count"], 1);

        runtime
            .submit(|services| async move {
                crate::workspace::contacts::ops::apply(
                    services.db.pool(),
                    crate::workspace::contacts::ops::Write::Delete(
                        crate::workspace::contacts::ops::Kind::Human,
                        "ana".into(),
                    ),
                )
                .await
            })
            .unwrap()
            .receive()
            .await
            .unwrap();
        assert!(
            db_rows(
                &runtime,
                "SELECT 1 FROM contact_voiceprints WHERE human_id = 'ana'"
            )
            .await
            .is_empty()
        );
    }

    #[test]
    fn stored_voiceprints_alone_are_worth_sending() {
        let stored = StoredVoiceprint {
            human_id: "h".into(),
            name: "Ana".into(),
            embedding: vec![1.0; VOICEPRINT_DIMENSION],
            participant: true,
        };
        let hints = build_hints(None, 0, vec![stored.clone()]).unwrap();
        assert!(hints.timeline.is_empty());
        assert_eq!(hints.voiceprints, vec![stored]);
    }

    #[test]
    fn a_contact_voiceprint_is_a_running_average_that_slowly_follows_the_voice() {
        let close =
            |left: &[f32], right: &[f32]| left.iter().zip(right).all(|(a, b)| (a - b).abs() < 1e-4);
        // The first meeting is the voiceprint.
        assert!(close(
            &updated_voiceprint(None, &[3.0, 4.0]).unwrap(),
            &[0.6, 0.8]
        ));
        // After one earlier meeting, both count the same.
        let half = std::f32::consts::FRAC_1_SQRT_2;
        assert!(close(
            &updated_voiceprint(Some((&[1.0, 0.0], 1)), &[0.0, 1.0]).unwrap(),
            &[half, half]
        ));
        // A long history moves little, but never stops moving.
        let settled = updated_voiceprint(Some((&[1.0, 0.0], 500)), &[0.0, 1.0]).unwrap();
        assert!(settled[1] > 0.04 && settled[1] < 0.06);
        // A print from another model is replaced; silence teaches nothing.
        assert!(close(
            &updated_voiceprint(Some((&[1.0, 0.0, 0.0], 3)), &[0.0, 2.0]).unwrap(),
            &[0.0, 1.0]
        ));
        assert!(updated_voiceprint(None, &[0.0, 0.0]).is_none());
    }

    #[test]
    fn manual_assignments_keep_their_voices_out_of_automatic_naming() {
        let speaker_of: HashMap<&str, Option<i32>> =
            [("w1", Some(0)), ("w2", Some(1)), ("w3", Some(2))].into();
        let hints = vec![
            hint(
                "user_speaker_assignment",
                "w1",
                json!({"human_id": "h", "scope": "speaker", "channel": 1, "speaker_index": 0}),
            ),
            hint(
                "user_speaker_assignment",
                "w3",
                json!({"human_id": "h", "scope": "segment", "word_ids": ["w3"]}),
            ),
            // The microphone's assignment says nothing about remote voices.
            hint(
                "user_speaker_assignment",
                "m1",
                json!({"human_id": "me", "scope": "speaker", "channel": 0, "speaker_index": null}),
            ),
            hint(
                "automatic_speaker_assignment",
                "w2",
                json!({"human_id": "x", "scope": "speaker", "channel": 1, "speaker_index": 1}),
            ),
        ];
        let Manual::Voices(voices) = manual_voices(&hints, &speaker_of) else {
            panic!("the channel was not assigned by hand");
        };
        assert_eq!(voices, HashSet::from([Some(0), Some(2)]));

        let whole = vec![hint(
            "user_speaker_assignment",
            "w1",
            json!({"human_id": "h", "scope": "speaker", "channel": 1, "speaker_index": null}),
        )];
        assert!(matches!(
            manual_voices(&whole, &speaker_of),
            Manual::Channel
        ));
    }
}
