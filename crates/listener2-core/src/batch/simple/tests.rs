use std::future::{Future, pending};
use std::path::Path;
use std::pin::Pin;
use std::sync::Arc;
use std::time::Duration;

use axum::{Router, extract::State, http::StatusCode};
use owhisper_client::BatchSttAdapter;
use owhisper_interface::batch::Response;
use tokio::sync::Notify;

use anlg_transcribe_core::TARGET_SAMPLE_RATE;

use super::super::BatchParams;
use super::*;

#[derive(Clone, Default)]
struct HangingHttpAdapter;

impl BatchSttAdapter for HangingHttpAdapter {
    fn provider_name(&self) -> &'static str {
        "hanging-http"
    }

    fn is_supported_languages(
        &self,
        _languages: &[anlg_language::Language],
        _model: Option<&str>,
    ) -> bool {
        true
    }

    fn transcribe_file<'a, P: AsRef<Path> + Send + 'a>(
        &'a self,
        client: &'a reqwest_middleware::ClientWithMiddleware,
        api_base: &'a str,
        _api_key: &'a str,
        _params: &'a owhisper_interface::ListenParams,
        _file_path: P,
    ) -> Pin<
        Box<dyn Future<Output = std::result::Result<Response, owhisper_client::Error>> + Send + 'a>,
    > {
        Box::pin(async move {
            client.post(api_base).body("audio").send().await?;
            panic!("hanging provider unexpectedly responded");
        })
    }
}

static SEGMENT_UPLOADS: std::sync::Mutex<Vec<String>> = std::sync::Mutex::new(Vec::new());

#[derive(Clone, Default)]
struct RecordingAdapter;

impl BatchSttAdapter for RecordingAdapter {
    fn provider_name(&self) -> &'static str {
        "recording"
    }

    fn is_supported_languages(
        &self,
        _languages: &[anlg_language::Language],
        _model: Option<&str>,
    ) -> bool {
        true
    }

    fn transcribe_file<'a, P: AsRef<Path> + Send + 'a>(
        &'a self,
        _client: &'a reqwest_middleware::ClientWithMiddleware,
        _api_base: &'a str,
        _api_key: &'a str,
        _params: &'a owhisper_interface::ListenParams,
        file_path: P,
    ) -> Pin<
        Box<dyn Future<Output = std::result::Result<Response, owhisper_client::Error>> + Send + 'a>,
    > {
        let path = file_path.as_ref().to_path_buf();
        Box::pin(async move {
            let mut uploads = SEGMENT_UPLOADS.lock().unwrap();
            let index = uploads.len();
            uploads.push(path.to_string_lossy().into_owned());

            Ok(Response {
                metadata: serde_json::json!({ "provider": "recording" }),
                results: owhisper_interface::batch::Results {
                    channels: vec![owhisper_interface::batch::Channel {
                        alternatives: vec![owhisper_interface::batch::Alternatives {
                            transcript: format!("segment {index}"),
                            confidence: 1.0,
                            words: vec![owhisper_interface::batch::Word {
                                word: format!("segment{index}"),
                                start: 0.25,
                                end: 0.75,
                                confidence: 1.0,
                                channel: 0,
                                speaker: None,
                                punctuated_word: None,
                            }],
                        }],
                    }],
                },
            })
        })
    }
}

static RATE_LIMITED_CALLS: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
const RATE_LIMITED_FAILURES: usize = 2;

#[derive(Clone, Default)]
struct RateLimitedAdapter;

impl BatchSttAdapter for RateLimitedAdapter {
    fn provider_name(&self) -> &'static str {
        "rate-limited"
    }

    fn is_supported_languages(
        &self,
        _languages: &[anlg_language::Language],
        _model: Option<&str>,
    ) -> bool {
        true
    }

    fn transcribe_file<'a, P: AsRef<Path> + Send + 'a>(
        &'a self,
        _client: &'a reqwest_middleware::ClientWithMiddleware,
        _api_base: &'a str,
        _api_key: &'a str,
        _params: &'a owhisper_interface::ListenParams,
        _file_path: P,
    ) -> Pin<
        Box<dyn Future<Output = std::result::Result<Response, owhisper_client::Error>> + Send + 'a>,
    > {
        Box::pin(async move {
            let call = RATE_LIMITED_CALLS.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            if call < RATE_LIMITED_FAILURES {
                return Err(owhisper_client::Error::UnexpectedStatus {
                    status: reqwest_middleware::reqwest::StatusCode::TOO_MANY_REQUESTS,
                    body: r#"{"error":{"code":429,"status":"RESOURCE_EXHAUSTED","details":[{"@type":"type.googleapis.com/google.rpc.RetryInfo","retryDelay":"7s"}]}}"#.to_string(),
                });
            }

            Ok(Response {
                metadata: serde_json::json!({ "provider": "rate-limited" }),
                results: owhisper_interface::batch::Results {
                    channels: vec![owhisper_interface::batch::Channel {
                        alternatives: vec![owhisper_interface::batch::Alternatives {
                            transcript: "recovered".to_string(),
                            confidence: 1.0,
                            words: vec![],
                        }],
                    }],
                },
            })
        })
    }
}

#[derive(Clone)]
struct HangingProviderState {
    request_started: Arc<Notify>,
    request_cancelled: Arc<Notify>,
}

struct NotifyOnDrop(Arc<Notify>);

impl Drop for NotifyOnDrop {
    fn drop(&mut self) {
        self.0.notify_one();
    }
}

async fn hanging_provider(State(state): State<HangingProviderState>) -> StatusCode {
    let _cancelled = NotifyOnDrop(state.request_cancelled.clone());
    state.request_started.notify_one();
    pending::<()>().await;
    StatusCode::OK
}

fn write_test_wav(path: &Path) {
    let spec = hound::WavSpec {
        channels: 1,
        sample_rate: TARGET_SAMPLE_RATE,
        bits_per_sample: 32,
        sample_format: hound::SampleFormat::Float,
    };
    let mut writer = hound::WavWriter::create(path, spec).unwrap();
    writer.write_sample(0.0f32).unwrap();
    writer.finalize().unwrap();
}

fn write_test_wav_samples(path: &Path, samples: usize) {
    let spec = hound::WavSpec {
        channels: 1,
        sample_rate: TARGET_SAMPLE_RATE,
        bits_per_sample: 32,
        sample_format: hound::SampleFormat::Float,
    };
    let mut writer = hound::WavWriter::create(path, spec).unwrap();
    for _ in 0..samples {
        writer.write_sample(0.0f32).unwrap();
    }
    writer.finalize().unwrap();
}

#[test]
fn direct_timeout_scales_with_audio_duration_and_is_bounded() {
    assert_eq!(
        direct_batch_timeout_for_audio(None),
        DIRECT_BATCH_TIMEOUT_FLOOR
    );
    assert_eq!(
        direct_batch_timeout_for_audio(Some(Duration::from_secs(60 * 60))),
        Duration::from_secs(2 * 60 * 60 + 5 * 60)
    );
    assert_eq!(
        direct_batch_timeout_for_audio(Some(Duration::from_secs(24 * 60 * 60))),
        DIRECT_BATCH_TIMEOUT_CEILING
    );
}

#[test]
fn segments_only_when_a_provider_limit_is_exceeded() {
    let source = tempfile::Builder::new().suffix(".wav").tempfile().unwrap();
    write_test_wav_samples(source.path(), TARGET_SAMPLE_RATE as usize);
    let path = source.path().to_str().unwrap();
    let size = std::fs::metadata(source.path()).unwrap().len();
    let limit = |max_bytes, max_duration| {
        Some(owhisper_client::BatchUploadLimit {
            max_bytes,
            max_duration,
        })
    };

    assert_eq!(segment_plan(path, None, None), None);
    assert_eq!(
        segment_plan(path, None, limit(size, Duration::from_secs(60))),
        None
    );
    assert_eq!(
        segment_plan(path, None, limit(size - 1, Duration::from_secs(60))),
        Some(Duration::from_secs(60))
    );
    assert_eq!(
        segment_plan(
            path,
            Some(Duration::from_secs(61)),
            limit(size, Duration::from_secs(60))
        ),
        Some(Duration::from_secs(60))
    );
}

#[test]
fn openai_diarize_splits_below_the_shared_openai_duration_cap() {
    let source = tempfile::Builder::new().suffix(".wav").tempfile().unwrap();
    write_test_wav_samples(source.path(), TARGET_SAMPLE_RATE as usize);
    let path = source.path().to_str().unwrap();
    let size = std::fs::metadata(source.path()).unwrap().len();
    let diarize = owhisper_client::AdapterKind::OpenAI
        .batch_upload_limit(Some("gpt-4o-transcribe-diarize"))
        .unwrap();
    let transcribe = owhisper_client::AdapterKind::OpenAI
        .batch_upload_limit(Some("gpt-4o-transcribe"))
        .unwrap();
    let meeting = Some(Duration::from_secs_f64(1500.012));

    assert!(
        size < transcribe.max_bytes,
        "fixture must be size-eligible so duration is the trigger"
    );
    assert_eq!(
        segment_plan(path, Some(Duration::from_secs(1450)), Some(transcribe)),
        None
    );
    assert_eq!(
        segment_plan(path, Some(Duration::from_secs(1450)), Some(diarize)),
        Some(diarize.max_duration)
    );
    assert_eq!(
        segment_plan(path, meeting, Some(diarize)),
        Some(diarize.max_duration)
    );
    assert!(diarize.max_duration < Duration::from_secs(1400));
}

#[test]
fn merges_segment_transcripts_onto_a_single_timeline() {
    let segment = |transcript: &str, start: f64| Response {
        metadata: serde_json::json!({ "provider": "openrouter" }),
        results: owhisper_interface::batch::Results {
            channels: vec![owhisper_interface::batch::Channel {
                alternatives: vec![owhisper_interface::batch::Alternatives {
                    transcript: transcript.to_string(),
                    confidence: 1.0,
                    words: vec![owhisper_interface::batch::Word {
                        word: transcript.to_string(),
                        start,
                        end: start + 0.5,
                        confidence: 1.0,
                        channel: 0,
                        speaker: None,
                        punctuated_word: None,
                    }],
                }],
            }],
        },
    };

    let merged = merge_segment_responses(
        vec![segment("first", 1.0), segment("second", 2.0)],
        Duration::from_secs(600),
    );

    let alternative = &merged.results.channels[0].alternatives[0];
    assert_eq!(alternative.transcript, "first second");
    assert_eq!(alternative.words[0].start, 1.0);
    assert_eq!(alternative.words[1].start, 602.0);
    assert_eq!(alternative.words[1].end, 602.5);
    assert_eq!(merged.metadata["provider"], "openrouter");
}

#[test]
fn keeps_diarized_segment_speakers_distinct() {
    let segment = |label: &str, speaker: usize, start: f64| Response {
        metadata: serde_json::json!({
            "speaker_labels": [label],
            "speaker_segments": [{
                "speaker": label,
                "start": start,
                "end": start + 0.5,
            }],
        }),
        results: owhisper_interface::batch::Results {
            channels: vec![owhisper_interface::batch::Channel {
                alternatives: vec![owhisper_interface::batch::Alternatives {
                    transcript: label.to_string(),
                    confidence: 1.0,
                    words: vec![owhisper_interface::batch::Word {
                        word: label.to_string(),
                        start,
                        end: start + 0.5,
                        confidence: 1.0,
                        channel: 0,
                        speaker: Some(speaker),
                        punctuated_word: None,
                    }],
                }],
            }],
        },
    };

    let merged = merge_segment_responses(
        vec![segment("speaker_a", 0, 1.0), segment("speaker_b", 0, 2.0)],
        Duration::from_secs(600),
    );

    let alternative = &merged.results.channels[0].alternatives[0];
    assert_eq!(alternative.words[0].speaker, Some(0));
    assert_eq!(alternative.words[1].speaker, Some(1));
    assert_eq!(
        merged.metadata["speaker_labels"],
        serde_json::json!(["speaker_a", "speaker_b"])
    );
    assert_eq!(merged.metadata["speaker_segments"][0]["start"], 1.0);
    assert_eq!(merged.metadata["speaker_segments"][1]["start"], 602.0);
}

#[tokio::test]
async fn oversized_audio_is_uploaded_one_segment_at_a_time() {
    SEGMENT_UPLOADS.lock().unwrap().clear();
    let source = tempfile::Builder::new().suffix(".wav").tempfile().unwrap();
    write_test_wav_samples(source.path(), TARGET_SAMPLE_RATE as usize * 3);
    let size = std::fs::metadata(source.path()).unwrap().len();

    let params = BatchParams {
        session_id: "segment-test".to_string(),
        provider: super::super::BatchProvider::OpenRouter,
        file_path: source.path().to_string_lossy().into_owned(),
        model: None,
        base_url: "https://openrouter.ai/api/v1".to_string(),
        api_key: "test".to_string(),
        languages: vec![anlg_language::ISO639::En.into()],
        keywords: vec![],
        num_speakers: None,
        min_speakers: None,
        max_speakers: None,
        known_speakers: vec![],
        speaker_identification: None,
    };

    let output = run_direct_batch::<RecordingAdapter>(
        "recording",
        params,
        owhisper_interface::ListenParams::default(),
        Some(owhisper_client::BatchUploadLimit {
            max_bytes: size - 1,
            max_duration: Duration::from_secs(1),
        }),
    )
    .await
    .unwrap();

    let uploads = SEGMENT_UPLOADS.lock().unwrap().clone();
    assert_eq!(uploads.len(), 3, "3s of audio in 1s segments");
    for upload in &uploads {
        assert!(upload.ends_with(".mp3"), "segment was not re-encoded");
        assert!(!std::path::Path::new(upload).exists(), "segment leaked");
    }

    let alternative = &output.response.results.channels[0].alternatives[0];
    assert_eq!(alternative.transcript, "segment 0 segment 1 segment 2");
    assert_eq!(alternative.words[0].start, 0.25);
    assert_eq!(alternative.words[2].start, 2.25);
    assert!(source.path().exists());
}

#[tokio::test]
async fn compresses_oversized_legacy_wav_before_anarlog_upload() {
    let source = tempfile::Builder::new().suffix(".wav").tempfile().unwrap();
    write_test_wav_samples(source.path(), TARGET_SAMPLE_RATE as usize);
    let source_size = std::fs::metadata(source.path()).unwrap().len();
    let max_bytes = source_size / 2;

    let upload = prepare_anarlog_batch_upload(source.path().to_str().unwrap(), max_bytes)
        .await
        .unwrap();

    assert_eq!(upload.path().extension().unwrap(), "mp3");
    assert!(std::fs::metadata(upload.path()).unwrap().len() <= max_bytes);
    assert!(source.path().exists());
}

#[tokio::test]
async fn keeps_anarlog_uploads_that_fit_without_reencoding() {
    let source = tempfile::Builder::new().suffix(".wav").tempfile().unwrap();
    write_test_wav(source.path());
    let source_path = source.path().to_path_buf();
    let max_bytes = std::fs::metadata(&source_path).unwrap().len();

    let upload = prepare_anarlog_batch_upload(source_path.to_str().unwrap(), max_bytes)
        .await
        .unwrap();

    assert_eq!(upload.path(), source_path);
}

#[tokio::test]
async fn direct_provider_timeout_cancels_non_responding_request() {
    let request_started = Arc::new(Notify::new());
    let request_cancelled = Arc::new(Notify::new());
    let state = HangingProviderState {
        request_started: request_started.clone(),
        request_cancelled: request_cancelled.clone(),
    };
    let app = Router::new().fallback(hanging_provider).with_state(state);
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let server = tokio::spawn(async move {
        axum::serve(listener, app).await.unwrap();
    });
    let audio = tempfile::Builder::new().suffix(".wav").tempfile().unwrap();
    write_test_wav(audio.path());
    let params = BatchParams {
        session_id: "timeout-test".to_string(),
        provider: super::super::BatchProvider::OpenAI,
        file_path: audio.path().to_string_lossy().into_owned(),
        model: Some("whisper-1".to_string()),
        base_url: format!("http://{address}/v1"),
        api_key: "test".to_string(),
        languages: vec![anlg_language::ISO639::En.into()],
        keywords: vec![],
        num_speakers: None,
        min_speakers: None,
        max_speakers: None,
        known_speakers: vec![],
        speaker_identification: None,
    };
    let request = tokio::spawn(run_direct_batch_with_timeout::<HangingHttpAdapter>(
        "hanging-http",
        params,
        owhisper_interface::ListenParams {
            model: Some("whisper-1".to_string()),
            channels: 1,
            sample_rate: TARGET_SAMPLE_RATE,
            languages: vec![anlg_language::ISO639::En.into()],
            ..Default::default()
        },
        Duration::from_secs(5),
    ));

    tokio::time::timeout(Duration::from_secs(6), request_started.notified())
        .await
        .expect("provider did not receive the request");
    let error = request
        .await
        .expect("batch task panicked")
        .expect_err("non-responding provider should time out");

    match error {
        crate::Error::BatchFailed(failure) => {
            assert_eq!(failure.code(), crate::BatchErrorCode::TimedOut);
            assert!(matches!(
                failure,
                crate::BatchFailure::DirectRequestTimedOut { .. }
            ));
        }
        other => panic!("unexpected timeout error: {other:?}"),
    }
    tokio::time::timeout(Duration::from_secs(2), request_cancelled.notified())
        .await
        .expect("provider request was not cancelled");

    server.abort();
}

#[tokio::test(start_paused = true)]
async fn rate_limited_direct_request_is_retried_until_it_succeeds() {
    RATE_LIMITED_CALLS.store(0, std::sync::atomic::Ordering::SeqCst);
    let audio = tempfile::Builder::new().suffix(".wav").tempfile().unwrap();
    write_test_wav(audio.path());
    let params = BatchParams {
        session_id: "rate-limit-test".to_string(),
        provider: super::super::BatchProvider::GoogleGenerativeAi,
        file_path: audio.path().to_string_lossy().into_owned(),
        model: None,
        base_url: "https://generativelanguage.googleapis.com/v1beta".to_string(),
        api_key: "test".to_string(),
        languages: vec![anlg_language::ISO639::En.into()],
        keywords: vec![],
        num_speakers: None,
        min_speakers: None,
        max_speakers: None,
        known_speakers: vec![],
        speaker_identification: None,
    };

    let started = tokio::time::Instant::now();
    let output = run_direct_batch_with_timeout::<RateLimitedAdapter>(
        "rate-limited",
        params,
        owhisper_interface::ListenParams::default(),
        DIRECT_BATCH_TIMEOUT_FLOOR,
    )
    .await
    .unwrap();

    assert_eq!(
        RATE_LIMITED_CALLS.load(std::sync::atomic::Ordering::SeqCst),
        RATE_LIMITED_FAILURES + 1
    );
    assert_eq!(
        output.response.results.channels[0].alternatives[0].transcript,
        "recovered"
    );
    assert_eq!(
        started.elapsed(),
        Duration::from_secs(7 * RATE_LIMITED_FAILURES as u64),
        "waits the server-provided retryDelay before each retry"
    );
}

#[test]
fn rate_limit_retry_delay_backs_off_and_honors_server_hint() {
    let rate_limited = |body: &str| owhisper_client::Error::UnexpectedStatus {
        status: reqwest_middleware::reqwest::StatusCode::TOO_MANY_REQUESTS,
        body: body.to_string(),
    };

    assert_eq!(
        rate_limit_retry_delay(&rate_limited("slow down"), 0),
        Some(RATE_LIMIT_BASE_DELAY)
    );
    assert_eq!(
        rate_limit_retry_delay(&rate_limited("slow down"), 1),
        Some(RATE_LIMIT_BASE_DELAY * 2)
    );
    assert_eq!(
        rate_limit_retry_delay(&rate_limited("slow down"), 2),
        Some(RATE_LIMIT_BASE_DELAY * 4)
    );
    assert_eq!(
        rate_limit_retry_delay(&rate_limited("slow down"), 10),
        Some(RATE_LIMIT_MAX_DELAY)
    );
    assert_eq!(
        rate_limit_retry_delay(
            &rate_limited(r#"{"error":{"details":[{"retryDelay":"42.5s"}]}}"#),
            0
        ),
        Some(Duration::from_secs_f64(42.5))
    );
    assert_eq!(
        rate_limit_retry_delay(
            &rate_limited(r#"{"error":{"details":[{"retryDelay":"600s"}]}}"#),
            0
        ),
        Some(RATE_LIMIT_MAX_DELAY)
    );
    assert_eq!(
        rate_limit_retry_delay(
            &owhisper_client::Error::provider_failure_with_status(
                reqwest_middleware::reqwest::StatusCode::TOO_MANY_REQUESTS,
                "quota",
                true,
            ),
            0
        ),
        Some(RATE_LIMIT_BASE_DELAY)
    );
    assert_eq!(
        rate_limit_retry_delay(
            &owhisper_client::Error::UnexpectedStatus {
                status: reqwest_middleware::reqwest::StatusCode::BAD_REQUEST,
                body: "rate limit".to_string(),
            },
            0
        ),
        None
    );
    assert_eq!(
        rate_limit_retry_delay(&owhisper_client::Error::AudioProcessing("429".into()), 0),
        None
    );
}

#[test]
fn parakeet_batch_reads_bounded_contiguous_chunks_from_disk() {
    let file = tempfile::Builder::new().suffix(".wav").tempfile().unwrap();
    let total_samples = SONIQO_PARAKEET_MAX_CHUNK_SAMPLES * 2 + TARGET_SAMPLE_RATE as usize;
    write_test_wav_samples(file.path(), total_samples);
    let chunks =
        FixedSoniqoFileChunkIterator::new(file, SONIQO_PARAKEET_MAX_CHUNK_SAMPLES).unwrap();
    let mut previous_end = 0usize;
    let mut chunk_count = 0usize;

    for chunk in chunks {
        let chunk = chunk.unwrap();
        assert_eq!(chunk.sample_start, previous_end);
        assert!(chunk.samples.len() <= SONIQO_PARAKEET_MAX_CHUNK_SAMPLES);
        previous_end = chunk.sample_end;
        chunk_count += 1;
    }

    assert_eq!(chunk_count, 3);
    assert_eq!(previous_end, total_samples);
}

#[test]
fn soniqo_chunk_strategy_preserves_each_model_input_contract() {
    for model in [
        anlg_transcribe_soniqo::SoniqoModel::ParakeetStreaming,
        anlg_transcribe_soniqo::SoniqoModel::ParakeetBatch,
    ] {
        assert_eq!(
            soniqo_chunk_strategy(model),
            SoniqoChunkStrategy::Fixed {
                max_samples: SONIQO_PARAKEET_MAX_CHUNK_SAMPLES,
            }
        );
    }

    for model in [
        anlg_transcribe_soniqo::SoniqoModel::Omnilingual,
        anlg_transcribe_soniqo::SoniqoModel::Qwen3Small,
        anlg_transcribe_soniqo::SoniqoModel::Qwen3Large,
    ] {
        assert_eq!(
            soniqo_chunk_strategy(model),
            SoniqoChunkStrategy::SpeechAware
        );
    }
}

#[test]
fn channel_spooling_stops_cooperatively_when_cancelled() {
    let source_file = tempfile::Builder::new().suffix(".wav").tempfile().unwrap();
    write_test_wav_samples(source_file.path(), TARGET_SAMPLE_RATE as usize);
    let source = anlg_audio_utils::source_from_path(source_file.path()).unwrap();
    let cancellation_checks = std::cell::Cell::new(0usize);

    let error = resample_audio_to_channel_files_until("source.wav", source, || {
        let current = cancellation_checks.get();
        cancellation_checks.set(current + 1);
        current > 0
    })
    .expect_err("resampling should stop after cancellation");

    assert!(error.contains(LOCAL_BATCH_CANCELLED));
    assert!(cancellation_checks.get() >= 2);
}

#[test]
fn long_recordings_are_diarized_in_near_equal_windows() {
    let window = SONIQO_DIARIZATION_WINDOW_SAMPLES;
    assert!(soniqo_diarization_windows(0, window).is_empty());
    assert_eq!(soniqo_diarization_windows(window, window), vec![0..window]);

    // Just past the limit: two halves, not a full window and a sliver.
    let windows = soniqo_diarization_windows(window + 10, window);
    assert_eq!(windows.len(), 2);
    assert_eq!(windows[0].start, 0);
    assert_eq!(windows[1].end, window + 10);
    assert_eq!(windows[0].end, windows[1].start);
    assert!(windows.iter().all(|range| range.len() <= window));

    // Three hours stay covered end to end, every window within the memory-safe length.
    let three_hours = TARGET_SAMPLE_RATE as usize * 3 * 3600;
    let windows = soniqo_diarization_windows(three_hours, window);
    assert_eq!(windows.len(), 18);
    assert!(windows.iter().all(|range| range.len() <= window));
    assert!(windows.windows(2).all(|pair| pair[0].end == pair[1].start));
    assert_eq!(windows.last().unwrap().end, three_hours);
}

fn window(
    offset_seconds: f64,
    segments: &[(f64, f64, usize)],
    embeddings: Vec<Vec<f32>>,
) -> WindowDiarization {
    WindowDiarization {
        offset_seconds,
        diarization: anlg_transcribe_soniqo::Diarization {
            segments: segments
                .iter()
                .map(|(start_seconds, end_seconds, speaker_index)| {
                    anlg_transcribe_soniqo::DiarizationSegment {
                        start_seconds: *start_seconds,
                        end_seconds: *end_seconds,
                        speaker_index: *speaker_index,
                    }
                })
                .collect(),
            num_speakers: embeddings.len(),
            speaker_embeddings: embeddings,
        },
    }
}

fn speakers(segments: &[anlg_transcribe_soniqo::DiarizationSegment]) -> Vec<usize> {
    segments
        .iter()
        .map(|segment| segment.speaker_index)
        .collect()
}

#[test]
fn window_speakers_with_matching_voices_are_linked_across_windows() {
    let alice = vec![1.0, 0.1, 0.0];
    let bob = vec![0.0, 1.0, 0.1];
    let windows = [
        window(
            0.0,
            &[(0.0, 5.0, 0), (5.0, 9.0, 1)],
            vec![alice.clone(), bob.clone()],
        ),
        // The second window numbers the same people the other way round.
        window(
            600.0,
            &[(1.0, 4.0, 0), (4.0, 8.0, 1)],
            vec![vec![0.05, 0.95, 0.1], vec![0.9, 0.12, 0.0]],
        ),
    ];

    let segments = link_window_speakers(
        &windows,
        &LinkTarget {
            minimum: 1,
            maximum: None,
        },
    );

    assert_eq!(speakers(&segments), vec![0, 1, 1, 0]);
    assert_eq!(segments[2].start_seconds, 601.0);
    assert_eq!(segments[3].end_seconds, 608.0);
}

#[test]
fn distinct_voices_stay_apart_unless_the_count_is_capped() {
    let windows = [
        window(0.0, &[(0.0, 5.0, 0)], vec![vec![1.0, 0.0, 0.0]]),
        window(600.0, &[(0.0, 5.0, 0)], vec![vec![0.0, 1.0, 0.0]]),
        window(1200.0, &[(0.0, 5.0, 0)], vec![vec![0.0, 0.0, 1.0]]),
    ];
    let open = LinkTarget {
        minimum: 1,
        maximum: None,
    };
    assert_eq!(
        speakers(&link_window_speakers(&windows, &open)),
        vec![0, 1, 2]
    );

    // A participant count caps the voices: the nearest ones are merged.
    let capped = LinkTarget {
        minimum: 1,
        maximum: Some(2),
    };
    let linked = speakers(&link_window_speakers(&windows, &capped));
    assert_eq!(
        linked
            .iter()
            .collect::<std::collections::BTreeSet<_>>()
            .len(),
        2
    );
}

#[test]
fn linking_never_merges_two_speakers_of_one_window_or_drops_below_the_floor() {
    let same = vec![1.0, 0.0];
    // Community-1 told these two apart inside one window; similar centroids do not undo that.
    let windows = [window(
        0.0,
        &[(0.0, 2.0, 0), (2.0, 4.0, 1)],
        vec![same.clone(), same.clone()],
    )];
    let target = LinkTarget {
        minimum: 1,
        maximum: Some(1),
    };
    assert_eq!(
        speakers(&link_window_speakers(&windows, &target)),
        vec![0, 1]
    );

    // Two windows of one voice stay two voices when the app showed two people speaking.
    let windows = [
        window(0.0, &[(0.0, 2.0, 0)], vec![same.clone()]),
        window(600.0, &[(0.0, 2.0, 0)], vec![same]),
    ];
    let floor = LinkTarget {
        minimum: 2,
        maximum: None,
    };
    assert_eq!(
        speakers(&link_window_speakers(&windows, &floor)),
        vec![0, 1]
    );
}

#[test]
fn channel_spooling_preserves_channel_order_without_retaining_audio() {
    let directory = tempfile::tempdir().unwrap();
    let source_path = directory.path().join("source.wav");
    let spec = hound::WavSpec {
        channels: 2,
        sample_rate: TARGET_SAMPLE_RATE,
        bits_per_sample: 32,
        sample_format: hound::SampleFormat::Float,
    };
    let mut writer = hound::WavWriter::create(&source_path, spec).unwrap();
    for sample in [0.1, 0.9, 0.2, 0.8] {
        writer.write_sample(sample).unwrap();
    }
    writer.finalize().unwrap();
    let source = anlg_audio_utils::source_from_path(&source_path).unwrap();

    let channels = resample_audio_to_channel_files(source_path.to_str().unwrap(), source).unwrap();

    assert_eq!(channels.len(), 2);
    assert_eq!(channels[0].sample_count, 2);
    assert_eq!(channels[0].file.path().parent(), Some(directory.path()));
    let read = channels
        .iter()
        .map(|channel| {
            hound::WavReader::open(channel.file.path())
                .unwrap()
                .samples::<f32>()
                .collect::<Result<Vec<_>, _>>()
                .unwrap()
        })
        .collect::<Vec<_>>();
    assert_eq!(read, vec![vec![0.1, 0.2], vec![0.9, 0.8]]);
}

#[test]
fn channel_spooling_discards_effectively_identical_duplicate_channel() {
    let directory = tempfile::tempdir().unwrap();
    let source_path = directory.path().join("source.wav");
    let spec = hound::WavSpec {
        channels: 2,
        sample_rate: TARGET_SAMPLE_RATE,
        bits_per_sample: 32,
        sample_format: hound::SampleFormat::Float,
    };
    let mut writer = hound::WavWriter::create(&source_path, spec).unwrap();
    for sample in [0.1, 0.1001, 0.2, 0.2001] {
        writer.write_sample(sample).unwrap();
    }
    writer.finalize().unwrap();
    let source = anlg_audio_utils::source_from_path(&source_path).unwrap();

    let channels = resample_audio_to_channel_files(source_path.to_str().unwrap(), source).unwrap();

    assert_eq!(channels.len(), 1);
    assert_eq!(channels[0].sample_count, 2);
}

#[test]
fn channel_spooling_rejects_unsupported_channel_count_before_reading_audio() {
    let source_file = tempfile::Builder::new().suffix(".wav").tempfile().unwrap();
    let writer = hound::WavWriter::create(
        source_file.path(),
        hound::WavSpec {
            channels: (MAX_LOCAL_BATCH_CHANNELS + 1) as u16,
            sample_rate: TARGET_SAMPLE_RATE,
            bits_per_sample: 32,
            sample_format: hound::SampleFormat::Float,
        },
    )
    .unwrap();
    writer.finalize().unwrap();
    let source = anlg_audio_utils::source_from_path(source_file.path()).unwrap();

    let error = match resample_audio_to_channel_files("source.wav", source) {
        Ok(_) => panic!("unsupported channel count should fail"),
        Err(error) => error,
    };

    assert!(error.contains("at most 8 audio channels"));
    assert!(error.contains("declares 9"));
}

#[test]
fn direct_mic_gate_rejects_only_quiet_chunks() {
    assert!(audio_rms(&[0.0007; 100]) < SONIQO_DIRECT_MIC_MIN_RMS);
    assert!(audio_rms(&[0.0009; 100]) >= SONIQO_DIRECT_MIC_MIN_RMS);
}

#[test]
fn parakeet_batch_window_bounds_force_coreml_shape_3000() {
    let minimum_mel_frames = TARGET_SAMPLE_RATE as usize * 20 / 160 + 1;
    let maximum_mel_frames = SONIQO_PARAKEET_MAX_CHUNK_SAMPLES / 160 + 1;

    assert!(minimum_mel_frames > 2000);
    assert!(maximum_mel_frames <= 3000);
}

#[test]
fn soniqo_language_hint_uses_base_language_code() {
    assert_eq!(soniqo_language_hint(Some("de-DE")).as_deref(), Some("de"));
    assert_eq!(soniqo_language_hint(Some("en_US")).as_deref(), Some("en"));
    assert_eq!(soniqo_language_hint(Some(" fr ")).as_deref(), Some("fr"));
    assert_eq!(soniqo_language_hint(Some("")).as_deref(), None);
    assert_eq!(soniqo_language_hint(None).as_deref(), None);
}

fn hints(num: Option<u32>, min: Option<u32>, max: Option<u32>) -> SpeakerCountHints {
    SpeakerCountHints { num, min, max }
}

fn range(minimum: usize, maximum: usize) -> Option<anlg_transcribe_soniqo::SpeakerBounds> {
    Some(anlg_transcribe_soniqo::SpeakerBounds::range(
        Some(minimum),
        Some(maximum),
    ))
}

#[test]
fn soniqo_diarization_uses_remote_count_for_system_channel() {
    let known = hints(Some(3), None, None);
    assert_eq!(soniqo_diarization_bounds(known, 2, 0), None);
    assert_eq!(
        soniqo_diarization_bounds(known, 2, 1),
        Some(anlg_transcribe_soniqo::SpeakerBounds::exact(2))
    );
}

#[test]
fn remote_channel_is_diarized_without_a_participant_count() {
    let default_max = SONIQO_DIARIZATION_DEFAULT_MAX_SPEAKERS;
    // Nothing known: the count is inferred, one voice allowed (a one-on-one call).
    assert_eq!(
        soniqo_diarization_bounds(SpeakerCountHints::default(), 2, 1),
        range(1, default_max)
    );
    // Three remote people shown speaking (min counts the user too).
    assert_eq!(
        soniqo_diarization_bounds(hints(None, Some(4), None), 2, 1),
        range(3, default_max)
    );
    // A longer participants list caps the count...
    assert_eq!(
        soniqo_diarization_bounds(hints(None, Some(3), Some(6)), 2, 1),
        range(2, 5)
    );
    // ...but one no longer than the floor does not.
    assert_eq!(
        soniqo_diarization_bounds(hints(None, Some(4), Some(4)), 2, 1),
        range(3, default_max)
    );
    // More people shown than the default ceiling raise the ceiling with them.
    assert_eq!(
        soniqo_diarization_bounds(hints(None, Some(20), None), 2, 1),
        range(19, 19)
    );
    // The direct mic is the user alone and other layouts are not diarized here.
    assert_eq!(
        soniqo_diarization_bounds(SpeakerCountHints::default(), 2, 0),
        None
    );
    assert_eq!(
        soniqo_diarization_bounds(SpeakerCountHints::default(), 3, 1),
        None
    );
}

#[test]
fn soniqo_diarization_uses_total_count_for_mono_audio() {
    assert_eq!(
        soniqo_diarization_bounds(hints(Some(2), None, None), 1, 0),
        Some(anlg_transcribe_soniqo::SpeakerBounds::exact(2))
    );
    assert_eq!(
        soniqo_diarization_bounds(hints(Some(1), None, None), 1, 0),
        None
    );
    assert_eq!(
        soniqo_diarization_bounds(SpeakerCountHints::default(), 1, 0),
        range(1, SONIQO_DIARIZATION_DEFAULT_MAX_SPEAKERS)
    );
}

#[test]
fn soniqo_progress_starts_after_chunk_planning() {
    assert_eq!(soniqo_batch_progress(0, 10), SONIQO_PROGRESS_PLANNED);
    assert_eq!(soniqo_batch_progress(0, 0), SONIQO_PROGRESS_PLANNED);
}

#[test]
fn soniqo_progress_caps_before_completion() {
    assert!((soniqo_batch_progress(5, 10) - 0.5).abs() < 1e-9);
    assert_eq!(soniqo_batch_progress(10, 10), SONIQO_PROGRESS_MAX);
    assert_eq!(soniqo_batch_progress(11, 10), SONIQO_PROGRESS_MAX);
}

#[test]
fn collect_soniqo_channel_transcripts_keeps_channel_slots() {
    let transcripts = collect_soniqo_channel_transcripts([
        Ok(anlg_transcribe_soniqo::FileTranscript::new(
            "hello".to_string(),
            1.0,
        )),
        Err("native chunk failed".to_string()),
    ])
    .unwrap();

    assert_eq!(transcripts.len(), 2);
    assert_eq!(transcripts[0].text, "hello");
    assert_eq!(transcripts[1].text, "");
}

#[test]
fn collect_soniqo_channel_transcripts_preserves_later_channel_index() {
    let transcripts = collect_soniqo_channel_transcripts([
        Err("first failed".to_string()),
        Ok(anlg_transcribe_soniqo::FileTranscript::new(
            "system audio".to_string(),
            1.0,
        )),
    ])
    .unwrap();

    let response = anlg_transcribe_soniqo::batch_response_from_channels(
        anlg_transcribe_soniqo::SoniqoModel::ParakeetBatch,
        transcripts,
    );
    let alternative = &response.results.channels[1].alternatives[0];

    assert_eq!(response.results.channels.len(), 2);
    assert_eq!(response.results.channels[0].alternatives[0].transcript, "");
    assert_eq!(alternative.transcript, "system audio");
    assert_eq!(alternative.words[0].channel, 1);
}

#[test]
fn collect_soniqo_channel_transcripts_errors_when_all_channels_fail() {
    let error = collect_soniqo_channel_transcripts([
        Err("first failed".to_string()),
        Err("second failed".to_string()),
    ])
    .unwrap_err();

    assert_eq!(error, "Soniqo failed to transcribe all 2 audio channel(s).");
}
