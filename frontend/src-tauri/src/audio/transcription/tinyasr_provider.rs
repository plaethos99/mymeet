// audio/transcription/tinyasr_provider.rs
//
// TinyASR transcription provider: offline, English, bundled with the app.

use super::provider::{TranscriptResult, TranscriptionError, TranscriptionProvider};
use async_trait::async_trait;

pub struct TinyAsrProvider;

#[async_trait]
impl TranscriptionProvider for TinyAsrProvider {
    async fn transcribe(
        &self,
        audio: Vec<f32>,
        _language: Option<String>, // the bundled model is used for English only
    ) -> std::result::Result<TranscriptResult, TranscriptionError> {
        crate::tiny_asr::transcribe(audio)
            .await
            .map(|text| TranscriptResult { text, confidence: None, is_partial: false })
            .map_err(|e| TranscriptionError::EngineFailed(e.to_string()))
    }

    async fn is_model_loaded(&self) -> bool {
        // Loads on demand, so a model freed by another job is not an error.
        crate::tiny_asr::is_available()
    }

    async fn get_current_model(&self) -> Option<String> {
        Some(crate::tiny_asr::MODEL_NAME.to_string())
    }

    fn provider_name(&self) -> &'static str {
        "TinyASR"
    }
}
