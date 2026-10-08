// live_assist/stream.rs
//
// Streaming chat completions against OpenAI-compatible backends
// (OpenRouter and DeepSeek), parsed from server-sent events.

use super::prompt::ChatMessage;
use super::settings::{Backend, LiveAssistSettings, OPENROUTER_CHAT_URL};
use futures_util::StreamExt;
use reqwest::Client;
use serde_json::{json, Value};
use std::time::Duration;
use tokio::time::Instant;
use tokio_util::sync::CancellationToken;

/// A reasoning model can think for a while before the first visible token.
const FIRST_TOKEN_TIMEOUT: Duration = Duration::from_secs(25);
const TOTAL_TIMEOUT: Duration = Duration::from_secs(120);

pub struct BackendRequest {
    pub backend: Backend,
    pub model: String,
    url: String,
    api_key: String,
    body: Value,
}

/// Room for hidden reasoning on top of the visible answer; reasoning tokens
/// count against max_tokens on both backends.
fn reasoning_allowance(effort: &str) -> u32 {
    match effort {
        "none" => 0,
        "minimal" => 512,
        "low" => 2048,
        "medium" => 4096,
        _ => 8192,
    }
}

pub fn build_request(
    backend: Backend,
    settings: &LiveAssistSettings,
    api_key: Option<String>,
    messages: &[ChatMessage],
) -> Result<BackendRequest, String> {
    let api_key = api_key
        .filter(|k| !k.trim().is_empty())
        .ok_or_else(|| format!("{} API key is not set", backend.label()))?;
    let effort = settings.reasoning_effort.as_str();
    let max_tokens = settings.max_answer_tokens + reasoning_allowance(effort);

    let (url, model, body) = match backend {
        Backend::OpenRouter => {
            let model = settings.openrouter_model.trim().to_string();
            let body = json!({
                "model": model,
                "messages": messages,
                "stream": true,
                "max_tokens": max_tokens,
                "reasoning": { "effort": effort, "exclude": true },
                "provider": { "sort": settings.openrouter_sort, "allow_fallbacks": true },
            });
            (OPENROUTER_CHAT_URL.to_string(), model, body)
        }
        Backend::DeepSeek => {
            let model = settings.deepseek_model.trim().to_string();
            // DeepSeek V4 thinks at high effort by default; map our effort onto
            // its on/off switch and two effort levels.
            let mut body = json!({
                "model": model,
                "messages": messages,
                "stream": true,
                "max_tokens": max_tokens,
                "stream_options": { "include_usage": true },
            });
            match effort {
                "none" | "minimal" => {
                    body["thinking"] = json!({ "type": "disabled" });
                    body["temperature"] = json!(0.3);
                }
                "low" => {
                    body["thinking"] = json!({ "type": "enabled" });
                    body["reasoning_effort"] = json!("low");
                }
                _ => {
                    body["thinking"] = json!({ "type": "enabled" });
                    body["reasoning_effort"] = json!("high");
                }
            }
            let url = format!(
                "{}/chat/completions",
                settings.deepseek_base_url.trim().trim_end_matches('/')
            );
            (url, model, body)
        }
    };

    Ok(BackendRequest {
        backend,
        model,
        url,
        api_key: api_key.trim().to_string(),
        body,
    })
}

#[derive(Debug, Default)]
pub struct StreamOutcome {
    pub text: String,
    /// Upstream provider OpenRouter routed to (e.g. "OpenAI"), when reported.
    pub provider: Option<String>,
    pub usage: Option<Value>,
    pub finish_reason: Option<String>,
}

#[derive(Debug)]
pub struct StreamError {
    pub message: String,
    /// True once any answer text reached the user; falling back would then
    /// show a second, different answer.
    pub emitted_any: bool,
    pub cancelled: bool,
}

impl StreamError {
    fn before_output(message: impl Into<String>) -> Self {
        Self { message: message.into(), emitted_any: false, cancelled: false }
    }
}

#[derive(Debug, Default, PartialEq)]
struct SseChunk {
    content: Option<String>,
    provider: Option<String>,
    usage: Option<Value>,
    finish_reason: Option<String>,
    error: Option<String>,
    done: bool,
}

fn parse_sse_line(line: &str) -> Option<SseChunk> {
    let line = line.trim_end_matches('\r');
    // Blank lines separate events; ':' lines are keep-alive comments.
    let data = line.strip_prefix("data:")?.trim();
    if data == "[DONE]" {
        return Some(SseChunk { done: true, ..Default::default() });
    }
    let value: Value = serde_json::from_str(data).ok()?;
    if let Some(error) = value.get("error") {
        let message = error
            .get("message")
            .and_then(Value::as_str)
            .map(str::to_string)
            .unwrap_or_else(|| error.to_string());
        return Some(SseChunk { error: Some(message), ..Default::default() });
    }
    let choice = value.get("choices").and_then(|c| c.get(0));
    Some(SseChunk {
        // Only visible content; reasoning / reasoning_content deltas are skipped.
        content: choice
            .and_then(|c| c.pointer("/delta/content"))
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
            .map(str::to_string),
        provider: value.get("provider").and_then(Value::as_str).map(str::to_string),
        usage: value.get("usage").filter(|u| !u.is_null()).cloned(),
        finish_reason: choice
            .and_then(|c| c.get("finish_reason"))
            .and_then(Value::as_str)
            .map(str::to_string),
        error: None,
        done: false,
    })
}

pub async fn stream_chat(
    client: &Client,
    request: &BackendRequest,
    cancel: &CancellationToken,
    mut on_delta: impl FnMut(&str),
) -> Result<StreamOutcome, StreamError> {
    let started = Instant::now();
    let cancelled = || StreamError {
        message: "Cancelled".to_string(),
        emitted_any: false,
        cancelled: true,
    };

    let send = client
        .post(&request.url)
        .bearer_auth(&request.api_key)
        .header("HTTP-Referer", "https://meetily.ai")
        .header("X-Title", "Meetily Live Assist")
        .json(&request.body)
        .timeout(TOTAL_TIMEOUT)
        .send();
    let response = tokio::select! {
        _ = cancel.cancelled() => return Err(cancelled()),
        _ = tokio::time::sleep(FIRST_TOKEN_TIMEOUT) => {
            return Err(StreamError::before_output(format!(
                "{} did not respond within {}s", request.backend.label(), FIRST_TOKEN_TIMEOUT.as_secs()
            )));
        }
        result = send => result.map_err(|e| StreamError::before_output(format!(
            "Could not reach {}: {}", request.backend.label(), e
        )))?,
    };

    if !response.status().is_success() {
        let status = response.status();
        let body = response.text().await.unwrap_or_default();
        let detail = serde_json::from_str::<Value>(&body)
            .ok()
            .and_then(|v| v.pointer("/error/message").and_then(Value::as_str).map(str::to_string))
            .unwrap_or(body);
        return Err(StreamError::before_output(format!(
            "{} returned {}: {}",
            request.backend.label(),
            status,
            detail.chars().take(300).collect::<String>()
        )));
    }

    let mut outcome = StreamOutcome::default();
    let mut bytes = response.bytes_stream();
    let mut buffer: Vec<u8> = Vec::new();

    loop {
        let deadline = if outcome.text.is_empty() {
            started + FIRST_TOKEN_TIMEOUT
        } else {
            started + TOTAL_TIMEOUT
        };
        let emitted_any = !outcome.text.is_empty();
        let fail = |message: String| StreamError { message, emitted_any, cancelled: false };

        let next = tokio::select! {
            _ = cancel.cancelled() => {
                return Err(StreamError { emitted_any, ..cancelled() });
            }
            _ = tokio::time::sleep_until(deadline) => {
                return Err(fail(format!("{} timed out while answering", request.backend.label())));
            }
            next = bytes.next() => next,
        };

        let Some(next) = next else { break };
        let chunk = next.map_err(|e| fail(format!("Stream from {} broke: {}", request.backend.label(), e)))?;
        buffer.extend_from_slice(&chunk);

        // Process every complete line; keep a partial line (or split UTF-8
        // sequence) in the buffer for the next network chunk.
        while let Some(pos) = buffer.iter().position(|&b| b == b'\n') {
            let line_bytes: Vec<u8> = buffer.drain(..=pos).collect();
            let line = String::from_utf8_lossy(&line_bytes[..line_bytes.len() - 1]);
            let Some(parsed) = parse_sse_line(&line) else { continue };
            if let Some(error) = parsed.error {
                return Err(fail(format!("{}: {}", request.backend.label(), error)));
            }
            if parsed.done {
                return Ok(outcome);
            }
            if let Some(content) = parsed.content {
                on_delta(&content);
                outcome.text.push_str(&content);
            }
            if parsed.provider.is_some() {
                outcome.provider = parsed.provider;
            }
            if parsed.usage.is_some() {
                outcome.usage = parsed.usage;
            }
            if parsed.finish_reason.is_some() {
                outcome.finish_reason = parsed.finish_reason;
            }
        }
    }

    if outcome.text.is_empty() {
        return Err(StreamError::before_output(format!(
            "{} returned an empty answer",
            request.backend.label()
        )));
    }
    Ok(outcome)
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    fn settings() -> LiveAssistSettings {
        LiveAssistSettings::default()
    }

    fn messages() -> Vec<ChatMessage> {
        vec![ChatMessage { role: "user", content: "hi".into() }]
    }

    #[test]
    fn openrouter_body_routes_to_fast_provider_and_hides_reasoning() {
        let req = build_request(Backend::OpenRouter, &settings(), Some("k".into()), &messages()).unwrap();
        assert_eq!(req.url, OPENROUTER_CHAT_URL);
        assert_eq!(req.body["model"], "openai/gpt-6-luna");
        assert_eq!(req.body["provider"]["sort"], "latency");
        assert_eq!(req.body["reasoning"], json!({ "effort": "low", "exclude": true }));
        assert_eq!(req.body["max_tokens"], 600 + 2048);
        assert_eq!(req.body["stream"], true);
    }

    #[test]
    fn deepseek_body_maps_effort_to_thinking_switch() {
        let mut s = settings();
        let req = build_request(Backend::DeepSeek, &s, Some("k".into()), &messages()).unwrap();
        assert_eq!(req.url, "https://api.deepseek.com/chat/completions");
        assert_eq!(req.body["model"], "deepseek-flash");
        assert_eq!(req.body["thinking"]["type"], "enabled");
        assert_eq!(req.body["reasoning_effort"], "low");

        s.reasoning_effort = "none".into();
        s.deepseek_base_url = "https://api.deepseek.com/".into();
        let req = build_request(Backend::DeepSeek, &s, Some("k".into()), &messages()).unwrap();
        assert_eq!(req.url, "https://api.deepseek.com/chat/completions");
        assert_eq!(req.body["thinking"]["type"], "disabled");
        assert!(req.body.get("reasoning_effort").is_none());
    }

    #[test]
    fn missing_key_is_reported_per_backend() {
        let err = build_request(Backend::DeepSeek, &settings(), Some(" ".into()), &messages()).err().unwrap();
        assert_eq!(err, "DeepSeek API key is not set");
    }

    #[test]
    fn sse_lines_parse_content_meta_errors_and_comments() {
        assert_eq!(parse_sse_line(": OPENROUTER PROCESSING"), None);
        assert_eq!(parse_sse_line(""), None);
        assert!(parse_sse_line("data: [DONE]").unwrap().done);
        let chunk = parse_sse_line(
            r#"data: {"provider":"OpenAI","choices":[{"delta":{"content":"Hi"},"finish_reason":null}]}"#,
        )
        .unwrap();
        assert_eq!(chunk.content.as_deref(), Some("Hi"));
        assert_eq!(chunk.provider.as_deref(), Some("OpenAI"));
        let reasoning = parse_sse_line(r#"data: {"choices":[{"delta":{"reasoning_content":"hmm","content":""}}]}"#).unwrap();
        assert_eq!(reasoning.content, None);
        let err = parse_sse_line(r#"data: {"error":{"message":"rate limited"}}"#).unwrap();
        assert_eq!(err.error.as_deref(), Some("rate limited"));
    }

    async fn serve_once(response: &'static str) -> String {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            let (mut stream, _) = listener.accept().await.unwrap();
            // Read the whole request first; closing with unread bytes would
            // reset the connection before the client sees the response.
            let mut request = Vec::new();
            let mut buf = [0u8; 4096];
            loop {
                let n = stream.read(&mut buf).await.unwrap();
                assert_ne!(n, 0, "client closed before sending the request");
                request.extend_from_slice(&buf[..n]);
                let Some(end) = request.windows(4).position(|w| w == b"\r\n\r\n") else { continue };
                let headers = String::from_utf8_lossy(&request[..end]).to_ascii_lowercase();
                let body_len = headers
                    .lines()
                    .find_map(|l| l.strip_prefix("content-length:"))
                    .and_then(|v| v.trim().parse::<usize>().ok())
                    .unwrap_or(0);
                if request.len() >= end + 4 + body_len {
                    break;
                }
            }
            stream.write_all(response.as_bytes()).await.unwrap();
            stream.flush().await.unwrap();
        });
        format!("http://{}", addr)
    }

    fn deepseek_at(base: String) -> BackendRequest {
        let mut s = settings();
        s.deepseek_base_url = base;
        build_request(Backend::DeepSeek, &s, Some("k".into()), &messages()).unwrap()
    }

    #[tokio::test]
    async fn streams_deltas_and_stops_at_done() {
        let base = serve_once(concat!(
            "HTTP/1.1 200 OK\r\ncontent-type: text/event-stream\r\nconnection: close\r\n\r\n",
            ": keep-alive\n\n",
            "data: {\"choices\":[{\"delta\":{\"reasoning_content\":\"thinking\"}}]}\n\n",
            "data: {\"choices\":[{\"delta\":{\"content\":\"Budget \"}}]}\n\n",
            "data: {\"choices\":[{\"delta\":{\"content\":\"is 40k.\"},\"finish_reason\":\"stop\"}]}\n\n",
            "data: {\"choices\":[],\"usage\":{\"prompt_tokens\":10}}\n\n",
            "data: [DONE]\n\n",
        ))
        .await;
        let mut deltas = Vec::new();
        let outcome = stream_chat(&Client::new(), &deepseek_at(base), &CancellationToken::new(), |d| {
            deltas.push(d.to_string())
        })
        .await
        .unwrap();
        assert_eq!(deltas, vec!["Budget ", "is 40k."]);
        assert_eq!(outcome.text, "Budget is 40k.");
        assert_eq!(outcome.finish_reason.as_deref(), Some("stop"));
        assert_eq!(outcome.usage.unwrap()["prompt_tokens"], 10);
    }

    #[tokio::test]
    async fn http_error_is_reported_before_output() {
        let base = serve_once(concat!(
            "HTTP/1.1 401 Unauthorized\r\ncontent-type: application/json\r\nconnection: close\r\n\r\n",
            "{\"error\":{\"message\":\"Invalid API key.\"}}",
        ))
        .await;
        let err = stream_chat(&Client::new(), &deepseek_at(base), &CancellationToken::new(), |_| {})
            .await
            .unwrap_err();
        assert!(!err.emitted_any);
        assert!(err.message.contains("401"), "{}", err.message);
        assert!(err.message.contains("Invalid API key."), "{}", err.message);
    }
}
