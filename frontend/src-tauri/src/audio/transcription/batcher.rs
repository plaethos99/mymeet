// audio/transcription/batcher.rs
//
// Merges consecutive VAD segments into larger requests for providers that
// declare a BatchPolicy, and tracks in-flight work so live Q&A can wait for
// the latest speech to be transcribed before reading the transcript.

use super::provider::BatchPolicy;
use crate::audio::AudioChunk;
use log::info;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::LazyLock;
use std::time::Duration;
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender};
use tokio::sync::Notify;

const TARGET_SAMPLE_RATE: u32 = 16_000;
/// Real silence between merged segments is kept up to this length so
/// recording-relative timestamps stay close to the truth.
const MAX_GAP_SECS: f64 = 0.5;
/// The live VAD closes a segment only after 500ms of silence, so a question
/// that is still being spoken (or just ended) hasn't reached the transcriber
/// yet. Wait at most this long for it; never wait when nobody is speaking.
const VAD_SETTLE_MAX: Duration = Duration::from_millis(800);

static FLUSH_REQUEST: LazyLock<Notify> = LazyLock::new(Notify::new);
static SESSION_ACTIVE: AtomicBool = AtomicBool::new(false);
static LIVE_SPEECH_ACTIVE: AtomicBool = AtomicBool::new(false);
static HAS_BUFFERED_AUDIO: AtomicBool = AtomicBool::new(false);
static CHUNKS_DISPATCHED: AtomicU64 = AtomicU64::new(0);
static CHUNKS_FINISHED: AtomicU64 = AtomicU64::new(0);

/// Reset in-flight counters at the start of a transcription session.
pub fn reset_progress() {
    SESSION_ACTIVE.store(true, Ordering::SeqCst);
    HAS_BUFFERED_AUDIO.store(false, Ordering::SeqCst);
    CHUNKS_DISPATCHED.store(0, Ordering::SeqCst);
    CHUNKS_FINISHED.store(0, Ordering::SeqCst);
}

/// Called once the recording's audio input has closed.
pub fn mark_session_finished() {
    SESSION_ACTIVE.store(false, Ordering::SeqCst);
    LIVE_SPEECH_ACTIVE.store(false, Ordering::SeqCst);
}

/// Updated by the audio pipeline after every VAD step.
pub fn set_live_speech_active(active: bool) {
    LIVE_SPEECH_ACTIVE.store(active, Ordering::Relaxed);
}

pub fn mark_dispatched() {
    CHUNKS_DISPATCHED.fetch_add(1, Ordering::SeqCst);
}

/// Marks one dispatched chunk as finished when dropped, so every exit path of
/// the worker loop (including `continue`) is counted.
pub struct FinishedGuard;

impl Drop for FinishedGuard {
    fn drop(&mut self) {
        CHUNKS_FINISHED.fetch_add(1, Ordering::SeqCst);
    }
}

/// Send any buffered speech now and wait (up to `timeout`) until every
/// dispatched chunk has been transcribed. Returns false on timeout.
pub async fn flush_and_wait_idle(timeout: Duration) -> bool {
    let settle_until = tokio::time::Instant::now() + VAD_SETTLE_MAX;
    while SESSION_ACTIVE.load(Ordering::SeqCst)
        && LIVE_SPEECH_ACTIVE.load(Ordering::Relaxed)
        && tokio::time::Instant::now() < settle_until
    {
        tokio::time::sleep(Duration::from_millis(40)).await;
    }
    if HAS_BUFFERED_AUDIO.load(Ordering::SeqCst) {
        FLUSH_REQUEST.notify_one();
    }
    let deadline = tokio::time::Instant::now() + timeout;
    loop {
        let buffered = HAS_BUFFERED_AUDIO.load(Ordering::SeqCst);
        let dispatched = CHUNKS_DISPATCHED.load(Ordering::SeqCst);
        let finished = CHUNKS_FINISHED.load(Ordering::SeqCst);
        if !buffered && finished >= dispatched {
            return true;
        }
        if tokio::time::Instant::now() >= deadline {
            return false;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

struct PendingBatch {
    chunk: AudioChunk,
    end_time: f64,
}

impl PendingBatch {
    fn secs(&self) -> f32 {
        self.chunk.data.len() as f32 / TARGET_SAMPLE_RATE as f32
    }
}

fn to_16k(chunk: AudioChunk) -> AudioChunk {
    if chunk.sample_rate == TARGET_SAMPLE_RATE {
        return chunk;
    }
    AudioChunk {
        data: crate::audio::audio_processing::resample_audio(
            &chunk.data,
            chunk.sample_rate,
            TARGET_SAMPLE_RATE,
        ),
        sample_rate: TARGET_SAMPLE_RATE,
        ..chunk
    }
}

/// Merge `next` onto `batch`, preserving up to MAX_GAP_SECS of real silence.
fn append(batch: &mut PendingBatch, next: AudioChunk) {
    let gap = (next.timestamp - batch.end_time).clamp(0.0, MAX_GAP_SECS);
    let gap_samples = (gap * TARGET_SAMPLE_RATE as f64) as usize;
    batch.chunk.data.extend(std::iter::repeat(0.0).take(gap_samples));
    batch.end_time = next.timestamp + next.data.len() as f64 / TARGET_SAMPLE_RATE as f64;
    batch.chunk.data.extend(next.data);
}

fn start_batch(chunk: AudioChunk) -> PendingBatch {
    let end_time = chunk.timestamp + chunk.data.len() as f64 / TARGET_SAMPLE_RATE as f64;
    PendingBatch { chunk, end_time }
}

/// Dispatcher used instead of the per-segment loop when the provider has a
/// BatchPolicy. Returns once the input channel closes and the remainder is sent.
pub async fn dispatch_batched(
    mut receiver: UnboundedReceiver<AudioChunk>,
    work_sender: &UnboundedSender<AudioChunk>,
    policy: BatchPolicy,
    mut on_dispatch: impl FnMut(),
) {
    let mut pending: Option<PendingBatch> = None;

    let mut send = |batch: PendingBatch| -> bool {
        info!(
            "📦 Dispatching batched chunk {} ({:.1}s of speech)",
            batch.chunk.chunk_id,
            batch.secs()
        );
        HAS_BUFFERED_AUDIO.store(false, Ordering::SeqCst);
        mark_dispatched();
        on_dispatch();
        work_sender.send(batch.chunk).is_ok()
    };

    loop {
        let received = if pending.is_some() {
            tokio::select! {
                chunk = receiver.recv() => Some(chunk),
                _ = tokio::time::sleep(policy.idle_flush) => None,
                _ = FLUSH_REQUEST.notified() => None,
            }
        } else {
            Some(receiver.recv().await)
        };

        match received {
            Some(Some(chunk)) => {
                let chunk = to_16k(chunk);
                if chunk.data.is_empty() {
                    continue;
                }
                let chunk_secs = chunk.data.len() as f32 / TARGET_SAMPLE_RATE as f32;
                pending = match pending.take() {
                    Some(batch) if batch.secs() + chunk_secs > policy.max_secs => {
                        if !send(batch) {
                            return;
                        }
                        Some(start_batch(chunk))
                    }
                    Some(mut batch) => {
                        append(&mut batch, chunk);
                        Some(batch)
                    }
                    None => Some(start_batch(chunk)),
                };
                HAS_BUFFERED_AUDIO.store(true, Ordering::SeqCst);
                if pending.as_ref().is_some_and(|b| b.secs() >= policy.target_secs) {
                    if !send(pending.take().unwrap()) {
                        return;
                    }
                }
            }
            // Input closed (recording stopped): send the remainder and finish.
            Some(None) => {
                if let Some(batch) = pending.take() {
                    send(batch);
                }
                HAS_BUFFERED_AUDIO.store(false, Ordering::SeqCst);
                return;
            }
            // Idle timeout or explicit flush request.
            None => {
                if let Some(batch) = pending.take() {
                    if !send(batch) {
                        return;
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::audio::RecordingDeviceType;

    fn chunk(id: u64, start: f64, secs: f32) -> AudioChunk {
        AudioChunk {
            data: vec![0.1; (secs * TARGET_SAMPLE_RATE as f32) as usize],
            sample_rate: TARGET_SAMPLE_RATE,
            timestamp: start,
            chunk_id: id,
            device_type: RecordingDeviceType::Microphone,
        }
    }

    const POLICY: BatchPolicy = BatchPolicy {
        target_secs: 10.0,
        max_secs: 30.0,
        idle_flush: Duration::from_millis(100),
    };

    #[tokio::test]
    async fn merges_short_segments_until_target_and_flushes_remainder() {
        let (in_tx, in_rx) = tokio::sync::mpsc::unbounded_channel();
        let (out_tx, mut out_rx) = tokio::sync::mpsc::unbounded_channel();
        for i in 0..5 {
            in_tx.send(chunk(i, i as f64 * 4.0, 3.0)).unwrap();
        }
        drop(in_tx);
        dispatch_batched(in_rx, &out_tx, POLICY, || {}).await;
        drop(out_tx);

        let first = out_rx.recv().await.unwrap();
        assert_eq!(first.chunk_id, 0);
        assert_eq!(first.timestamp, 0.0);
        // 3 segments of 3s plus two 0.5s gaps (real gaps were 1s, capped) = 10s.
        assert_eq!(first.data.len(), 10 * 16_000);
        let rest = out_rx.recv().await.unwrap();
        assert_eq!(rest.chunk_id, 3);
        assert_eq!(rest.data.len(), (6.5 * 16_000.0) as usize);
        assert!(out_rx.recv().await.is_none());
    }

    #[tokio::test]
    async fn idle_timeout_sends_partial_batch() {
        let (in_tx, in_rx) = tokio::sync::mpsc::unbounded_channel();
        let (out_tx, mut out_rx) = tokio::sync::mpsc::unbounded_channel();
        let task = tokio::spawn(async move { dispatch_batched(in_rx, &out_tx, POLICY, || {}).await });
        in_tx.send(chunk(7, 0.0, 2.0)).unwrap();
        let sent = tokio::time::timeout(Duration::from_secs(1), out_rx.recv()).await.unwrap().unwrap();
        assert_eq!(sent.chunk_id, 7);
        drop(in_tx);
        task.await.unwrap();
    }

    #[tokio::test]
    async fn oversized_append_starts_new_batch() {
        let (in_tx, in_rx) = tokio::sync::mpsc::unbounded_channel();
        let (out_tx, mut out_rx) = tokio::sync::mpsc::unbounded_channel();
        in_tx.send(chunk(1, 0.0, 8.0)).unwrap();
        in_tx.send(chunk(2, 8.0, 25.0)).unwrap();
        drop(in_tx);
        dispatch_batched(in_rx, &out_tx, POLICY, || {}).await;
        assert_eq!(out_rx.recv().await.unwrap().chunk_id, 1);
        assert_eq!(out_rx.recv().await.unwrap().chunk_id, 2);
    }
}
