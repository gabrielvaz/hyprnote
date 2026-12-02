use std::fs::File;
use std::io::{BufReader, BufWriter};
use std::path::Path;
use std::pin::Pin;
use std::sync::Arc;
use std::time::{Duration, Instant};

use futures_util::{Stream, StreamExt};
use owhisper_interface::batch_stream::BatchStreamEvent;
use tracing::Instrument;

use anlg_audio_chunking::{AudioChunk, SpeechChunkExt, SpeechChunkingConfig};
use anlg_audio_utils::Source;
use anlg_transcribe_core::TARGET_SAMPLE_RATE;

use super::super::{
    BatchParams, BatchRunMode, BatchRunOutput, format_user_friendly_error, log_batch_failure,
    session_span,
};
use crate::{BatchEvent, BatchRuntime};

pub(super) const SONIQO_PARAKEET_MAX_CHUNK_SAMPLES: usize = TARGET_SAMPLE_RATE as usize * 59 / 2;
/// Community-1 is run on at most this much audio at a time. Its agglomerative initialisation keeps
/// a dense (2n)^2 distance matrix over one embedding per local speaker per 1 s chunk, so memory
/// grows with the square of the duration: ~0.2 GB at 10 minutes, several GB at an hour. Longer
/// recordings are diarized in windows of up to this length whose speakers are then linked by
/// their centroid embeddings.
pub(super) const SONIQO_DIARIZATION_WINDOW_SAMPLES: usize = TARGET_SAMPLE_RATE as usize * 10 * 60;
/// With no participant count to go on, a channel is assumed to carry at most this many voices.
pub(super) const SONIQO_DIARIZATION_DEFAULT_MAX_SPEAKERS: usize = 12;
/// Cosine similarity two windows' speaker centroids need before they are taken for one voice.
/// Community-1 centroids are averaged raw WeSpeaker embeddings; the same voice across windows
/// scores well above this, different voices well below (matches the voiceprint match floor).
pub(super) const SONIQO_WINDOW_LINK_MIN_SIMILARITY: f32 = 0.6;
pub(super) const SONIQO_PROGRESS_PLANNED: f64 = 0.05;
const SONIQO_PROGRESS_RANGE: f64 = 0.90;
pub(super) const SONIQO_PROGRESS_MAX: f64 = 0.95;
pub(super) const SONIQO_DIRECT_MIC_MIN_RMS: f64 = 0.0008;
pub(super) const MAX_LOCAL_BATCH_CHANNELS: usize = 8;
const SONIQO_SPEECH_REDEMPTION_TIME: Duration = Duration::from_millis(150);
pub(super) const LOCAL_BATCH_CANCELLED: &str = "Local transcription was cancelled.";

#[derive(Debug)]
pub(in crate::batch) struct ResampledChannelFile {
    pub(in crate::batch) file: tempfile::NamedTempFile,
    pub(in crate::batch) sample_count: usize,
}

#[cfg(test)]
pub(super) fn resample_audio_to_channel_files<S>(
    source_path: &str,
    source: S,
) -> std::result::Result<Vec<ResampledChannelFile>, String>
where
    S: Source,
{
    resample_audio_to_channel_files_until(source_path, source, || false)
}

pub(in crate::batch) fn resample_audio_to_channel_files_until<S, F>(
    source_path: &str,
    source: S,
    mut is_cancelled: F,
) -> std::result::Result<Vec<ResampledChannelFile>, String>
where
    S: Source,
    F: FnMut() -> bool,
{
    if is_cancelled() {
        return Err(LOCAL_BATCH_CANCELLED.to_string());
    }

    let channel_count = u16::from(source.channels()) as usize;
    if channel_count > MAX_LOCAL_BATCH_CHANNELS {
        return Err(format!(
            "Local transcription supports at most {MAX_LOCAL_BATCH_CHANNELS} audio channels; the recording declares {channel_count}."
        ));
    }
    let parent = Path::new(source_path).parent();
    let mut files = (0..channel_count)
        .map(|_| create_channel_tempfile(parent))
        .collect::<std::io::Result<Vec<_>>>()
        .map_err(|e| e.to_string())?;
    let spec = hound::WavSpec {
        channels: 1,
        sample_rate: TARGET_SAMPLE_RATE,
        bits_per_sample: 32,
        sample_format: hound::SampleFormat::Float,
    };
    let mut writers = files
        .iter()
        .map(|file| {
            file.reopen()
                .map(BufWriter::new)
                .map_err(anlg_audio_utils::Error::from)
                .and_then(|file| hound::WavWriter::new(file, spec).map_err(Into::into))
        })
        .collect::<Result<Vec<_>, _>>()
        .map_err(|e: anlg_audio_utils::Error| e.to_string())?;
    let mut stereo_difference = 0.0f64;
    let mut stereo_samples = 0usize;

    let info = anlg_audio_utils::for_each_resampled_channel_block::<_, anlg_audio_utils::Error>(
        source,
        TARGET_SAMPLE_RATE,
        |channels| {
            if is_cancelled() {
                return Err(std::io::Error::other(LOCAL_BATCH_CANCELLED).into());
            }
            for (writer, channel) in writers.iter_mut().zip(channels) {
                for sample in *channel {
                    writer.write_sample(*sample)?;
                }
            }
            if channels.len() == 2 {
                stereo_difference += channels[0]
                    .iter()
                    .zip(channels[1])
                    .map(|(left, right)| f64::from((left - right).abs()))
                    .sum::<f64>();
                stereo_samples += channels[0].len().min(channels[1].len());
            }
            Ok(())
        },
    )
    .map_err(|e| e.to_string())?;

    for writer in writers {
        writer.finalize().map_err(|e| e.to_string())?;
    }

    if is_cancelled() {
        return Err(LOCAL_BATCH_CANCELLED.to_string());
    }

    if files.len() == 2
        && stereo_samples > 0
        && stereo_difference / (stereo_samples as f64) < 0.0005
    {
        files.truncate(1);
    }

    Ok(files
        .into_iter()
        .map(|file| ResampledChannelFile {
            file,
            sample_count: info.frame_count,
        })
        .collect())
}

fn create_channel_tempfile(parent: Option<&Path>) -> std::io::Result<tempfile::NamedTempFile> {
    if let Some(parent) = parent
        && crate::batch::upload::is_recovery_directory(parent)
    {
        return tempfile::Builder::new()
            .prefix("anarlog_channel_")
            .suffix(".wav")
            .tempfile_in(parent);
    }
    let in_parent = parent.and_then(|parent| {
        tempfile::Builder::new()
            .prefix("anarlog_channel_")
            .suffix(".wav")
            .tempfile_in(parent)
            .ok()
    });
    match in_parent {
        Some(file) => Ok(file),
        None => tempfile::Builder::new()
            .prefix("anarlog_channel_")
            .suffix(".wav")
            .tempfile(),
    }
}

pub(in crate::batch) async fn run_apple_speech_batch(
    runtime: Arc<dyn BatchRuntime>,
    params: BatchParams,
    listen_params: owhisper_interface::ListenParams,
) -> crate::Result<BatchRunOutput> {
    let span = session_span(&params.session_id);

    async {
        let locale = anlg_transcribe_speechanalyzer::resolve_session_locale(
            &listen_params.languages,
        )
        .ok_or_else(|| crate::BatchFailure::DirectRequestFailed {
            provider: "apple-speech".to_string(),
            message:
                "Add this language in System Settings > General > Language & Region to transcribe it with Apple Speech."
                    .to_string(),
        })?;
        let file_path = params.file_path.clone();
        let started_at = Instant::now();

        tracing::info!(
            anarlog.stt.provider.name = "apple-speech",
            anarlog.stt.language = %locale,
            "apple_speech_batch_start"
        );

        let session_id = params.session_id.clone();
        let progress_runtime = runtime.clone();
        let transcribed = tokio::task::spawn_blocking(move || {
            let progress = SoniqoProgressReporter {
                runtime: progress_runtime,
                session_id,
            };
            transcribe_apple_speech_file(&file_path, &locale, Some(&progress))
        })
        .await
        .map_err(|e| crate::BatchFailure::DirectRequestFailed {
            provider: "apple-speech".to_string(),
            message: format!("Apple Speech transcription task failed: {e}"),
        })?
        .map_err(|e| {
            let message = format_user_friendly_error(&e);
            log_batch_failure("apple_speech_batch", &e);
            crate::BatchFailure::DirectRequestFailed {
                provider: "apple-speech".to_string(),
                message,
            }
        })?;

        tracing::info!(
            anarlog.stt.provider.name = "apple-speech",
            elapsed_ms = started_at.elapsed().as_millis() as u64,
            transcript.channel_count = transcribed.len(),
            "apple_speech_batch_completed"
        );

        Ok(BatchRunOutput {
            session_id: params.session_id,
            mode: BatchRunMode::Direct,
            response: anlg_transcribe_speechanalyzer::batch_response_from_transcripts(transcribed),
        })
    }
    .instrument(span)
    .await
}

/// Transcribes each recorded channel separately so mic and system audio stay attributable.
fn transcribe_apple_speech_file(
    file_path: &str,
    locale: &str,
    progress: Option<&SoniqoProgressReporter>,
) -> std::result::Result<Vec<anlg_transcribe_speechanalyzer::FileTranscript>, String> {
    ensure_local_batch_running(progress)?;
    let source = anlg_audio_utils::source_from_path(file_path).map_err(|e| e.to_string())?;
    let channels = resample_audio_to_channel_files_until(file_path, source, || {
        local_batch_is_cancelled(progress)
    })?;
    ensure_local_batch_running(progress)?;

    if let Some(progress) = progress {
        progress.emit(SONIQO_PROGRESS_PLANNED);
    }

    let total = channels.len().max(1);
    let mut transcripts = Vec::with_capacity(channels.len());

    for (index, channel) in channels.into_iter().enumerate() {
        ensure_local_batch_running(progress)?;
        let transcript =
            anlg_transcribe_speechanalyzer::transcribe_file(channel.file.path(), locale)
                .map_err(|e| e.to_string())?;
        ensure_local_batch_running(progress)?;
        transcripts.push(transcript);

        if let Some(progress) = progress {
            progress.emit(soniqo_batch_progress(index + 1, total));
        }
    }

    Ok(transcripts)
}

pub(in crate::batch) async fn run_soniqo_batch(
    runtime: Arc<dyn BatchRuntime>,
    params: BatchParams,
    listen_params: owhisper_interface::ListenParams,
) -> crate::Result<BatchRunOutput> {
    let span = session_span(&params.session_id);

    async {
        let model = listen_params
            .model
            .as_deref()
            .ok_or_else(|| crate::BatchFailure::DirectRequestFailed {
                provider: "soniqo".to_string(),
                message: "Missing Soniqo model.".to_string(),
            })?
            .parse::<anlg_transcribe_soniqo::SoniqoModel>()
            .map_err(|e| crate::BatchFailure::DirectRequestFailed {
                provider: "soniqo".to_string(),
                message: e.to_string(),
            })?
            .batch_model();

        let file_path = params.file_path.clone();
        let file_extension = Path::new(&file_path)
            .extension()
            .and_then(|extension| extension.to_str())
            .unwrap_or_default()
            .to_string();
        let language = listen_params
            .languages
            .first()
            .map(anlg_language::Language::bcp47_code);
        let language_hint = soniqo_language_hint(language.as_deref());
        let speaker_hints = SpeakerCountHints {
            num: listen_params.num_speakers,
            min: listen_params.min_speakers,
            max: listen_params.max_speakers,
        };
        let language_label = language.as_deref().unwrap_or("auto").to_string();
        let language_hint_label = language_hint.as_deref().unwrap_or("auto").to_string();
        let started_at = Instant::now();

        tracing::info!(
            anarlog.stt.provider.name = "soniqo",
            anarlog.stt.model = %model,
            anarlog.stt.language = %language_label,
            anarlog.stt.language_hint = %language_hint_label,
            file.extension = %file_extension,
            "soniqo_batch_start"
        );

        let session_id = params.session_id.clone();
        let async_runtime = tokio::runtime::Handle::current();
        let transcribed = tokio::task::spawn_blocking(move || {
            let progress = SoniqoProgressReporter {
                runtime,
                session_id,
            };
            transcribe_soniqo_file(
                model,
                &file_path,
                language_hint.as_deref(),
                speaker_hints,
                Some(&progress),
                &async_runtime,
            )
        })
        .await
        .map_err(|_e| {
            tracing::error!(
                anarlog.stt.provider.name = "soniqo",
                anarlog.stt.model = %model,
                error.type = "local_task_join_failed",
                "soniqo_batch_task_join_failed"
            );
            crate::BatchFailure::DirectRequestFailed {
                provider: "soniqo".to_string(),
                message: "Soniqo transcription task failed.".to_string(),
            }
        })?
        .map_err(|e| {
            let message = format_user_friendly_error(&e);
            log_batch_failure("soniqo_batch", &e);
            crate::BatchFailure::DirectRequestFailed {
                provider: "soniqo".to_string(),
                message,
            }
        })?;

        tracing::info!(
            anarlog.stt.provider.name = "soniqo",
            anarlog.stt.model = %model,
            elapsed_ms = started_at.elapsed().as_millis() as u64,
            transcript.channel_count = transcribed.len(),
            "soniqo_batch_completed"
        );

        let response = anlg_transcribe_soniqo::batch_response_from_channels(model, transcribed);

        Ok(BatchRunOutput {
            session_id: params.session_id,
            mode: BatchRunMode::Direct,
            response,
        })
    }
    .instrument(span)
    .await
}

fn transcribe_soniqo_file(
    model: anlg_transcribe_soniqo::SoniqoModel,
    file_path: &str,
    language: Option<&str>,
    speaker_hints: SpeakerCountHints,
    progress: Option<&SoniqoProgressReporter>,
    async_runtime: &tokio::runtime::Handle,
) -> std::result::Result<Vec<anlg_transcribe_soniqo::FileTranscript>, String> {
    ensure_local_batch_running(progress)?;
    let source = anlg_audio_utils::source_from_path(file_path).map_err(|e| e.to_string())?;
    let channel_count = u16::from(source.channels()).max(1) as usize;
    let sample_rate = u32::from(source.sample_rate());
    let duration_ms = source
        .total_duration()
        .map(|duration| duration.as_millis().min(u128::from(u64::MAX)) as u64);

    tracing::info!(
        anarlog.stt.provider.name = "soniqo",
        anarlog.stt.model = %model,
        anarlog.stt.language = %language.unwrap_or("auto"),
        audio.channel_count = channel_count,
        audio.sample_rate_hz = sample_rate,
        audio.duration_ms = duration_ms.unwrap_or_default(),
        audio.duration_known = duration_ms.is_some(),
        "soniqo_audio_file_loaded"
    );

    let resample_started_at = Instant::now();
    let channel_files = resample_audio_to_channel_files_until(file_path, source, || {
        local_batch_is_cancelled(progress)
    })?;
    ensure_local_batch_running(progress)?;
    let resampled_sample_count = channel_files
        .iter()
        .map(|channel| channel.sample_count)
        .sum::<usize>();
    tracing::info!(
        anarlog.stt.provider.name = "soniqo",
        anarlog.stt.model = %model,
        elapsed_ms = resample_started_at.elapsed().as_millis() as u64,
        audio.source_sample_rate_hz = sample_rate,
        audio.target_sample_rate_hz = TARGET_SAMPLE_RATE,
        audio.resampled_sample_count = resampled_sample_count,
        "soniqo_audio_resampled"
    );

    tracing::info!(
        anarlog.stt.provider.name = "soniqo",
        anarlog.stt.model = %model,
        audio.source_channel_count = channel_count,
        audio.transcribed_channel_count = channel_files.len(),
        "soniqo_channels_prepared"
    );

    let transcribed_channel_count = channel_files.len();
    if let Some(progress) = progress {
        progress.emit(soniqo_batch_progress(0, transcribed_channel_count));
    }

    let mut channel_results = Vec::with_capacity(transcribed_channel_count);
    let mut channel_speaker_segments = Vec::with_capacity(transcribed_channel_count);
    for (channel_index, channel) in channel_files.into_iter().enumerate() {
        ensure_local_batch_running(progress)?;
        let speaker_segments = match soniqo_diarization_bounds(
            speaker_hints,
            transcribed_channel_count,
            channel_index,
        ) {
            Some(bounds) => {
                diarize_soniqo_channel_file(model, channel_index, &channel, bounds, progress)?
            }
            None => Vec::new(),
        };
        let plan = soniqo_channel_plan(
            model,
            channel_index,
            channel,
            transcribed_channel_count == 2 && channel_index == 0,
        );
        let channel_result =
            transcribe_soniqo_channel_chunks(model, plan, language, progress, async_runtime);
        ensure_local_batch_running(progress)?;
        channel_results.push(channel_result);
        channel_speaker_segments.push(speaker_segments);

        if let Some(progress) = progress {
            progress.emit(soniqo_batch_progress(
                channel_index + 1,
                transcribed_channel_count,
            ));
        }
    }

    let mut transcripts = collect_soniqo_channel_transcripts(channel_results)?;
    for (transcript, speaker_segments) in transcripts
        .iter_mut()
        .zip(channel_speaker_segments.into_iter())
    {
        transcript.speaker_segments = speaker_segments;
    }
    Ok(transcripts)
}

struct SoniqoProgressReporter {
    runtime: Arc<dyn BatchRuntime>,
    session_id: String,
}

impl SoniqoProgressReporter {
    fn emit(&self, percentage: f64) {
        self.runtime.emit(BatchEvent::BatchResponseStreamed {
            session_id: self.session_id.clone(),
            event: BatchStreamEvent::Progress {
                percentage,
                partial_text: None,
            },
        });
    }

    fn is_cancelled(&self) -> bool {
        self.runtime.is_cancelled()
    }
}

fn local_batch_is_cancelled(progress: Option<&SoniqoProgressReporter>) -> bool {
    progress.is_some_and(SoniqoProgressReporter::is_cancelled)
}

fn ensure_local_batch_running(
    progress: Option<&SoniqoProgressReporter>,
) -> std::result::Result<(), String> {
    if local_batch_is_cancelled(progress) {
        Err(LOCAL_BATCH_CANCELLED.to_string())
    } else {
        Ok(())
    }
}

struct SoniqoChannelPlan {
    channel_index: usize,
    duration_seconds: f64,
    is_direct_mic: bool,
    chunk_strategy: SoniqoChunkStrategy,
    channel: ResampledChannelFile,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum SoniqoChunkStrategy {
    Fixed { max_samples: usize },
    SpeechAware,
}

pub(super) struct FixedSoniqoFileChunkIterator {
    reader: hound::WavReader<BufReader<File>>,
    _file: tempfile::NamedTempFile,
    max_samples: usize,
    next_start: usize,
    finished: bool,
}

impl FixedSoniqoFileChunkIterator {
    pub(super) fn new(
        file: tempfile::NamedTempFile,
        max_samples: usize,
    ) -> std::result::Result<Self, String> {
        let reader = hound::WavReader::open(file.path()).map_err(|e| e.to_string())?;
        Ok(Self {
            reader,
            _file: file,
            max_samples,
            next_start: 0,
            finished: false,
        })
    }
}

impl Iterator for FixedSoniqoFileChunkIterator {
    type Item = std::result::Result<AudioChunk, String>;

    fn next(&mut self) -> Option<Self::Item> {
        if self.finished {
            return None;
        }

        let samples = match self
            .reader
            .samples::<f32>()
            .take(self.max_samples)
            .collect::<Result<Vec<_>, _>>()
        {
            Ok(samples) => samples,
            Err(error) => {
                self.finished = true;
                return Some(Err(error.to_string()));
            }
        };
        if samples.is_empty() {
            self.finished = true;
            return None;
        }
        let sample_start = self.next_start;
        let sample_end = sample_start + samples.len();
        self.next_start = sample_end;
        Some(Ok(AudioChunk {
            samples,
            sample_start,
            sample_end,
        }))
    }
}

struct SpeechSoniqoFileChunkIterator {
    chunks: Pin<Box<dyn Stream<Item = Result<AudioChunk, anlg_audio_chunking::Error>>>>,
    async_runtime: tokio::runtime::Handle,
    _file: tempfile::NamedTempFile,
}

impl SpeechSoniqoFileChunkIterator {
    fn new(
        file: tempfile::NamedTempFile,
        async_runtime: &tokio::runtime::Handle,
    ) -> std::result::Result<Self, String> {
        let source = anlg_audio_utils::source_from_path(file.path()).map_err(|e| e.to_string())?;
        let chunks =
            source.speech_chunks(SpeechChunkingConfig::speech(SONIQO_SPEECH_REDEMPTION_TIME));

        Ok(Self {
            chunks: Box::pin(chunks),
            async_runtime: async_runtime.clone(),
            _file: file,
        })
    }
}

impl Iterator for SpeechSoniqoFileChunkIterator {
    type Item = std::result::Result<AudioChunk, String>;

    fn next(&mut self) -> Option<Self::Item> {
        self.async_runtime
            .block_on(self.chunks.as_mut().next())
            .map(|chunk| chunk.map_err(|error| error.to_string()))
    }
}

enum SoniqoFileChunkIterator {
    Fixed(FixedSoniqoFileChunkIterator),
    SpeechAware(SpeechSoniqoFileChunkIterator),
}

impl SoniqoFileChunkIterator {
    fn new(
        file: tempfile::NamedTempFile,
        strategy: SoniqoChunkStrategy,
        async_runtime: &tokio::runtime::Handle,
    ) -> std::result::Result<Self, String> {
        match strategy {
            SoniqoChunkStrategy::Fixed { max_samples } => {
                FixedSoniqoFileChunkIterator::new(file, max_samples).map(Self::Fixed)
            }
            SoniqoChunkStrategy::SpeechAware => {
                SpeechSoniqoFileChunkIterator::new(file, async_runtime).map(Self::SpeechAware)
            }
        }
    }
}

impl Iterator for SoniqoFileChunkIterator {
    type Item = std::result::Result<AudioChunk, String>;

    fn next(&mut self) -> Option<Self::Item> {
        match self {
            Self::Fixed(chunks) => chunks.next(),
            Self::SpeechAware(chunks) => chunks.next(),
        }
    }
}

pub(super) fn soniqo_language_hint(language: Option<&str>) -> Option<String> {
    let language = language?.trim();
    if language.is_empty() {
        return None;
    }

    language
        .split(['-', '_'])
        .next()
        .filter(|value| !value.is_empty())
        .map(|value| value.to_lowercase())
}

pub(super) fn soniqo_batch_progress(completed_chunks: usize, total_chunks: usize) -> f64 {
    if total_chunks == 0 {
        return SONIQO_PROGRESS_PLANNED;
    }

    let ratio = completed_chunks as f64 / total_chunks as f64;
    (SONIQO_PROGRESS_PLANNED + ratio * SONIQO_PROGRESS_RANGE).min(SONIQO_PROGRESS_MAX)
}

/// The session's participant hints as listen params carry them: totals that include the user.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(super) struct SpeakerCountHints {
    pub(super) num: Option<u32>,
    pub(super) min: Option<u32>,
    pub(super) max: Option<u32>,
}

/// How many voices Community-1 should look for on one channel, or `None` to leave it undiarized.
/// On a stereo capture channel 0 is the user's direct mic (never diarized) and channel 1 carries
/// every remote participant, so the session totals lose one; a mono recording keeps them.
///
/// A known participant count is an exact count. Otherwise the remote channel is still diarized,
/// with the count inferred: at least as many voices as the meeting app showed speaking, at most
/// the participants list (when it is longer than that) or a generous default. The floor is never
/// raised to two on a hunch: forcing a second voice would split a one-on-one call in half.
pub(super) fn soniqo_diarization_bounds(
    hints: SpeakerCountHints,
    channel_count: usize,
    channel_index: usize,
) -> Option<anlg_transcribe_soniqo::SpeakerBounds> {
    let shift = match (channel_count, channel_index) {
        (1, 0) => 0,
        (2, 1) => 1,
        _ => return None,
    };
    let adjust = |value: Option<u32>| {
        value.map(|value| {
            usize::try_from(value)
                .unwrap_or(usize::MAX)
                .saturating_sub(shift)
        })
    };

    if let Some(exact) = adjust(hints.num) {
        // One known voice (or none) has nothing to separate.
        return (exact >= 2).then_some(anlg_transcribe_soniqo::SpeakerBounds::exact(exact));
    }

    let minimum = adjust(hints.min).unwrap_or(0).max(1);
    let maximum = adjust(hints.max)
        .filter(|maximum| *maximum > minimum)
        .unwrap_or_else(|| SONIQO_DIARIZATION_DEFAULT_MAX_SPEAKERS.max(minimum));
    Some(anlg_transcribe_soniqo::SpeakerBounds::range(
        Some(minimum),
        Some(maximum),
    ))
}

pub(super) fn collect_soniqo_channel_transcripts<I>(
    transcripts: I,
) -> std::result::Result<Vec<anlg_transcribe_soniqo::FileTranscript>, String>
where
    I: IntoIterator<Item = std::result::Result<anlg_transcribe_soniqo::FileTranscript, String>>,
{
    let mut output = Vec::new();
    let mut successful_channels = 0usize;
    let mut failed_channels = 0usize;

    for transcript in transcripts {
        match transcript {
            Ok(transcript) => {
                successful_channels += 1;
                output.push(transcript);
            }
            Err(_error) => {
                failed_channels += 1;
                tracing::warn!(
                    anarlog.stt.provider.name = "soniqo",
                    error.type = "channel_transcription_failed",
                    "soniqo_channel_transcription_failed"
                );
                output.push(anlg_transcribe_soniqo::FileTranscript::new(
                    String::new(),
                    0.05,
                ));
            }
        }
    }

    if successful_channels == 0 && failed_channels > 0 {
        return Err(format!(
            "Soniqo failed to transcribe all {failed_channels} audio channel(s)."
        ));
    }

    Ok(output)
}

fn soniqo_channel_plan(
    model: anlg_transcribe_soniqo::SoniqoModel,
    channel_index: usize,
    channel: ResampledChannelFile,
    is_direct_mic: bool,
) -> SoniqoChannelPlan {
    let duration_seconds = channel.sample_count as f64 / TARGET_SAMPLE_RATE as f64;
    let sample_count = channel.sample_count;
    let chunk_strategy = soniqo_chunk_strategy(model);
    let (strategy_label, chunk_count) = match chunk_strategy {
        SoniqoChunkStrategy::Fixed { max_samples } => {
            ("fixed", Some(sample_count.div_ceil(max_samples)))
        }
        SoniqoChunkStrategy::SpeechAware => ("speech-aware", None),
    };
    tracing::info!(
        anarlog.stt.provider.name = "soniqo",
        anarlog.stt.model = %model,
        channel.index = channel_index,
        channel.duration_seconds = duration_seconds,
        channel.sample_count = sample_count,
        chunk.strategy = strategy_label,
        chunk.count = chunk_count.unwrap_or_default(),
        chunk.count_known = chunk_count.is_some(),
        "soniqo_channel_chunked"
    );

    SoniqoChannelPlan {
        channel_index,
        duration_seconds,
        is_direct_mic,
        chunk_strategy,
        channel,
    }
}

pub(super) fn soniqo_chunk_strategy(
    model: anlg_transcribe_soniqo::SoniqoModel,
) -> SoniqoChunkStrategy {
    if model.batch_model() == anlg_transcribe_soniqo::SoniqoModel::ParakeetBatch {
        SoniqoChunkStrategy::Fixed {
            max_samples: SONIQO_PARAKEET_MAX_CHUNK_SAMPLES,
        }
    } else {
        SoniqoChunkStrategy::SpeechAware
    }
}

fn diarize_soniqo_channel_file(
    model: anlg_transcribe_soniqo::SoniqoModel,
    channel_index: usize,
    channel: &ResampledChannelFile,
    bounds: anlg_transcribe_soniqo::SpeakerBounds,
    progress: Option<&SoniqoProgressReporter>,
) -> std::result::Result<Vec<anlg_transcribe_soniqo::DiarizationSegment>, String> {
    ensure_local_batch_running(progress)?;
    let windows =
        soniqo_diarization_windows(channel.sample_count, SONIQO_DIARIZATION_WINDOW_SAMPLES);
    if windows.is_empty() {
        return Ok(Vec::new());
    }
    let mut reader = hound::WavReader::open(channel.file.path()).map_err(|e| e.to_string())?;
    let started_at = Instant::now();
    // A window holds a slice of the call: it may hear fewer voices than the whole recording, so
    // only the ceiling carries over; the floor and an exact count apply after linking.
    let window_bounds = if windows.len() == 1 {
        bounds
    } else {
        anlg_transcribe_soniqo::SpeakerBounds::range(Some(1), bounds.exact.or(bounds.maximum))
    };

    let mut diarized = Vec::with_capacity(windows.len());
    for (window_index, window) in windows.iter().enumerate() {
        ensure_local_batch_running(progress)?;
        let start = u32::try_from(window.start).map_err(|e| e.to_string())?;
        reader.seek(start).map_err(|e| e.to_string())?;
        let samples = reader
            .samples::<f32>()
            .take(window.len())
            .collect::<Result<Vec<_>, _>>()
            .map_err(|e| e.to_string())?;
        ensure_local_batch_running(progress)?;
        let Some(diarization) =
            diarize_soniqo_window(model, channel_index, window_index, &samples, window_bounds)
        else {
            // A failed window loses its labels, not the channel's: its words stay unlabeled.
            continue;
        };
        diarized.push(WindowDiarization {
            offset_seconds: window.start as f64 / TARGET_SAMPLE_RATE as f64,
            diarization,
        });
    }
    ensure_local_batch_running(progress)?;

    let segments = if windows.len() == 1 {
        diarized
            .pop()
            .map(|window| window.diarization.segments)
            .unwrap_or_default()
    } else {
        link_window_speakers(
            &diarized,
            &LinkTarget {
                minimum: bounds.exact.or(bounds.minimum).unwrap_or(1),
                maximum: bounds.exact.or(bounds.maximum),
            },
        )
    };
    tracing::info!(
        anarlog.stt.provider.name = "soniqo",
        anarlog.stt.model = %model,
        channel.index = channel_index,
        diarization.windows = windows.len(),
        diarization.windows_succeeded = diarized.len(),
        speaker.count = segments
            .iter()
            .map(|segment| segment.speaker_index)
            .collect::<std::collections::BTreeSet<_>>()
            .len(),
        segment.count = segments.len(),
        elapsed_ms = started_at.elapsed().as_millis() as u64,
        "soniqo_channel_diarization_completed"
    );
    Ok(segments)
}

/// Splits a channel into near-equal diarization windows of at most `max_window` samples, so a
/// recording just past the limit is not left with a sliver of a last window.
pub(super) fn soniqo_diarization_windows(
    sample_count: usize,
    max_window: usize,
) -> Vec<std::ops::Range<usize>> {
    if sample_count == 0 || max_window == 0 {
        return Vec::new();
    }
    let count = sample_count.div_ceil(max_window);
    let size = sample_count.div_ceil(count);
    (0..count)
        .map(|index| index * size..((index + 1) * size).min(sample_count))
        .filter(|range| !range.is_empty())
        .collect()
}

fn diarize_soniqo_window(
    model: anlg_transcribe_soniqo::SoniqoModel,
    channel_index: usize,
    window_index: usize,
    samples: &[f32],
    bounds: anlg_transcribe_soniqo::SpeakerBounds,
) -> Option<anlg_transcribe_soniqo::Diarization> {
    let started_at = Instant::now();
    match anlg_transcribe_soniqo::diarize_samples(model, samples, bounds) {
        Ok(diarization) => {
            tracing::info!(
                anarlog.stt.provider.name = "soniqo",
                anarlog.stt.model = %model,
                channel.index = channel_index,
                window.index = window_index,
                speaker.exact = bounds.exact.unwrap_or_default(),
                speaker.minimum = bounds.minimum.unwrap_or_default(),
                speaker.maximum = bounds.maximum.unwrap_or_default(),
                speaker.count = diarization.num_speakers,
                segment.count = diarization.segments.len(),
                elapsed_ms = started_at.elapsed().as_millis() as u64,
                "soniqo_window_diarization_completed"
            );
            Some(diarization)
        }
        Err(_error) => {
            tracing::warn!(
                anarlog.stt.provider.name = "soniqo",
                anarlog.stt.model = %model,
                channel.index = channel_index,
                window.index = window_index,
                elapsed_ms = started_at.elapsed().as_millis() as u64,
                error.type = "local_diarization_failed",
                "soniqo_channel_diarization_failed"
            );
            None
        }
    }
}

/// One window's Community-1 result, its times relative to the window start.
#[derive(Debug, Clone)]
pub(super) struct WindowDiarization {
    pub(super) offset_seconds: f64,
    pub(super) diarization: anlg_transcribe_soniqo::Diarization,
}

/// How many voices the linked channel should end with.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct LinkTarget {
    /// Same-voice merges stop here: fewer voices than the app showed speaking is wrong.
    pub(super) minimum: usize,
    /// Voices beyond this are merged with their nearest neighbour whatever their similarity.
    pub(super) maximum: Option<usize>,
}

struct LinkNode {
    window: usize,
    local: usize,
    seconds: f64,
    embedding: Option<Vec<f32>>,
}

struct LinkCluster {
    windows: std::collections::BTreeSet<usize>,
    nodes: Vec<usize>,
    sum: Vec<f32>,
}

impl LinkCluster {
    fn centroid(&self) -> Option<Vec<f32>> {
        unit(&self.sum)
    }
}

fn unit(vector: &[f32]) -> Option<Vec<f32>> {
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

fn dot(left: &[f32], right: &[f32]) -> f32 {
    left.iter().zip(right).map(|(a, b)| a * b).sum()
}

/// Joins per-window speakers into channel-wide voices. Every window speaker starts as its own
/// voice; the two most similar voices that never spoke in the same window (Community-1 already
/// told those apart) are merged while their centroids agree, then, past `maximum`, whatever is
/// nearest. Speakers with no usable centroid keep a voice of their own. Speaker indices are
/// renumbered by first appearance, and segment times are shifted to the channel.
pub(super) fn link_window_speakers(
    windows: &[WindowDiarization],
    target: &LinkTarget,
) -> Vec<anlg_transcribe_soniqo::DiarizationSegment> {
    let mut nodes: Vec<LinkNode> = Vec::new();
    let mut node_of: std::collections::HashMap<(usize, usize), usize> =
        std::collections::HashMap::new();
    for (window_index, window) in windows.iter().enumerate() {
        for segment in &window.diarization.segments {
            let key = (window_index, segment.speaker_index);
            let index = *node_of.entry(key).or_insert_with(|| {
                nodes.push(LinkNode {
                    window: window_index,
                    local: segment.speaker_index,
                    seconds: 0.0,
                    embedding: window
                        .diarization
                        .speaker_embeddings
                        .get(segment.speaker_index)
                        .and_then(|embedding| unit(embedding)),
                });
                nodes.len() - 1
            });
            nodes[index].seconds += (segment.end_seconds - segment.start_seconds).max(0.0);
        }
    }

    let mut clusters: Vec<Option<LinkCluster>> = nodes
        .iter()
        .enumerate()
        .map(|(index, node)| {
            let weight = node.seconds.max(0.1) as f32;
            Some(LinkCluster {
                windows: std::collections::BTreeSet::from([node.window]),
                nodes: vec![index],
                sum: node
                    .embedding
                    .as_ref()
                    .map(|embedding| embedding.iter().map(|value| value * weight).collect())
                    .unwrap_or_default(),
            })
        })
        .collect();

    loop {
        let live = clusters.iter().flatten().count();
        let over_maximum = target.maximum.is_some_and(|maximum| live > maximum);
        if live <= 1 || (!over_maximum && live <= target.minimum) {
            break;
        }
        let centroids: Vec<Option<Vec<f32>>> = clusters
            .iter()
            .map(|cluster| cluster.as_ref().and_then(LinkCluster::centroid))
            .collect();
        let mut best: Option<(f32, usize, usize)> = None;
        for left in 0..clusters.len() {
            let (Some(left_cluster), Some(left_centroid)) = (&clusters[left], &centroids[left])
            else {
                continue;
            };
            for right in left + 1..clusters.len() {
                let (Some(right_cluster), Some(right_centroid)) =
                    (&clusters[right], &centroids[right])
                else {
                    continue;
                };
                if !left_cluster.windows.is_disjoint(&right_cluster.windows) {
                    continue;
                }
                let similarity = dot(left_centroid, right_centroid);
                if best.is_none_or(|(score, _, _)| similarity > score) {
                    best = Some((similarity, left, right));
                }
            }
        }
        let Some((similarity, left, right)) = best else {
            break;
        };
        if similarity < SONIQO_WINDOW_LINK_MIN_SIMILARITY && !over_maximum {
            break;
        }
        let absorbed = clusters[right].take().expect("live cluster");
        let kept = clusters[left].as_mut().expect("live cluster");
        kept.windows.extend(absorbed.windows);
        kept.nodes.extend(absorbed.nodes);
        if kept.sum.len() == absorbed.sum.len() {
            for (value, other) in kept.sum.iter_mut().zip(&absorbed.sum) {
                *value += other;
            }
        }
    }

    let mut cluster_of_node = vec![0usize; nodes.len()];
    for (cluster_index, cluster) in clusters.iter().enumerate() {
        if let Some(cluster) = cluster {
            for node in &cluster.nodes {
                cluster_of_node[*node] = cluster_index;
            }
        }
    }

    let mut segments: Vec<(f64, f64, usize)> = Vec::new();
    for (window_index, window) in windows.iter().enumerate() {
        for segment in &window.diarization.segments {
            let node = node_of[&(window_index, segment.speaker_index)];
            debug_assert_eq!(nodes[node].local, segment.speaker_index);
            segments.push((
                segment.start_seconds + window.offset_seconds,
                segment.end_seconds + window.offset_seconds,
                cluster_of_node[node],
            ));
        }
    }
    segments.sort_by(|left, right| left.0.total_cmp(&right.0).then(left.2.cmp(&right.2)));
    let mut renumbered: std::collections::HashMap<usize, usize> = std::collections::HashMap::new();
    segments
        .into_iter()
        .map(|(start_seconds, end_seconds, cluster)| {
            let next = renumbered.len();
            anlg_transcribe_soniqo::DiarizationSegment {
                start_seconds,
                end_seconds,
                speaker_index: *renumbered.entry(cluster).or_insert(next),
            }
        })
        .collect()
}

fn transcribe_soniqo_channel_chunks(
    model: anlg_transcribe_soniqo::SoniqoModel,
    plan: SoniqoChannelPlan,
    language: Option<&str>,
    progress: Option<&SoniqoProgressReporter>,
    async_runtime: &tokio::runtime::Handle,
) -> std::result::Result<anlg_transcribe_soniqo::FileTranscript, String> {
    transcribe_soniqo_channel_chunks_with(
        model,
        plan,
        language,
        progress,
        async_runtime,
        transcribe_soniqo_samples,
    )
}

fn transcribe_soniqo_channel_chunks_with<F>(
    model: anlg_transcribe_soniqo::SoniqoModel,
    plan: SoniqoChannelPlan,
    language: Option<&str>,
    progress: Option<&SoniqoProgressReporter>,
    async_runtime: &tokio::runtime::Handle,
    mut transcribe: F,
) -> std::result::Result<anlg_transcribe_soniqo::FileTranscript, String>
where
    F: FnMut(
        anlg_transcribe_soniqo::SoniqoModel,
        &[f32],
        Option<&str>,
    ) -> std::result::Result<anlg_transcribe_soniqo::FileTranscript, String>,
{
    let mut transcript_chunks = Vec::new();
    let mut successful_chunks = 0usize;
    let mut failed_chunks = 0usize;
    let SoniqoChannelPlan {
        channel_index,
        duration_seconds,
        is_direct_mic,
        chunk_strategy,
        channel,
    } = plan;
    let mut chunks = SoniqoFileChunkIterator::new(channel.file, chunk_strategy, async_runtime)?;
    let mut next_chunk_index = 0usize;

    loop {
        ensure_local_batch_running(progress)?;
        let Some(chunk) = chunks.next() else {
            break;
        };
        ensure_local_batch_running(progress)?;
        let chunk = chunk?;
        let chunk_index = next_chunk_index;
        next_chunk_index += 1;
        let chunk_duration_ms =
            (chunk.sample_end - chunk.sample_start) * 1000 / TARGET_SAMPLE_RATE as usize;
        let chunk_rms = audio_rms(&chunk.samples);
        if is_direct_mic && chunk_rms < SONIQO_DIRECT_MIC_MIN_RMS {
            tracing::info!(
                anarlog.stt.provider.name = "soniqo",
                anarlog.stt.model = %model,
                channel.index = channel_index,
                chunk.index = chunk_index,
                audio.rms = chunk_rms,
                audio.minimum_rms = SONIQO_DIRECT_MIC_MIN_RMS,
                "soniqo_direct_mic_chunk_skipped"
            );
            continue;
        }

        let chunk_started_at = Instant::now();
        tracing::info!(
            anarlog.stt.provider.name = "soniqo",
            anarlog.stt.model = %model,
            channel.index = channel_index,
            chunk.index = chunk_index,
            chunk.sample_start = chunk.sample_start,
            chunk.sample_end = chunk.sample_end,
            chunk.sample_count = chunk.samples.len(),
            chunk.duration_ms = chunk_duration_ms,
            "soniqo_chunk_native_inference_start"
        );

        let transcribed = transcribe(model, &chunk.samples, language);
        ensure_local_batch_running(progress)?;
        let text = match transcribed {
            Ok(transcript) => {
                successful_chunks += 1;
                transcript.text
            }
            Err(_error) => {
                failed_chunks += 1;
                tracing::warn!(
                    anarlog.stt.provider.name = "soniqo",
                    anarlog.stt.model = %model,
                    channel.index = channel_index,
                    chunk.index = chunk_index,
                    elapsed_ms = chunk_started_at.elapsed().as_millis() as u64,
                    error.type = "local_inference_failed",
                    "soniqo_chunk_native_inference_failed"
                );
                continue;
            }
        };

        tracing::info!(
            anarlog.stt.provider.name = "soniqo",
            anarlog.stt.model = %model,
            channel.index = channel_index,
            chunk.index = chunk_index,
            elapsed_ms = chunk_started_at.elapsed().as_millis() as u64,
            transcript.text_chars = text.chars().count(),
            "soniqo_chunk_native_inference_completed"
        );

        let text = text.trim();
        if !text.is_empty() {
            transcript_chunks.push(anlg_transcribe_soniqo::FileTranscriptChunk {
                text: text.to_string(),
                start_seconds: chunk.sample_start as f64 / TARGET_SAMPLE_RATE as f64,
                duration_seconds: (chunk.sample_end - chunk.sample_start) as f64
                    / TARGET_SAMPLE_RATE as f64,
            });
        }
    }

    if successful_chunks == 0 && failed_chunks > 0 {
        return Err(format!(
            "Soniqo failed to transcribe all {failed_chunks} chunk(s) for channel {channel_index}."
        ));
    }

    if failed_chunks > 0 {
        tracing::warn!(
            anarlog.stt.provider.name = "soniqo",
            anarlog.stt.model = %model,
            channel.index = channel_index,
            chunk.success_count = successful_chunks,
            chunk.failed_count = failed_chunks,
            "soniqo_channel_completed_with_chunk_failures"
        );
    }

    if transcript_chunks.is_empty() {
        return Ok(anlg_transcribe_soniqo::FileTranscript::new(
            String::new(),
            duration_seconds,
        ));
    }

    Ok(anlg_transcribe_soniqo::FileTranscript::from_chunks(
        transcript_chunks,
        duration_seconds,
    ))
}

pub(super) fn audio_rms(samples: &[f32]) -> f64 {
    if samples.is_empty() {
        return 0.0;
    }

    let sum_of_squares = samples
        .iter()
        .map(|sample| f64::from(*sample).powi(2))
        .sum::<f64>();
    (sum_of_squares / samples.len() as f64).sqrt()
}

fn transcribe_soniqo_samples(
    model: anlg_transcribe_soniqo::SoniqoModel,
    samples: &[f32],
    language: Option<&str>,
) -> std::result::Result<anlg_transcribe_soniqo::FileTranscript, String> {
    let file = tempfile::Builder::new()
        .prefix("soniqo_channel_")
        .suffix(".wav")
        .tempfile()
        .map_err(|e| e.to_string())?;
    let spec = hound::WavSpec {
        channels: 1,
        sample_rate: TARGET_SAMPLE_RATE,
        bits_per_sample: 32,
        sample_format: hound::SampleFormat::Float,
    };

    {
        let mut writer = hound::WavWriter::create(file.path(), spec).map_err(|e| e.to_string())?;
        for sample in samples {
            writer.write_sample(*sample).map_err(|e| e.to_string())?;
        }
        writer.finalize().map_err(|e| e.to_string())?;
    }

    anlg_transcribe_soniqo::transcribe_file(model, file.path(), language).map_err(|e| e.to_string())
}

#[cfg(test)]
mod cancellation_tests {
    use std::sync::atomic::{AtomicBool, Ordering};

    use super::*;

    struct TestRuntime {
        cancelled: Arc<AtomicBool>,
    }

    impl BatchRuntime for TestRuntime {
        fn emit(&self, _event: BatchEvent) {}

        fn is_cancelled(&self) -> bool {
            self.cancelled.load(Ordering::Acquire)
        }
    }

    #[test]
    fn recovery_channel_files_never_fall_back_outside_the_capture_directory() {
        let root = tempfile::tempdir().unwrap();
        let recovery = root.path().join("audio-recovery");
        std::fs::create_dir(&recovery).unwrap();
        let file = create_channel_tempfile(Some(&recovery)).unwrap();
        assert!(file.path().starts_with(&recovery));
        std::fs::remove_dir_all(&recovery).unwrap();
        assert!(create_channel_tempfile(Some(&recovery)).is_err());
    }

    #[tokio::test]
    async fn cancellation_after_native_inference_skips_remaining_chunks() {
        let file = tempfile::Builder::new().suffix(".wav").tempfile().unwrap();
        let mut writer = hound::WavWriter::create(
            file.path(),
            hound::WavSpec {
                channels: 1,
                sample_rate: TARGET_SAMPLE_RATE,
                bits_per_sample: 32,
                sample_format: hound::SampleFormat::Float,
            },
        )
        .unwrap();
        for sample in [0.1f32, 0.2, 0.3] {
            writer.write_sample(sample).unwrap();
        }
        writer.finalize().unwrap();

        let cancelled = Arc::new(AtomicBool::new(false));
        let progress = SoniqoProgressReporter {
            runtime: Arc::new(TestRuntime {
                cancelled: cancelled.clone(),
            }),
            session_id: "cancel-test".to_string(),
        };
        let plan = SoniqoChannelPlan {
            channel_index: 0,
            duration_seconds: 3.0 / TARGET_SAMPLE_RATE as f64,
            is_direct_mic: false,
            chunk_strategy: SoniqoChunkStrategy::Fixed { max_samples: 1 },
            channel: ResampledChannelFile {
                file,
                sample_count: 3,
            },
        };
        let mut calls = 0usize;

        let error = transcribe_soniqo_channel_chunks_with(
            anlg_transcribe_soniqo::SoniqoModel::ParakeetBatch,
            plan,
            None,
            Some(&progress),
            &tokio::runtime::Handle::current(),
            |_, _, _| {
                calls += 1;
                cancelled.store(true, Ordering::Release);
                Ok(anlg_transcribe_soniqo::FileTranscript::new(
                    "first".to_string(),
                    1.0,
                ))
            },
        )
        .expect_err("cancellation should stop before the next chunk");

        assert_eq!(calls, 1);
        assert_eq!(error, LOCAL_BATCH_CANCELLED);
    }
}
