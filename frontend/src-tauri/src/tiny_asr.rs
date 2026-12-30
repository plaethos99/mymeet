// tiny_asr.rs
//
// TinyASR: small offline speech recognition (vendor/tinyasr, Apache-2.0).
//
// The English model (~40 MB with its voice detector) ships in the app folder at
// `models/tinyasr`, so it works on first start without a download. A copy in
// the data folder (`data/models/tinyasr`) is used when the app folder has none.

use anyhow::{anyhow, Result};
use log::info;
use serde::Serialize;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

pub const PROVIDER: &str = "tinyasr";
pub const MODEL_NAME: &str = "tinyasr-en";

const ASR_FILE: &str = "en-ru-uk.tzf";
const VAD_FILE: &str = "silero_vad.onnx";
/// The model file also holds Russian and Ukrainian; TinyASR never guesses the
/// language, so it has to be named.
const LANGUAGE: &str = "en";
/// Leaves most of the CPU to the call itself; more threads gain little.
const THREADS: usize = 2;
/// Silence added around each segment: the app cuts segments tight to the
/// speech, and the model punctuates better with a pause to hear.
const PAD_SAMPLES: usize = 8000;

static MODELS: Mutex<Option<Arc<tinyasr::Models>>> = Mutex::new(None);

fn candidate_dirs() -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    if let Some(exe_dir) = std::env::current_exe().ok().and_then(|p| p.parent().map(PathBuf::from)) {
        dirs.push(exe_dir.join("models").join("tinyasr"));
    }
    if let Some(data) = crate::paths::fallback_data_dir() {
        dirs.push(data.join("models").join("tinyasr"));
    }
    // Development builds and tests use the copy made by scripts/fetch-tinyasr.sh.
    #[cfg(any(debug_assertions, test))]
    dirs.push(PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("models").join("tinyasr"));
    dirs
}

fn model_dir() -> Option<PathBuf> {
    candidate_dirs()
        .into_iter()
        .find(|d| d.join(ASR_FILE).is_file() && d.join(VAD_FILE).is_file())
}

pub fn is_available() -> bool {
    model_dir().is_some()
}

/// Transcription engine used until the user picks one: TinyASR when its model
/// is present, otherwise Parakeet (which the app can download).
pub fn default_transcript_config() -> (&'static str, &'static str) {
    if is_available() {
        (PROVIDER, MODEL_NAME)
    } else {
        ("parakeet", crate::config::DEFAULT_PARAKEET_MODEL)
    }
}

pub fn is_loaded() -> bool {
    MODELS.lock().unwrap_or_else(|e| e.into_inner()).is_some()
}

/// Free the model's memory. A transcription in progress keeps its own handle.
pub fn unload() {
    if MODELS.lock().unwrap_or_else(|e| e.into_inner()).take().is_some() {
        info!("TinyASR model unloaded");
    }
}

fn load_blocking() -> Result<Arc<tinyasr::Models>> {
    let mut slot = MODELS.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(models) = slot.as_ref() {
        return Ok(models.clone());
    }
    let dir = model_dir().ok_or_else(|| {
        anyhow!("The TinyASR model files are missing. Extract the MyMeeting folder again, or choose another transcription model in Settings.")
    })?;
    let started = std::time::Instant::now();
    let mut models = tinyasr::Models::load_file(dir.join(ASR_FILE), dir.join(VAD_FILE))
        .map_err(|e| anyhow!("Could not load the TinyASR model from {}: {}", dir.display(), e))?;
    models.set_threads(THREADS);
    info!("TinyASR model loaded from {} in {:?}", dir.display(), started.elapsed());
    let models = Arc::new(models);
    *slot = Some(models.clone());
    Ok(models)
}

pub async fn load() -> Result<()> {
    tokio::task::spawn_blocking(|| load_blocking().map(|_| ()))
        .await
        .map_err(|e| anyhow!("Loading TinyASR failed: {}", e))?
}

/// Transcribe 16 kHz mono speech.
pub async fn transcribe(samples: Vec<f32>) -> Result<String> {
    tokio::task::spawn_blocking(move || {
        let models = load_blocking()?;
        transcribe_blocking(&models, &samples)
    })
    .await
    .map_err(|e| anyhow!("TinyASR stopped unexpectedly: {}", e))?
}

fn transcribe_blocking(models: &tinyasr::Models, samples: &[f32]) -> Result<String> {
    let pad = [0.0f32; PAD_SAMPLES];
    let mut job = tinyasr::Transcription::new(models, LANGUAGE, tinyasr::DEFAULT_BEAM)
        .map_err(|e| anyhow!("{}", e))?;
    job.push(&pad);
    job.push(samples);
    job.push(&pad);
    job.finish();

    let mut text = String::new();
    for word in job.flatten() {
        if !word.join && !text.is_empty() {
            text.push(' ');
        }
        text.push_str(&word.text);
    }
    Ok(text.trim().to_string())
}

// ============================================================================
// COMMANDS (same shape as the other local engines, for the shared UI checks)
// ============================================================================

#[derive(Debug, Serialize)]
pub struct TinyAsrModelInfo {
    pub name: String,
    pub size_mb: u32,
    pub status: &'static str,
}

#[tauri::command]
pub async fn tinyasr_init() -> Result<(), String> {
    Ok(())
}

#[tauri::command]
pub async fn tinyasr_has_available_models() -> Result<bool, String> {
    Ok(is_available())
}

#[tauri::command]
pub async fn tinyasr_get_available_models() -> Result<Vec<TinyAsrModelInfo>, String> {
    Ok(vec![TinyAsrModelInfo {
        name: MODEL_NAME.to_string(),
        size_mb: 39,
        status: if is_available() { "Available" } else { "Missing" },
    }])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn silence_gives_no_text() {
        if !is_available() {
            eprintln!("skipped: run scripts/fetch-tinyasr.sh to test TinyASR");
            return;
        }
        assert_eq!(transcribe(vec![0.0; 32_000]).await.unwrap(), "");
        assert_eq!(transcribe(Vec::new()).await.unwrap(), "");
    }

    /// Set TINYASR_TEST_WAV (16 kHz mono 16-bit) and TINYASR_TEST_TEXT to check
    /// real speech.
    #[tokio::test]
    async fn transcribes_speech() {
        let (Ok(wav), Ok(expected)) = (std::env::var("TINYASR_TEST_WAV"), std::env::var("TINYASR_TEST_TEXT")) else {
            eprintln!("skipped: TINYASR_TEST_WAV and TINYASR_TEST_TEXT not set");
            return;
        };
        let bytes = std::fs::read(wav).unwrap();
        let start = bytes.windows(4).position(|w| w == b"data").unwrap() + 8;
        let samples: Vec<f32> = bytes[start..]
            .chunks_exact(2)
            .map(|c| i16::from_le_bytes([c[0], c[1]]) as f32 / 32768.0)
            .collect();
        let text = transcribe(samples).await.unwrap();
        assert!(text.contains(&expected), "got: {text}");
        assert!(is_loaded());
    }
}
