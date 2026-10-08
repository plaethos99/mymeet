// live_assist/commands.rs
//
// Tauri commands for Live Assist: ask a question about the meeting in
// progress and stream the answer back through `live-assist-event`.

use super::brief::{self, MeetingBrief};
use super::prompt::{build_messages, AskMode, PreviousReply, TranscriptLine};
use super::settings::{self, Backend, LiveAssistSettings};
use super::stream::{build_request, stream_chat};
use crate::database::repositories::setting::SettingsRepository;
use crate::state::AppState;
use log::{info, warn};
use reqwest::Client;
use serde::Serialize;
use std::collections::HashMap;
use std::sync::{LazyLock, Mutex};
use std::time::Duration;
use tauri::{AppHandle, Emitter, Runtime, State};
use tokio_util::sync::CancellationToken;

const EVENT_NAME: &str = "live-assist-event";
/// How long a question waits for speech that is still being transcribed.
/// Kept short: answering fast matters more than the last half-sentence.
const TRANSCRIPT_CATCH_UP: Duration = Duration::from_millis(2500);

static ACTIVE_REQUESTS: LazyLock<Mutex<HashMap<String, CancellationToken>>> =
    LazyLock::new(|| Mutex::new(HashMap::new()));
static HTTP_CLIENT: LazyLock<Client> = LazyLock::new(Client::new);

/// Progress of one answer, sent to the desktop window or a remote viewer.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LiveAssistEvent<'a> {
    request_id: &'a str,
    /// "status" | "delta" | "reset" | "done" | "error"
    kind: &'static str,
    text: Option<String>,
    backend: Option<&'static str>,
    model: Option<String>,
    provider: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AskResult {
    pub answer: String,
    pub backend: &'static str,
    pub model: String,
    /// Upstream provider OpenRouter routed to, when reported.
    pub provider: Option<String>,
    pub used_fallback: bool,
    pub transcript_segments: usize,
    /// False if the question went out before all speech was transcribed.
    pub transcript_caught_up: bool,
    pub usage: Option<serde_json::Value>,
}

fn emit<R: Runtime>(app: &AppHandle<R>, event: LiveAssistEvent) {
    if let Err(e) = app.emit(EVENT_NAME, &event) {
        warn!("Live Assist: failed to emit {} event: {}", event.kind, e);
    }
}

/// Removes the request's cancellation token however the ask ends.
struct ActiveRequest(String);

impl Drop for ActiveRequest {
    fn drop(&mut self) {
        if let Ok(mut active) = ACTIVE_REQUESTS.lock() {
            active.remove(&self.0);
        }
    }
}

pub(crate) async fn api_key_for(
    backend: Backend,
    settings: &LiveAssistSettings,
    state: &State<'_, AppState>,
) -> Option<String> {
    match backend {
        Backend::DeepSeek => settings.deepseek_api_key.clone(),
        Backend::Local => None,
        Backend::OpenRouter => match settings.openrouter_api_key.clone() {
            Some(key) => Some(key),
            // Reuse the key already saved for OpenRouter summaries.
            None => SettingsRepository::get_api_key(state.db_manager.pool(), "openrouter")
                .await
                .ok()
                .flatten(),
        },
    }
}

#[tauri::command]
pub async fn live_assist_get_settings<R: Runtime>(app: AppHandle<R>) -> Result<LiveAssistSettings, String> {
    Ok(settings::load(&app))
}

#[tauri::command]
pub async fn live_assist_save_settings<R: Runtime>(
    app: AppHandle<R>,
    settings: LiveAssistSettings,
) -> Result<LiveAssistSettings, String> {
    let chain: Vec<String> = settings
        .chain
        .iter()
        .filter(|step| step.enabled)
        .map(|step| step.label())
        .collect();
    info!(
        "Live Assist settings saved: chain=[{}], sort={}, effort={}",
        chain.join(" → "),
        settings.openrouter_sort,
        settings.reasoning_effort
    );
    settings::save(&app, settings)
}

#[tauri::command]
pub async fn live_assist_get_brief() -> Result<MeetingBrief, String> {
    Ok(brief::current())
}

#[tauri::command]
pub async fn live_assist_save_brief<R: Runtime>(
    app: AppHandle<R>,
    brief: MeetingBrief,
) -> Result<MeetingBrief, String> {
    info!(
        "Live Assist brief saved: {} name(s), {} agenda item(s)",
        brief.names().len(),
        brief.agenda_items().len()
    );
    brief::save(&app, brief)
}

#[tauri::command]
pub async fn live_assist_cancel(request_id: String) -> Result<bool, String> {
    let token = ACTIVE_REQUESTS
        .lock()
        .map_err(|e| e.to_string())?
        .get(&request_id)
        .cloned();
    Ok(token.map(|t| t.cancel()).is_some())
}

#[tauri::command]
pub async fn live_assist_ask<R: Runtime>(
    app: AppHandle<R>,
    state: State<'_, AppState>,
    request_id: String,
    question: String,
    mode: AskMode,
    previous_replies: Option<Vec<PreviousReply>>,
) -> Result<AskResult, String> {
    let previous = previous_replies.unwrap_or_default();
    let sink: &(dyn Fn(LiveAssistEvent) + Send + Sync) = &|event| emit(&app, event);
    run_ask(&app, &state, &request_id, &question, mode, &previous, sink).await
}

/// Answer one request, reporting progress (status, deltas, done/error) to
/// `sink`. Shared by the desktop window and remote access.
pub async fn run_ask<R: Runtime>(
    app: &AppHandle<R>,
    state: &State<'_, AppState>,
    request_id: &str,
    question: &str,
    mode: AskMode,
    previous: &[PreviousReply],
    sink: &(dyn Fn(LiveAssistEvent) + Send + Sync),
) -> Result<AskResult, String> {
    if mode == AskMode::Answer && question.trim().is_empty() {
        return Err("Type a question first.".to_string());
    }

    let cancel = CancellationToken::new();
    ACTIVE_REQUESTS
        .lock()
        .map_err(|e| e.to_string())?
        .insert(request_id.to_string(), cancel.clone());
    let _active = ActiveRequest(request_id.to_string());

    let result = ask_inner(app, state, request_id, question, mode, previous, &cancel, sink).await;
    match &result {
        Ok(done) => sink(LiveAssistEvent {
            request_id,
            kind: "done",
            text: None,
            backend: Some(done.backend),
            model: Some(done.model.clone()),
            provider: done.provider.clone(),
        }),
        Err(message) => sink(LiveAssistEvent {
            request_id,
            kind: "error",
            text: Some(message.clone()),
            backend: None,
            model: None,
            provider: None,
        }),
    }
    result
}

async fn ask_inner<R: Runtime>(
    app: &AppHandle<R>,
    state: &State<'_, AppState>,
    request_id: &str,
    question: &str,
    mode: AskMode,
    previous: &[PreviousReply],
    cancel: &CancellationToken,
    sink: &(dyn Fn(LiveAssistEvent) + Send + Sync),
) -> Result<AskResult, String> {
    let settings = settings::load(app);

    // Let speech that was just spoken reach the transcript before asking.
    let caught_up = crate::audio::transcription::batcher::flush_and_wait_idle(TRANSCRIPT_CATCH_UP).await;
    if cancel.is_cancelled() {
        return Err("Cancelled".to_string());
    }

    let segments = crate::audio::recording_commands::get_transcript_history().await?;
    if segments.is_empty() {
        return Err("No transcript yet. Start recording and let a little speech come through first.".to_string());
    }
    let meeting_name = crate::audio::recording_commands::get_recording_meeting_name()
        .await
        .ok()
        .flatten();
    let lines: Vec<TranscriptLine> = segments
        .iter()
        .map(|s| TranscriptLine { start_secs: s.audio_start_time, text: &s.text })
        .collect();
    let messages = build_messages(&brief::current(), meeting_name.as_deref(), &lines, mode, question, previous);

    let steps: Vec<_> = settings.chain.iter().filter(|step| step.enabled).collect();
    let mut errors: Vec<String> = Vec::new();
    for (attempt, step) in steps.into_iter().enumerate() {
        let backend = step.backend;
        let label = step.label();

        if backend == Backend::Local {
            if attempt > 0 {
                sink(LiveAssistEvent {
                    request_id,
                    kind: "status",
                    text: Some(format!(
                        "{} — answering offline with {} (slower)…",
                        errors.last().map(String::as_str).unwrap_or("Cloud models unavailable"),
                        label
                    )),
                    backend: Some(backend.label()),
                    model: Some(step.model.clone()),
                    provider: None,
                });
            }
            info!("Live Assist: asking {} (offline) with {} transcript segments", label, segments.len());
            let started = std::time::Instant::now();
            match super::local::generate(app, &step.model, &messages, cancel).await {
                Ok(answer) => {
                    info!("Live Assist: {} answered in {:?}", label, started.elapsed());
                    sink(LiveAssistEvent {
                        request_id,
                        kind: "delta",
                        text: Some(answer.clone()),
                        backend: Some(backend.label()),
                        model: None,
                        provider: None,
                    });
                    return Ok(AskResult {
                        answer,
                        backend: backend.label(),
                        model: step.model.clone(),
                        provider: None,
                        used_fallback: attempt > 0,
                        transcript_segments: segments.len(),
                        transcript_caught_up: caught_up,
                        usage: None,
                    });
                }
                Err(_) if cancel.is_cancelled() => return Err("Cancelled".to_string()),
                Err(e) => {
                    warn!("Live Assist: {} failed: {}", label, e);
                    errors.push(format!("{}: {}", label, e));
                    continue;
                }
            }
        }

        let request = match build_request(step, &settings, api_key_for(backend, &settings, state).await, &messages) {
            Ok(request) => request,
            Err(e) => {
                errors.push(format!("{}: {}", label, e));
                continue;
            }
        };

        if attempt > 0 {
            sink(LiveAssistEvent {
                request_id,
                kind: "status",
                text: Some(format!(
                    "{} — trying {}…",
                    errors.last().map(String::as_str).unwrap_or("Previous model unavailable"),
                    label
                )),
                backend: Some(backend.label()),
                model: Some(request.model.clone()),
                provider: None,
            });
        }
        info!(
            "Live Assist: asking {} with {} transcript segments, mode={:?}",
            label,
            segments.len(),
            mode
        );

        let started = std::time::Instant::now();
        let mut first_token_logged = false;
        let outcome = stream_chat(&HTTP_CLIENT, &request, cancel, |delta| {
            if !first_token_logged {
                first_token_logged = true;
                info!("Live Assist: first token from {} after {:?}", label, started.elapsed());
            }
            sink(LiveAssistEvent {
                request_id,
                kind: "delta",
                text: Some(delta.to_string()),
                backend: Some(backend.label()),
                model: None,
                provider: None,
            });
        })
        .await;

        match outcome {
            Ok(outcome) => {
                info!(
                    "Live Assist: {} answered in {:?} (provider: {:?}, finish: {:?})",
                    label,
                    started.elapsed(),
                    outcome.provider,
                    outcome.finish_reason
                );
                return Ok(AskResult {
                    answer: outcome.text,
                    backend: backend.label(),
                    model: request.model,
                    provider: outcome.provider,
                    used_fallback: attempt > 0,
                    transcript_segments: segments.len(),
                    transcript_caught_up: caught_up,
                    usage: outcome.usage,
                });
            }
            Err(e) if e.cancelled => return Err("Cancelled".to_string()),
            Err(e) => {
                warn!("Live Assist: {} failed: {}", label, e.message);
                if e.emitted_any {
                    // Part of an answer is already on screen; the next model's
                    // answer would not continue it, so start over cleanly.
                    sink(LiveAssistEvent {
                        request_id,
                        kind: "reset",
                        text: None,
                        backend: Some(backend.label()),
                        model: None,
                        provider: None,
                    });
                }
                errors.push(format!("{}: {}", label, e.message));
            }
        }
    }

    Err(if errors.is_empty() {
        "No model is enabled in the Live Assist chain.".to_string()
    } else {
        errors.join("; ")
    })
}
