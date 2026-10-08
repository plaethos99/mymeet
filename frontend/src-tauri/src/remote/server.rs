// remote/server.rs
//
// The web page and API behind remote access. Listens on 127.0.0.1 only; the
// outside world reaches it solely through the Cloudflare tunnel. Every /api
// call needs the session token (sent as `Authorization: Bearer <token>`).

use crate::database::repositories::meeting::MeetingsRepository;
use crate::live_assist::brief::{self, MeetingBrief};
use crate::live_assist::commands::{run_ask, LiveAssistEvent};
use crate::live_assist::prompt::{AskMode, PreviousReply};
use crate::state::AppState;
use axum::extract::{Path, Query, Request, State};
use axum::http::{header, HeaderMap, HeaderValue, StatusCode};
use axum::middleware::{self, Next};
use axum::response::sse::{Event, Sse};
use axum::response::{Html, IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use serde::{Deserialize, Serialize};
use std::convert::Infallible;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use subtle::ConstantTimeEq;
use tauri::{AppHandle, Manager};
use tokio_stream::wrappers::UnboundedReceiverStream;
use tokio_stream::StreamExt;

const PAGE: &str = include_str!("page.html");
/// Wrong tokens allowed per minute before every request is refused for the
/// rest of that minute (stops guessing through the public link).
const MAX_FAILURES_PER_MINUTE: u32 = 20;

#[derive(Clone)]
pub struct Shared {
    pub app: AppHandle,
    pub token: Arc<String>,
    failures: Arc<Mutex<(Instant, u32)>>,
}

impl Shared {
    pub fn new(app: AppHandle, token: String) -> Self {
        Self { app, token: Arc::new(token), failures: Arc::new(Mutex::new((Instant::now(), 0))) }
    }
}

pub fn router(shared: Shared) -> Router {
    let api = Router::new()
        .route("/status", get(status))
        .route("/transcript", get(transcript))
        .route("/ask", post(ask))
        .route("/cancel", post(cancel))
        .route("/brief", get(get_brief).put(put_brief))
        .route("/meetings", get(meetings))
        .route("/meetings/{id}/summary", get(summary))
        .layer(middleware::from_fn_with_state(shared.clone(), require_token))
        .layer(middleware::map_response(no_store));
    Router::new()
        .route("/", get(page))
        .nest("/api", api)
        .with_state(shared)
}

// ---------------------------------------------------------------------------
// Security
// ---------------------------------------------------------------------------

fn token_matches(expected: &str, header: Option<&HeaderValue>) -> bool {
    let Some(given) = header
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.strip_prefix("Bearer "))
    else {
        return false;
    };
    given.len() == expected.len() && bool::from(given.as_bytes().ct_eq(expected.as_bytes()))
}

/// Records one failure; true when the per-minute budget is used up.
fn too_many_failures(failures: &Mutex<(Instant, u32)>, add: bool) -> bool {
    let Ok(mut f) = failures.lock() else { return true };
    if f.0.elapsed() > Duration::from_secs(60) {
        *f = (Instant::now(), 0);
    }
    if add {
        f.1 += 1;
    }
    f.1 >= MAX_FAILURES_PER_MINUTE
}

async fn require_token(State(s): State<Shared>, request: Request, next: Next) -> Response {
    if too_many_failures(&s.failures, false) {
        return (StatusCode::TOO_MANY_REQUESTS, "Too many wrong attempts. Try again in a minute.").into_response();
    }
    if !token_matches(&s.token, request.headers().get(header::AUTHORIZATION)) {
        too_many_failures(&s.failures, true);
        return (StatusCode::UNAUTHORIZED, "This link has expired. Ask for a new one.").into_response();
    }
    next.run(request).await
}

async fn no_store(mut response: Response) -> Response {
    response.headers_mut().insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    response
}

async fn page() -> impl IntoResponse {
    let mut headers = HeaderMap::new();
    headers.insert(
        header::CONTENT_SECURITY_POLICY,
        HeaderValue::from_static(
            "default-src 'none'; script-src 'unsafe-inline'; style-src 'unsafe-inline'; \
             connect-src 'self'; img-src data:; frame-src 'self'; base-uri 'none'; form-action 'none'",
        ),
    );
    headers.insert(header::REFERRER_POLICY, HeaderValue::from_static("no-referrer"));
    headers.insert(header::X_CONTENT_TYPE_OPTIONS, HeaderValue::from_static("nosniff"));
    headers.insert("x-frame-options", HeaderValue::from_static("DENY"));
    headers.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    (headers, Html(PAGE))
}

fn server_error(e: impl std::fmt::Display) -> (StatusCode, String) {
    (StatusCode::INTERNAL_SERVER_ERROR, e.to_string())
}

// ---------------------------------------------------------------------------
// Live meeting
// ---------------------------------------------------------------------------

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct StatusResponse {
    recording: bool,
    meeting_name: Option<String>,
    transcript_count: usize,
    /// Latest name alert: (sequence number, details).
    mention_id: Option<u64>,
    mention_text: Option<String>,
    user_name: String,
}

async fn status(State(_s): State<Shared>) -> Json<StatusResponse> {
    let recording = crate::audio::recording_commands::is_recording().await;
    let segments = crate::audio::recording_commands::get_transcript_history().await.unwrap_or_default();
    let meeting_name = crate::audio::recording_commands::get_recording_meeting_name().await.ok().flatten();
    let mention = crate::live_assist::mention::latest();
    Json(StatusResponse {
        recording,
        meeting_name,
        transcript_count: segments.len(),
        mention_id: mention.as_ref().map(|(id, _)| *id),
        mention_text: mention.map(|(_, m)| m.text),
        user_name: brief::current().name,
    })
}

#[derive(Deserialize)]
struct Since {
    #[serde(default)]
    since: usize,
}

#[derive(Serialize)]
struct Line {
    index: usize,
    start: f64,
    text: String,
}

#[derive(Serialize)]
struct TranscriptResponse {
    total: usize,
    lines: Vec<Line>,
}

async fn transcript(State(_s): State<Shared>, Query(q): Query<Since>) -> Json<TranscriptResponse> {
    let segments = crate::audio::recording_commands::get_transcript_history().await.unwrap_or_default();
    let total = segments.len();
    let lines = segments
        .into_iter()
        .enumerate()
        .skip(q.since.min(total))
        .map(|(index, s)| Line { index, start: s.audio_start_time, text: s.text })
        .collect();
    Json(TranscriptResponse { total, lines })
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct AskRequest {
    request_id: String,
    mode: AskMode,
    #[serde(default)]
    question: String,
    #[serde(default)]
    previous_replies: Vec<PreviousReply>,
}

/// Streams the answer as server-sent events (`status`, `delta`, `reset`,
/// then `done` or `error`), the same events the desktop window receives.
async fn ask(State(s): State<Shared>, Json(body): Json<AskRequest>) -> impl IntoResponse {
    let (tx, rx) = tokio::sync::mpsc::unbounded_channel::<String>();
    let app = s.app.clone();
    tokio::spawn(async move {
        let state = app.state::<AppState>();
        let sink: &(dyn Fn(LiveAssistEvent) + Send + Sync) = &|event| {
            if let Ok(json) = serde_json::to_string(&event) {
                let _ = tx.send(json);
            }
        };
        let request_id = format!("remote-{}", body.request_id);
        let _ = run_ask(&app, &state, &request_id, &body.question, body.mode, &body.previous_replies, sink).await;
    });
    let stream = UnboundedReceiverStream::new(rx).map(|json| Ok::<_, Infallible>(Event::default().data(json)));
    Sse::new(stream)
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct CancelRequest {
    request_id: String,
}

async fn cancel(State(_s): State<Shared>, Json(body): Json<CancelRequest>) -> StatusCode {
    let _ = crate::live_assist::commands::live_assist_cancel(format!("remote-{}", body.request_id)).await;
    StatusCode::NO_CONTENT
}

// ---------------------------------------------------------------------------
// Brief and past meetings
// ---------------------------------------------------------------------------

async fn get_brief(State(_s): State<Shared>) -> Json<MeetingBrief> {
    Json(brief::current())
}

async fn put_brief(
    State(s): State<Shared>,
    Json(new_brief): Json<MeetingBrief>,
) -> Result<Json<MeetingBrief>, (StatusCode, String)> {
    brief::save(&s.app, new_brief).map(Json).map_err(server_error)
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct MeetingItem {
    id: String,
    title: String,
    created_at: String,
    has_summary: bool,
}

async fn meetings(State(s): State<Shared>) -> Result<Json<Vec<MeetingItem>>, (StatusCode, String)> {
    let state = s.app.state::<AppState>();
    let list = MeetingsRepository::get_meetings(state.db_manager.pool()).await.map_err(server_error)?;
    Ok(Json(
        list.into_iter()
            .map(|m| {
                let has_summary = crate::live_assist::report::report_dir(&s.app, &m.id)
                    .map(|d| d.join("meeting-report.md").is_file())
                    .unwrap_or(false);
                MeetingItem { id: m.id, title: m.title, created_at: m.created_at.0.to_rfc3339(), has_summary }
            })
            .collect(),
    ))
}

#[derive(Serialize)]
struct SummaryResponse {
    html: String,
}

/// The saved HTML summary (with charts) if the desktop has rendered one,
/// otherwise the Markdown rendered without charts.
async fn summary(
    State(s): State<Shared>,
    Path(id): Path<String>,
) -> Result<Json<SummaryResponse>, (StatusCode, String)> {
    let dir = crate::live_assist::report::report_dir(&s.app, &id).map_err(server_error)?;
    if let Ok(html) = std::fs::read_to_string(dir.join("meeting-report.html")) {
        return Ok(Json(SummaryResponse { html }));
    }
    let markdown = std::fs::read_to_string(dir.join("meeting-report.md"))
        .map_err(|_| (StatusCode::NOT_FOUND, "No summary for this meeting yet".to_string()))?;
    Ok(Json(SummaryResponse { html: markdown_page(&markdown) }))
}

fn markdown_page(markdown: &str) -> String {
    use pulldown_cmark::{html, Options, Parser};
    let mut body = String::new();
    // Raw HTML in the Markdown (the transcript <details>) is kept as text.
    let parser = Parser::new_ext(markdown, Options::ENABLE_TABLES).map(|event| match event {
        pulldown_cmark::Event::Html(t) | pulldown_cmark::Event::InlineHtml(t) => pulldown_cmark::Event::Text(t),
        other => other,
    });
    html::push_html(&mut body, parser);
    format!(
        "<!doctype html><html><head><meta charset=\"utf-8\"><style>body{{font-family:system-ui,sans-serif;\
         line-height:1.5;padding:0 12px;color:#111}}table{{border-collapse:collapse}}td,th{{border:1px solid #ddd;\
         padding:4px 8px}}pre{{white-space:pre-wrap;background:#f6f6f6;padding:8px}}</style></head><body>{}</body></html>",
        body
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn token_check_needs_the_exact_bearer_token() {
        let good = HeaderValue::from_static("Bearer abc123");
        assert!(token_matches("abc123", Some(&good)));
        assert!(!token_matches("abc123", Some(&HeaderValue::from_static("Bearer abc124"))));
        assert!(!token_matches("abc123", Some(&HeaderValue::from_static("Bearer abc1234"))));
        assert!(!token_matches("abc123", Some(&HeaderValue::from_static("abc123"))));
        assert!(!token_matches("abc123", None));
    }

    #[test]
    fn guessing_is_throttled() {
        let failures = Mutex::new((Instant::now(), 0));
        for _ in 0..MAX_FAILURES_PER_MINUTE - 1 {
            assert!(!too_many_failures(&failures, true));
        }
        assert!(too_many_failures(&failures, true));
        assert!(too_many_failures(&failures, false));
    }

    #[test]
    fn markdown_fallback_escapes_raw_html() {
        let html = markdown_page("# Title\n\n<script>alert(1)</script>\n\n| a | b |\n| - | - |\n| 1 | 2 |\n");
        assert!(html.contains("<h1>Title</h1>"));
        assert!(!html.contains("<script>"));
        assert!(html.contains("<table>"));
    }
}
