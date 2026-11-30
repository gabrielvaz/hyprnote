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

use std::{
    collections::{BTreeMap, HashMap, HashSet},
    sync::{LazyLock, Mutex, PoisonError},
    time::Duration,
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
const HINT_SUFFIX: &str = ":automatic_speaker_assignment:active_speaker";
/// Transcript start times before this are not wall-clock epoch milliseconds (imports use 0).
const MIN_EPOCH_MS: i64 = 1_000_000_000_000;

static TIMELINES: LazyLock<Mutex<HashMap<String, ActiveSpeakerTimeline>>> =
    LazyLock::new(Mutex::default);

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

/// One remote voice to name in one transcript.
struct Naming {
    speaker_index: Option<i32>,
    anchor: String,
    name: String,
}

/// Names the note's remote voices from its recording's timeline. Returns how many voices were
/// named. Without a timeline, or when nothing is settled, nothing is written.
pub async fn name_remote_speakers(runtime: &RuntimeHandle, session: SessionId) -> Result<usize> {
    let memory = snapshot(&session);
    let id = session.clone();
    let named = runtime
        .submit(move |services| async move {
            for _ in 0..3 {
                match name_once(&services, &id, memory.clone()).await {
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
) -> Result<usize> {
    let mut statements = Vec::new();
    let timeline = match memory {
        Some(timeline) if !timeline.runs.is_empty() => {
            statements.push(persist_statement(session, &timeline)?);
            timeline.sanitized()
        }
        Some(_) => return Ok(0),
        None => match stored(services, session).await? {
            Some(timeline) => timeline,
            None => return Ok(0),
        },
    };
    if timeline.runs.is_empty() {
        return commit(services, statements).await.map(|_| 0);
    }

    let rows = services
        .executor
        .execute(
            "SELECT id FROM transcripts WHERE session_id = ? AND deleted_at IS NULL".into(),
            vec![json!(session)],
        )
        .await
        .map_err(failure)?;
    let mut transcripts = Vec::new();
    for row in rows {
        let Some(id) = row["id"].as_str() else {
            continue;
        };
        // A transcript that cannot be read (malformed, over the limit) keeps its labels.
        let Ok(snapshot) = store::load(services, id.into()).await else {
            continue;
        };
        let namings = plan(&snapshot, &timeline);
        if !namings.is_empty() || has_own_hints(&snapshot) {
            transcripts.push((snapshot, namings));
        }
    }
    if transcripts.is_empty() {
        return commit(services, statements).await.map(|_| 0);
    }

    // One person per distinct name, found among the note's people or the workspace's, else new.
    let mut humans: BTreeMap<String, Option<String>> = BTreeMap::new();
    for (_, namings) in &transcripts {
        for naming in namings {
            let key = name_key(&naming.name);
            if humans.contains_key(&key) {
                continue;
            }
            let human = resolve_human(services, session, &naming.name, &mut statements).await?;
            humans.insert(key, human);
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
            let Some(Some(human_id)) = humans.get(&name_key(&naming.name)) else {
                continue;
            };
            let value = json!({
                "human_id": human_id,
                "scope": "speaker",
                "channel": REMOTE_CHANNEL,
                "speaker_index": naming.speaker_index,
                "source": SOURCE,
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

/// The voices of one transcript this timeline names, skipping any a person assigned by hand.
fn plan(snapshot: &super::model::Transcript, timeline: &ActiveSpeakerTimeline) -> Vec<Naming> {
    if snapshot.started_at < MIN_EPOCH_MS {
        return Vec::new();
    }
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
        "active-speaker naming plan"
    );
    named
        .into_iter()
        .filter(|cluster| match &manual {
            Manual::Channel => false,
            Manual::Voices(voices) => !voices.contains(&cluster.speaker_index),
        })
        .filter_map(|cluster| {
            let anchor = input.words.iter().find(|word| {
                word.channel == REMOTE_CHANNEL && word.speaker_index == cluster.speaker_index
            })?;
            Some(Naming {
                speaker_index: cluster.speaker_index,
                anchor: anchor.id.clone(),
                name: cluster.name,
            })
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
    statements.push(statement(
        "INSERT INTO session_participants (id, workspace_id, owner_user_id, session_id, human_id, display_name, source) SELECT ?, s.workspace_id, s.owner_user_id, s.id, h.id, h.name, ? FROM sessions s JOIN humans h ON h.id = ? AND h.deleted_at IS NULL WHERE s.id = ? AND s.deleted_at IS NULL AND (s.locked = 0 OR s.id IN (SELECT value FROM json_each(?))) AND NOT EXISTS (SELECT 1 FROM session_participants p WHERE p.session_id = s.id AND p.human_id = h.id AND p.deleted_at IS NULL)",
        vec![
            json!(uuid::Uuid::new_v4().to_string()),
            json!(SOURCE),
            json!(human_id),
            json!(session),
            super::access::param(),
        ],
        None,
    ));
    Ok(Some(human_id))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hint(kind: &str, word: &str, value: Value) -> Value {
        json!({"id": format!("{word}:{kind}"), "word_id": word, "type": kind, "value": value.to_string()})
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
