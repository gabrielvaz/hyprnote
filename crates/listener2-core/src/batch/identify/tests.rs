use super::*;

const ANA: [f32; 4] = [1.0, 0.0, 0.0, 0.0];
const BRUNO: [f32; 4] = [0.0, 1.0, 0.0, 0.0];
const CARLA: [f32; 4] = [0.0, 0.0, 1.0, 0.0];

fn near(base: [f32; 4], noise: f32) -> Vec<f32> {
    let mut vector = base.to_vec();
    vector[3] += noise;
    vector
}

fn run(start_ms: i64, end_ms: i64, names: &[&str]) -> ShownSpeakers {
    ShownSpeakers {
        start_ms,
        end_ms,
        names: names.iter().map(|name| name.to_string()).collect(),
    }
}

fn shown(name: &str, embedding: [f32; 4]) -> Candidate {
    Candidate {
        identity: Identity::Shown {
            name: name.to_string(),
        },
        embedding: embedding.to_vec(),
    }
}

fn stored(human_id: &str, embedding: Vec<f32>, participant: bool) -> Candidate {
    Candidate {
        identity: Identity::Stored {
            human_id: human_id.to_string(),
            participant,
        },
        embedding: unit(&embedding).unwrap(),
    }
}

/// Pieces of `(start_s, end_s, speaker)`, one word each.
fn pieces_of_speakers(spec: &[(i64, i64, Option<usize>)]) -> Vec<Piece> {
    spec.iter()
        .enumerate()
        .map(|(index, (start, end, speaker))| Piece {
            start_ms: start * 1000,
            end_ms: end * 1000,
            speaker: *speaker,
            words: index..index + 1,
        })
        .collect()
}

fn relabelled(
    pieces: &[Piece],
    embeddings: &[Option<Vec<f32>>],
    candidates: &[Candidate],
) -> Option<(Vec<Option<usize>>, Vec<IdentifiedSpeaker>)> {
    let plan = plan(pieces, embeddings, candidates)?;
    Some(relabel(pieces, &plan, candidates, pieces.len()))
}

#[test]
fn clean_spans_keep_single_name_speech_trimmed_for_the_indicator_lag() {
    let speech = speech_spans(&[
        WordSpan {
            start_ms: 0,
            end_ms: 4_000,
            speaker: Some(0),
        },
        // Within the speech gap: one stretch with the word before.
        WordSpan {
            start_ms: 4_200,
            end_ms: 6_000,
            speaker: Some(0),
        },
        WordSpan {
            start_ms: 20_000,
            end_ms: 21_000,
            speaker: Some(1),
        },
    ]);
    assert_eq!(speech, vec![(0, 6_000), (20_000, 21_000)]);

    let timeline = [
        run(1_000, 5_000, &["Ana Souza"]),
        // Two tiles lit: nobody's clean audio.
        run(5_000, 9_000, &["Ana Souza", "Bruno"]),
        // Speech under the run is too short once trimmed.
        run(19_500, 21_500, &["Bruno"]),
        run(30_000, 40_000, &["Carla"]),
    ];
    let spans = clean_spans(&timeline, &speech);

    assert_eq!(
        spans.get("ana souza"),
        Some(&("Ana Souza".to_string(), vec![(1_300, 4_700)]))
    );
    assert!(!spans.contains_key("bruno"));
    // Carla's tile lit over silence on the remote channel.
    assert!(!spans.contains_key("carla"));
}

#[test]
fn long_clean_runs_are_embedded_in_pieces() {
    let speech = vec![(0, 25_000)];
    let spans = clean_spans(&[run(0, 25_000, &["Ana"])], &speech);
    let (_, list) = &spans["ana"];
    assert_eq!(list.len(), 3);
    assert!(list.iter().all(|(start, end)| end - start <= MAX_PIECE_MS));
    assert_eq!(
        list.iter().map(|(start, end)| end - start).sum::<i64>(),
        24_400
    );
}

#[test]
fn a_meeting_voiceprint_needs_enough_clean_audio_and_drops_mislabelled_spans() {
    // One short span is not enough...
    assert!(meeting_voiceprint(&[(ANA.to_vec(), 2_000)]).is_none());
    // ...one long one is.
    assert!(meeting_voiceprint(&[(ANA.to_vec(), 4_500)]).is_some());

    let (voiceprint, seconds, spans) = meeting_voiceprint(&[
        (near(ANA, 0.1), 2_000),
        (near(ANA, -0.1), 2_000),
        (near(ANA, 0.0), 2_000),
        // The tile was lit while someone else spoke.
        (BRUNO.to_vec(), 2_000),
    ])
    .unwrap();
    assert_eq!(spans, 3);
    assert_eq!(seconds, 6.0);
    assert!(similarity(&voiceprint, &ANA) > 0.99);
}

#[test]
fn two_speakers_who_are_one_person_are_merged_and_named() {
    let pieces = pieces_of_speakers(&[(0, 5, Some(0)), (5, 9, Some(1)), (9, 14, Some(2))]);
    let embeddings = vec![
        Some(near(ANA, 0.2)),
        Some(near(BRUNO, 0.1)),
        // The diarizer split Ana in two.
        Some(near(ANA, -0.2)),
    ];
    let candidates = [shown("Ana", ANA), shown("Bruno", BRUNO)];

    let (words, speakers) = relabelled(&pieces, &embeddings, &candidates).unwrap();

    assert_eq!(words, vec![Some(0), Some(1), Some(0)]);
    assert_eq!(speakers.len(), 2);
    assert_eq!(speakers[0].speaker_index, 0);
    assert_eq!(speakers[0].name.as_deref(), Some("Ana"));
    assert_eq!(speakers[0].source, IdentificationSource::TimelineVoiceprint);
    assert_eq!(speakers[1].name.as_deref(), Some("Bruno"));
}

#[test]
fn a_speaker_who_was_two_people_is_split() {
    // The diarizer folded Ana and Bruno into speaker 0; Ana dominates its centroid.
    let pieces = pieces_of_speakers(&[(0, 8, Some(0)), (8, 12, Some(0)), (12, 20, Some(0))]);
    let embeddings = vec![
        Some(near(ANA, 0.1)),
        Some(near(BRUNO, 0.1)),
        Some(near(ANA, 0.0)),
    ];
    let candidates = [shown("Ana", ANA), shown("Bruno", BRUNO)];

    let (words, speakers) = relabelled(&pieces, &embeddings, &candidates).unwrap();

    assert_eq!(words, vec![Some(0), Some(1), Some(0)]);
    assert_eq!(
        speakers
            .iter()
            .map(|speaker| speaker.name.as_deref())
            .collect::<Vec<_>>(),
        vec![Some("Ana"), Some("Bruno")]
    );
}

#[test]
fn short_or_unclear_turns_keep_their_speaker_and_unknown_voices_stay_unnamed() {
    let pieces = pieces_of_speakers(&[
        (0, 6, Some(0)),
        // Too short to judge alone: follows its speaker.
        (6, 7, Some(0)),
        // Nobody the meeting knows.
        (7, 12, Some(1)),
        // Between Ana and Bruno: no clear winner.
        (12, 16, Some(2)),
    ]);
    let embeddings = vec![
        Some(near(ANA, 0.0)),
        Some(BRUNO.to_vec()),
        Some(CARLA.to_vec()),
        Some(vec![0.7, 0.7, 0.0, 0.0]),
    ];
    let candidates = [shown("Ana", ANA), shown("Bruno", BRUNO)];

    let (words, speakers) = relabelled(&pieces, &embeddings, &candidates).unwrap();

    assert_eq!(words, vec![Some(0), Some(0), Some(1), Some(2)]);
    assert_eq!(speakers.len(), 1);
    assert_eq!(speakers[0].name.as_deref(), Some("Ana"));
}

#[test]
fn nothing_identified_leaves_the_diarization_alone() {
    let pieces = pieces_of_speakers(&[(0, 5, Some(0)), (5, 9, Some(1))]);
    let embeddings = vec![Some(CARLA.to_vec()), None];
    assert!(plan(&pieces, &embeddings, &[shown("Ana", ANA)]).is_none());
    assert!(plan(&pieces, &embeddings, &[]).is_none());
}

#[test]
fn stored_voiceprints_name_what_the_timeline_cannot_with_stricter_bars() {
    let pieces = pieces_of_speakers(&[(0, 5, Some(0)), (5, 10, Some(1)), (10, 15, Some(2))]);
    let embeddings = vec![
        Some(near(ANA, 0.0)),
        // 0.64 to Bruno's stored print: enough for a participant...
        Some(vec![0.0, 0.0, 0.64, 0.768]),
        // ...but not for a contact who is not on the note.
        Some(vec![0.0, 0.64, 0.0, 0.768]),
    ];
    let candidates = [
        shown("Ana", ANA),
        stored("bruno-id", CARLA.to_vec(), true),
        stored("carla-id", BRUNO.to_vec(), false),
    ];

    let (words, speakers) = relabelled(&pieces, &embeddings, &candidates).unwrap();

    assert_eq!(words, vec![Some(0), Some(1), Some(2)]);
    assert_eq!(speakers.len(), 2);
    assert_eq!(speakers[0].name.as_deref(), Some("Ana"));
    assert_eq!(speakers[1].human_id.as_deref(), Some("bruno-id"));
    assert_eq!(speakers[1].source, IdentificationSource::StoredVoiceprint);
}

#[test]
fn stored_matches_must_be_unambiguous() {
    let pieces = pieces_of_speakers(&[(0, 5, Some(0))]);
    let embeddings = vec![Some(vec![0.72, 0.69, 0.0, 0.0])];
    let candidates = [
        stored("a", ANA.to_vec(), true),
        stored("b", BRUNO.to_vec(), true),
    ];
    assert!(plan(&pieces, &embeddings, &candidates).is_none());

    // Two stored prints of one contact do not compete with each other.
    let candidates = [
        stored("a", ANA.to_vec(), true),
        stored("a", near(ANA, 0.1), true),
    ];
    let (words, speakers) = relabelled(&pieces, &[Some(near(ANA, 0.05))], &candidates).unwrap();
    assert_eq!(words, vec![Some(0)]);
    assert_eq!(speakers[0].human_id.as_deref(), Some("a"));
}

#[test]
fn stored_prints_of_people_the_timeline_covered_are_left_out() {
    let meeting = [MeetingVoiceprint {
        name: "Ana  Souza".to_string(),
        embedding: ANA.to_vec(),
        seconds: 5.0,
        spans: 2,
    }];
    let stored = [
        StoredVoiceprint {
            human_id: "ana".to_string(),
            name: "ana souza".to_string(),
            embedding: ANA.to_vec(),
            participant: true,
        },
        StoredVoiceprint {
            human_id: "bruno".to_string(),
            name: "Bruno".to_string(),
            embedding: BRUNO.to_vec(),
            participant: false,
        },
    ];
    let list = candidates(&meeting, &stored);
    assert_eq!(list.len(), 2);
    assert_eq!(
        list[1].identity,
        Identity::Stored {
            human_id: "bruno".to_string(),
            participant: false
        }
    );
}

#[test]
fn turns_split_at_pauses_speaker_changes_and_length() {
    let word = |start_ms, end_ms, speaker| WordSpan {
        start_ms,
        end_ms,
        speaker,
    };
    let words = [
        word(0, 500, Some(0)),
        word(600, 1_000, Some(0)),
        // A long pause.
        word(3_000, 3_500, Some(0)),
        word(3_600, 4_000, Some(1)),
    ];
    let split = pieces(&words);
    assert_eq!(
        split
            .iter()
            .map(|piece| (
                piece.start_ms,
                piece.end_ms,
                piece.speaker,
                piece.words.clone()
            ))
            .collect::<Vec<_>>(),
        vec![
            (0, 1_000, Some(0), 0..2),
            (3_000, 3_500, Some(0), 2..3),
            (3_600, 4_000, Some(1), 3..4),
        ]
    );

    let monologue: Vec<WordSpan> = (0..30)
        .map(|second| word(second * 1_000, second * 1_000 + 900, Some(0)))
        .collect();
    let split = pieces(&monologue);
    assert!(split.len() >= 3);
    assert!(
        split
            .iter()
            .all(|piece| piece.duration_ms() <= MAX_PIECE_MS + 1_000)
    );
}

#[test]
fn the_outcome_is_taken_out_of_the_response_metadata() {
    let mut response = batch::Response {
        metadata: serde_json::json!({"other": 1}),
        results: batch::Results { channels: vec![] },
    };
    let identification = SpeakerIdentification {
        channel: 1,
        speakers: vec![IdentifiedSpeaker {
            speaker_index: 0,
            name: Some("Ana".to_string()),
            human_id: None,
            similarity: 0.8,
            source: IdentificationSource::TimelineVoiceprint,
        }],
        voiceprints: vec![],
    };
    apply(&mut response, &[], identification.clone());
    assert_eq!(
        SpeakerIdentification::take_from(&mut response),
        Some(identification)
    );
    assert_eq!(response.metadata, serde_json::json!({"other": 1}));
}
