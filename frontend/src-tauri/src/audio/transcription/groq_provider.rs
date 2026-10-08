// audio/transcription/groq_provider.rs
//
// Cloud transcription through Groq's hosted Whisper (OpenAI-compatible
// /audio/transcriptions endpoint). Audio leaves the machine on this path.

use super::provider::{BatchPolicy, TranscriptionError, TranscriptionProvider, TranscriptResult};
use async_trait::async_trait;
use log::{info, warn};
use reqwest::{multipart, Client, StatusCode};
use std::sync::Mutex;
use std::time::Duration;

const GROQ_API_BASE: &str = "https://api.groq.com/openai/v1";
const SAMPLE_RATE: u32 = 16_000;
const REQUEST_TIMEOUT: Duration = Duration::from_secs(60);
const MAX_ATTEMPTS: u32 = 3;
/// Whisper's prompt is capped at 224 tokens; a few sentences of the previous
/// transcript keep wording and names consistent across requests.
const PROMPT_TAIL_CHARS: usize = 400;

pub const GROQ_TRANSCRIPTION_MODELS: &[&str] = &["whisper-large-v3-turbo", "whisper-large-v3"];
pub const DEFAULT_GROQ_TRANSCRIPTION_MODEL: &str = "whisper-large-v3-turbo";

/// Groq bills every request as at least 10 seconds, so short VAD segments are
/// merged before upload. The idle flush bounds how long finished speech waits
/// for more audio when the room goes quiet.
const GROQ_BATCH_POLICY: BatchPolicy = BatchPolicy {
    target_secs: 10.0,
    max_secs: 30.0,
    idle_flush: Duration::from_secs(3),
};

pub struct GroqProvider {
    client: Client,
    api_key: String,
    model: String,
    previous_text: Mutex<String>,
}

impl GroqProvider {
    pub fn new(api_key: String, model: String) -> Result<Self, String> {
        if api_key.trim().is_empty() {
            return Err("Groq API key is not set. Add it in Settings → Transcription.".to_string());
        }
        let model = if GROQ_TRANSCRIPTION_MODELS.contains(&model.as_str()) {
            model
        } else {
            warn!(
                "Unknown Groq transcription model '{}', using {}",
                model, DEFAULT_GROQ_TRANSCRIPTION_MODEL
            );
            DEFAULT_GROQ_TRANSCRIPTION_MODEL.to_string()
        };
        let client = Client::builder()
            .timeout(REQUEST_TIMEOUT)
            .build()
            .map_err(|e| format!("Failed to create HTTP client: {}", e))?;
        Ok(Self {
            client,
            api_key: api_key.trim().to_string(),
            model,
            previous_text: Mutex::new(String::new()),
        })
    }

    fn prompt_tail(&self) -> Option<String> {
        let previous = self.previous_text.lock().ok()?;
        if previous.is_empty() {
            return None;
        }
        let start = previous
            .char_indices()
            .rev()
            .nth(PROMPT_TAIL_CHARS.saturating_sub(1))
            .map(|(i, _)| i)
            .unwrap_or(0);
        Some(previous[start..].to_string())
    }

    fn remember(&self, text: &str) {
        if let Ok(mut previous) = self.previous_text.lock() {
            previous.push(' ');
            previous.push_str(text);
            // Keep the buffer bounded; only the tail is ever sent.
            if previous.len() > PROMPT_TAIL_CHARS * 4 {
                let cut = previous.len() - PROMPT_TAIL_CHARS * 2;
                let cut = (cut..previous.len())
                    .find(|&i| previous.is_char_boundary(i))
                    .unwrap_or(previous.len());
                previous.replace_range(..cut, "");
            }
        }
    }

    async fn send_once(
        &self,
        wav: &[u8],
        language: Option<&str>,
        translate: bool,
    ) -> Result<String, (bool, String)> {
        let file = multipart::Part::bytes(wav.to_vec())
            .file_name("audio.wav")
            .mime_str("audio/wav")
            .map_err(|e| (false, e.to_string()))?;
        let mut form = multipart::Form::new()
            .part("file", file)
            .text("model", self.model.clone())
            .text("response_format", "json")
            .text("temperature", "0");
        if let Some(lang) = language {
            form = form.text("language", lang.to_string());
        }
        if let Some(prompt) = self.prompt_tail() {
            form = form.text("prompt", prompt);
        }

        let endpoint = if translate { "translations" } else { "transcriptions" };
        let response = self
            .client
            .post(format!("{}/audio/{}", GROQ_API_BASE, endpoint))
            .bearer_auth(&self.api_key)
            .multipart(form)
            .send()
            .await
            .map_err(|e| (true, format!("Groq request failed: {}", e)))?;

        let status = response.status();
        if !status.is_success() {
            let retry_after = response
                .headers()
                .get("retry-after")
                .and_then(|v| v.to_str().ok())
                .and_then(|v| v.parse::<f64>().ok());
            let body = response.text().await.unwrap_or_default();
            let retryable = status == StatusCode::TOO_MANY_REQUESTS || status.is_server_error();
            if retryable {
                if let Some(secs) = retry_after {
                    tokio::time::sleep(Duration::from_secs_f64(secs.min(10.0))).await;
                }
            }
            return Err((retryable, format!("Groq returned {}: {}", status, body)));
        }

        #[derive(serde::Deserialize)]
        struct GroqTranscription {
            text: String,
        }
        response
            .json::<GroqTranscription>()
            .await
            .map(|r| r.text)
            .map_err(|e| (false, format!("Failed to parse Groq response: {}", e)))
    }
}

#[async_trait]
impl TranscriptionProvider for GroqProvider {
    async fn transcribe(
        &self,
        audio: Vec<f32>,
        language: Option<String>,
    ) -> std::result::Result<TranscriptResult, TranscriptionError> {
        // Groq rejects clips shorter than 0.01s; anything under ~0.3s is noise.
        let minimum = (SAMPLE_RATE as f32 * 0.3) as usize;
        if audio.len() < minimum {
            return Err(TranscriptionError::AudioTooShort {
                samples: audio.len(),
                minimum,
            });
        }

        let (language, translate) = match language.as_deref() {
            Some("auto") | None => (None, false),
            Some("auto-translate") => (None, true),
            Some(lang) => (Some(lang), false),
        };
        let wav = encode_wav_pcm16(&audio, SAMPLE_RATE);

        let mut last_error = String::new();
        for attempt in 1..=MAX_ATTEMPTS {
            match self.send_once(&wav, language, translate).await {
                Ok(text) => {
                    let text = text.trim().to_string();
                    if !text.is_empty() {
                        self.remember(&text);
                    }
                    return Ok(TranscriptResult {
                        text,
                        confidence: None,
                        is_partial: false,
                    });
                }
                Err((retryable, message)) => {
                    warn!("Groq transcription attempt {}/{} failed: {}", attempt, MAX_ATTEMPTS, message);
                    last_error = message;
                    if !retryable || attempt == MAX_ATTEMPTS {
                        break;
                    }
                    tokio::time::sleep(Duration::from_millis(500 * 2u64.pow(attempt - 1))).await;
                }
            }
        }
        Err(TranscriptionError::EngineFailed(last_error))
    }

    async fn is_model_loaded(&self) -> bool {
        true
    }

    async fn get_current_model(&self) -> Option<String> {
        Some(self.model.clone())
    }

    fn provider_name(&self) -> &'static str {
        "Groq Whisper"
    }

    fn batch_policy(&self) -> Option<BatchPolicy> {
        Some(GROQ_BATCH_POLICY)
    }
}

/// Encode mono f32 samples as a 16-bit PCM WAV file.
pub fn encode_wav_pcm16(samples: &[f32], sample_rate: u32) -> Vec<u8> {
    let data_len = (samples.len() * 2) as u32;
    let mut wav = Vec::with_capacity(44 + data_len as usize);
    wav.extend_from_slice(b"RIFF");
    wav.extend_from_slice(&(36 + data_len).to_le_bytes());
    wav.extend_from_slice(b"WAVE");
    wav.extend_from_slice(b"fmt ");
    wav.extend_from_slice(&16u32.to_le_bytes()); // fmt chunk size
    wav.extend_from_slice(&1u16.to_le_bytes()); // PCM
    wav.extend_from_slice(&1u16.to_le_bytes()); // mono
    wav.extend_from_slice(&sample_rate.to_le_bytes());
    wav.extend_from_slice(&(sample_rate * 2).to_le_bytes()); // byte rate
    wav.extend_from_slice(&2u16.to_le_bytes()); // block align
    wav.extend_from_slice(&16u16.to_le_bytes()); // bits per sample
    wav.extend_from_slice(b"data");
    wav.extend_from_slice(&data_len.to_le_bytes());
    for &sample in samples {
        let value = (sample.clamp(-1.0, 1.0) * i16::MAX as f32) as i16;
        wav.extend_from_slice(&value.to_le_bytes());
    }
    info!(
        "Encoded {:.1}s of audio as {} byte WAV for Groq",
        samples.len() as f32 / sample_rate as f32,
        wav.len()
    );
    wav
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wav_header_matches_payload() {
        let wav = encode_wav_pcm16(&[0.0, 1.0, -1.0, 0.5], 16_000);
        assert_eq!(&wav[0..4], b"RIFF");
        assert_eq!(&wav[8..12], b"WAVE");
        assert_eq!(u32::from_le_bytes(wav[4..8].try_into().unwrap()), 36 + 8);
        assert_eq!(u32::from_le_bytes(wav[40..44].try_into().unwrap()), 8);
        assert_eq!(wav.len(), 44 + 8);
        assert_eq!(i16::from_le_bytes(wav[46..48].try_into().unwrap()), i16::MAX);
        assert_eq!(i16::from_le_bytes(wav[48..50].try_into().unwrap()), -i16::MAX);
    }

    #[test]
    fn rejects_missing_key_and_normalizes_unknown_model() {
        assert!(GroqProvider::new("  ".into(), DEFAULT_GROQ_TRANSCRIPTION_MODEL.into()).is_err());
        let provider = GroqProvider::new("key".into(), "llama-3.3-70b-versatile".into()).unwrap();
        assert_eq!(provider.model, DEFAULT_GROQ_TRANSCRIPTION_MODEL);
    }

    #[test]
    fn prompt_tail_is_bounded_and_char_safe() {
        let provider = GroqProvider::new("key".into(), DEFAULT_GROQ_TRANSCRIPTION_MODEL.into()).unwrap();
        assert!(provider.prompt_tail().is_none());
        for _ in 0..200 {
            provider.remember("héllo wörld");
        }
        let tail = provider.prompt_tail().unwrap();
        assert!(tail.chars().count() <= PROMPT_TAIL_CHARS);
        assert!(tail.ends_with("héllo wörld"));
    }
}
