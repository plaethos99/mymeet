// live_assist/report.rs
//
// End-of-meeting report written from the user's perspective. The model only
// extracts facts as JSON; the Markdown and the Mermaid charts are rendered
// here, so a model's formatting slip can never break a chart.
//
// Files live in <app data>/exports/<meeting id>/:
//   meeting-report.md    the report
//   meeting-report.html  standalone copy saved by the viewer (charts as SVG)
//   context.json         brief + replies used, so the report can be regenerated

use super::brief::{self, MeetingBrief};
use super::prompt::{ChatMessage, PreviousReply};
use super::settings;
use super::stream::{build_request, stream_chat};
use crate::database::repositories::meeting::MeetingsRepository;
use crate::state::AppState;
use log::{info, warn};
use reqwest::Client;
use serde::{Deserialize, Serialize};
use std::path::PathBuf;
use std::sync::LazyLock;
use std::time::Duration;
use tauri::{AppHandle, Manager, Runtime, State};
use tokio_util::sync::CancellationToken;
use crate::paths::PortablePaths;

const REPORT_FILE: &str = "meeting-report.md";
const HTML_FILE: &str = "meeting-report.html";
const CONTEXT_FILE: &str = "context.json";
const REPORT_MAX_TOKENS: u32 = 8000;
const REPORT_TIMEOUT: Duration = Duration::from_secs(300);
const MAX_LABEL_CHARS: usize = 48;

static HTTP_CLIENT: LazyLock<Client> = LazyLock::new(Client::new);

// ---------------------------------------------------------------------------
// Data the model extracts
// ---------------------------------------------------------------------------

#[derive(Debug, Default, Deserialize, PartialEq)]
#[serde(default)]
pub struct ReportData {
    pub title: String,
    pub overview: String,
    pub agenda: Vec<AgendaItem>,
    pub other_topics: Vec<Topic>,
    pub decisions: Vec<String>,
    pub action_items: Vec<ActionItem>,
    pub for_me: ForMe,
    pub timeline: Vec<TimelineEntry>,
}

#[derive(Debug, Default, Deserialize, PartialEq)]
#[serde(default)]
pub struct AgendaItem {
    pub item: String,
    /// "covered" | "partial" | "not_covered"
    pub status: String,
    pub minutes: f64,
    pub summary: String,
    pub decisions: Vec<String>,
    pub open_questions: Vec<String>,
}

#[derive(Debug, Default, Deserialize, PartialEq)]
#[serde(default)]
pub struct Topic {
    pub topic: String,
    pub minutes: f64,
    pub summary: String,
}

#[derive(Debug, Default, Deserialize, PartialEq)]
#[serde(default)]
pub struct ActionItem {
    pub owner: String,
    pub task: String,
    /// ISO date (YYYY-MM-DD) when stated, otherwise free text or empty.
    pub due: String,
    pub for_me: bool,
}

#[derive(Debug, Default, Deserialize, PartialEq)]
#[serde(default)]
pub struct ForMe {
    pub commitments: Vec<String>,
    pub questions_asked: Vec<QuestionAsked>,
    pub follow_ups: Vec<String>,
    pub risks: Vec<String>,
    pub prepare_next: Vec<String>,
}

#[derive(Debug, Default, Deserialize, PartialEq)]
#[serde(default)]
pub struct QuestionAsked {
    pub question: String,
    /// "yes" | "partly" | "no"
    pub answered: String,
    pub note: String,
}

#[derive(Debug, Default, Deserialize, PartialEq)]
#[serde(default)]
pub struct TimelineEntry {
    /// Minutes from the start of the recording.
    pub minute: f64,
    pub topic: String,
}

/// Brief and replies captured for this meeting.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct ReportContext {
    pub brief: MeetingBrief,
    pub replies: Vec<SavedReply>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct SavedReply {
    pub at_secs: f64,
    pub question: String,
    pub answer: String,
}

impl From<PreviousReply> for SavedReply {
    fn from(r: PreviousReply) -> Self {
        Self { at_secs: r.at_secs, question: r.question, answer: r.answer }
    }
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ReportResult {
    pub markdown: String,
    pub folder: String,
    pub model: Option<String>,
    /// New meeting title, when the meeting still had its automatic name.
    pub renamed_to: Option<String>,
}

pub struct MeetingInfo<'a> {
    pub title: &'a str,
    /// e.g. "2026-10-07 14:30"
    pub started: &'a str,
    /// YYYY-MM-DD, used as the start of action-item bars.
    pub date: &'a str,
    pub duration_secs: f64,
}

// ---------------------------------------------------------------------------
// Prompt
// ---------------------------------------------------------------------------

const SCHEMA: &str = r#"{
  "title": "short descriptive meeting title",
  "overview": "3-4 sentences: purpose, main outcomes, overall state",
  "agenda": [{"item": "agenda item exactly as in the brief", "status": "covered|partial|not_covered",
              "minutes": 0, "summary": "what was said", "decisions": ["..."], "open_questions": ["..."]}],
  "other_topics": [{"topic": "topic not on the agenda", "minutes": 0, "summary": "..."}],
  "decisions": ["every decision made"],
  "action_items": [{"owner": "name or 'Unassigned'", "task": "...", "due": "YYYY-MM-DD if a date was stated, else the stated text or empty", "for_me": true}],
  "for_me": {
    "commitments": ["what the user committed to, with deadlines"],
    "questions_asked": [{"question": "question put to the user", "answered": "yes|partly|no", "note": "what is still missing"}],
    "follow_ups": ["messages to send, people to check with"],
    "risks": ["risks to the user's work raised or implied"],
    "prepare_next": ["what to prepare for the next meeting"]
  },
  "timeline": [{"minute": 0, "topic": "what the discussion was about from this minute"}]
}"#;

fn report_prompt(
    info: &MeetingInfo,
    context: &ReportContext,
    extra_context: Option<&str>,
    transcript: &str,
) -> Vec<ChatMessage> {
    let mut system = String::from(
        "You turn meeting transcripts into structured reports for one participant, the user. \
         The transcript comes from speech recognition: no speaker labels, some words misheard.\n\
         Return ONLY one JSON object, no prose and no code fences, with exactly this shape:\n",
    );
    system.push_str(SCHEMA);
    system.push_str(
        "\nRules:\n\
         - Use only what the transcript and the user's brief support. Never invent names, \
           numbers, dates or decisions. Use empty arrays when there is nothing.\n\
         - agenda: one entry per agenda item from the brief, in order. If the brief has no \
           agenda, leave it empty and put the discussion in other_topics.\n\
         - minutes: estimate from the [mm:ss] timestamps; all minutes together should roughly \
           add up to the meeting length.\n\
         - for_me / action_items.for_me: from the user's point of view (their name is in the brief).\n\
         - timeline: 4-10 entries in time order.\n\
         - Write in the language of the meeting.",
    );

    let mut user = format!(
        "Meeting: {}\nStarted: {}\nLength: {:.0} minutes\n\n",
        info.title,
        info.started,
        info.duration_secs / 60.0
    );
    let brief = &context.brief;
    if !brief.is_empty() {
        user.push_str("<user_brief>\n");
        if !brief.names().is_empty() {
            user.push_str(&format!("Name: {}\n", brief.names().join(" / ")));
        }
        for (title, value) in [
            ("Role", &brief.role),
            ("Agenda", &brief.agenda),
            ("Work status", &brief.work_status),
            ("Notes", &brief.notes),
        ] {
            if !value.is_empty() {
                user.push_str(&format!("{}:\n{}\n", title, value));
            }
        }
        user.push_str("</user_brief>\n\n");
    }
    if !context.replies.is_empty() {
        user.push_str("Replies the assistant suggested to the user during the meeting:\n");
        for reply in &context.replies {
            user.push_str(&format!("[{}] {}\n", mmss(reply.at_secs), reply.answer.trim()));
        }
        user.push('\n');
    }
    if let Some(extra) = extra_context.map(str::trim).filter(|e| !e.is_empty()) {
        user.push_str("Extra context from the user:\n");
        user.push_str(extra);
        user.push_str("\n\n");
    }
    user.push_str("<transcript>\n");
    user.push_str(transcript);
    user.push_str("\n</transcript>");

    vec![
        ChatMessage { role: "system", content: system, cache_until: None },
        ChatMessage { role: "user", content: user, cache_until: None },
    ]
}

/// Accepts a bare object, one wrapped in ```json fences, or one with stray text around it.
pub fn parse_report_json(text: &str) -> Result<ReportData, String> {
    let start = text.find('{').ok_or("The model did not return JSON")?;
    let end = text.rfind('}').ok_or("The model returned incomplete JSON")?;
    if end < start {
        return Err("The model returned incomplete JSON".to_string());
    }
    serde_json::from_str(&text[start..=end]).map_err(|e| format!("Could not read the model's report: {}", e))
}

// ---------------------------------------------------------------------------
// Rendering
// ---------------------------------------------------------------------------

fn mmss(secs: f64) -> String {
    let total = secs.max(0.0).floor() as u64;
    if total >= 3600 {
        format!("{}:{:02}:{:02}", total / 3600, (total / 60) % 60, total % 60)
    } else {
        format!("{:02}:{:02}", total / 60, total % 60)
    }
}

/// Mermaid labels: no characters that end a label or start syntax.
fn chart_label(text: &str) -> String {
    let cleaned: String = text
        .chars()
        .map(|c| match c {
            '"' | ':' | ';' | '#' | '[' | ']' | '{' | '}' | '(' | ')' | '<' | '>' | '|' | '`' | '\n' | '\r' => ' ',
            c => c,
        })
        .collect();
    let collapsed = cleaned.split_whitespace().collect::<Vec<_>>().join(" ");
    if collapsed.chars().count() > MAX_LABEL_CHARS {
        let cut: String = collapsed.chars().take(MAX_LABEL_CHARS - 1).collect();
        format!("{}…", cut.trim_end())
    } else if collapsed.is_empty() {
        "Untitled".to_string()
    } else {
        collapsed
    }
}

/// Table cells: keep on one line and don't break the table.
fn cell(text: &str) -> String {
    text.replace('|', "/").replace(['\n', '\r'], " ").trim().to_string()
}

fn status_badge(status: &str) -> &'static str {
    match status {
        "covered" => "✅ Covered",
        "partial" => "🔵 Partly",
        _ => "⚪ Not covered",
    }
}

fn is_iso_date(s: &str) -> bool {
    let b = s.as_bytes();
    s.len() == 10
        && b[4] == b'-'
        && b[7] == b'-'
        && s.chars().enumerate().all(|(i, c)| i == 4 || i == 7 || c.is_ascii_digit())
}

fn bullet_list(out: &mut String, items: &[String]) {
    for item in items.iter().filter(|i| !i.trim().is_empty()) {
        out.push_str(&format!("- {}\n", item.trim()));
    }
}

fn time_pie(data: &ReportData) -> Option<String> {
    let slices: Vec<(String, f64)> = data
        .agenda
        .iter()
        .map(|a| (a.item.as_str(), a.minutes))
        .chain(data.other_topics.iter().map(|t| (t.topic.as_str(), t.minutes)))
        .filter(|(_, m)| m.is_finite() && *m >= 0.5)
        .map(|(label, m)| (chart_label(label), (m * 10.0).round() / 10.0))
        .collect();
    if slices.len() < 2 {
        return None;
    }
    let mut chart = String::from("```mermaid\npie showData title Minutes per topic\n");
    for (label, minutes) in slices {
        chart.push_str(&format!("    \"{}\" : {}\n", label, minutes));
    }
    chart.push_str("```\n");
    Some(chart)
}

fn timeline_chart(data: &ReportData) -> Option<String> {
    let mut entries: Vec<&TimelineEntry> = data
        .timeline
        .iter()
        .filter(|t| t.minute.is_finite() && !t.topic.trim().is_empty())
        .collect();
    if entries.len() < 2 {
        return None;
    }
    entries.sort_by(|a, b| a.minute.total_cmp(&b.minute));
    let mut chart = String::from("```mermaid\ntimeline\n    title How the meeting went\n");
    for entry in entries {
        // Timeline periods can't contain ':' so "05:30" is written "min 5".
        chart.push_str(&format!(
            "    min {} : {}\n",
            entry.minute.max(0.0).floor() as u64,
            chart_label(&entry.topic)
        ));
    }
    chart.push_str("```\n");
    Some(chart)
}

fn action_gantt(data: &ReportData, meeting_date: &str) -> Option<String> {
    if !is_iso_date(meeting_date) {
        return None;
    }
    let dated: Vec<&ActionItem> = data
        .action_items
        .iter()
        .filter(|a| is_iso_date(a.due.trim()) && a.due.trim() >= meeting_date)
        .collect();
    if dated.is_empty() {
        return None;
    }
    let mut chart = String::from(
        "```mermaid\ngantt\n    title Action items by due date\n    dateFormat YYYY-MM-DD\n    axisFormat %b %d\n",
    );
    for (section, mine) in [("For me", true), ("Others", false)] {
        let items: Vec<_> = dated.iter().filter(|a| a.for_me == mine).collect();
        if items.is_empty() {
            continue;
        }
        chart.push_str(&format!("    section {}\n", section));
        for item in items {
            let due = item.due.trim();
            // A task due on the meeting day still needs a visible bar.
            let span = if due == meeting_date { "1d".to_string() } else { due.to_string() };
            chart.push_str(&format!("    {} : {}, {}\n", chart_label(&item.task), meeting_date, span));
        }
    }
    chart.push_str("```\n");
    Some(chart)
}

pub fn render_markdown(
    info: &MeetingInfo,
    context: &ReportContext,
    data: &ReportData,
    transcript: &str,
) -> String {
    let mut md = String::new();
    let title = if data.title.trim().is_empty() { info.title } else { data.title.trim() };
    md.push_str(&format!("# {}\n\n", title));
    md.push_str(&format!(
        "*{} · {:.0} min*",
        info.started,
        (info.duration_secs / 60.0).max(1.0)
    ));
    if !context.brief.name.is_empty() {
        md.push_str(&format!(" · *Report for {}*", context.brief.name));
    }
    md.push_str("\n\n");

    if !data.overview.trim().is_empty() {
        md.push_str("## Overview\n\n");
        md.push_str(data.overview.trim());
        md.push_str("\n\n");
    }

    if !data.agenda.is_empty() {
        md.push_str("## Agenda\n\n| # | Item | Status | Time |\n| --- | --- | --- | --- |\n");
        for (i, item) in data.agenda.iter().enumerate() {
            md.push_str(&format!(
                "| {} | {} | {} | {:.0} min |\n",
                i + 1,
                cell(&item.item),
                status_badge(&item.status),
                item.minutes.max(0.0)
            ));
        }
        md.push('\n');
        for (i, item) in data.agenda.iter().enumerate() {
            md.push_str(&format!("### {}. {}\n\n", i + 1, item.item.trim()));
            if !item.summary.trim().is_empty() {
                md.push_str(item.summary.trim());
                md.push_str("\n\n");
            }
            if !item.decisions.is_empty() {
                md.push_str("**Decided:**\n\n");
                bullet_list(&mut md, &item.decisions);
                md.push('\n');
            }
            if !item.open_questions.is_empty() {
                md.push_str("**Still open:**\n\n");
                bullet_list(&mut md, &item.open_questions);
                md.push('\n');
            }
        }
    }

    if !data.other_topics.is_empty() {
        md.push_str(if data.agenda.is_empty() { "## Discussion\n\n" } else { "## Other topics\n\n" });
        for topic in &data.other_topics {
            md.push_str(&format!("### {}\n\n{}\n\n", topic.topic.trim(), topic.summary.trim()));
        }
    }

    let pie = time_pie(data);
    let timeline = timeline_chart(data);
    if pie.is_some() || timeline.is_some() {
        md.push_str("## Where the time went\n\n");
        for chart in [pie, timeline].into_iter().flatten() {
            md.push_str(&chart);
            md.push('\n');
        }
    }

    if !data.decisions.is_empty() {
        md.push_str("## Decisions\n\n");
        bullet_list(&mut md, &data.decisions);
        md.push('\n');
    }

    if !data.action_items.is_empty() {
        md.push_str("## Action items\n\n| Owner | Task | Due |\n| --- | --- | --- |\n");
        for item in &data.action_items {
            let owner = if item.for_me { format!("**{} (you)**", cell(&item.owner)) } else { cell(&item.owner) };
            md.push_str(&format!("| {} | {} | {} |\n", owner, cell(&item.task), cell(&item.due)));
        }
        md.push('\n');
        if let Some(chart) = action_gantt(data, info.date) {
            md.push_str(&chart);
            md.push('\n');
        }
    }

    let me = &data.for_me;
    let has_for_me = !(me.commitments.is_empty()
        && me.questions_asked.is_empty()
        && me.follow_ups.is_empty()
        && me.risks.is_empty()
        && me.prepare_next.is_empty());
    if has_for_me {
        md.push_str("## For you\n\n");
        let sections: [(&str, &Vec<String>); 4] = [
            ("What you committed to", &me.commitments),
            ("Suggested follow-ups", &me.follow_ups),
            ("Risks to your work", &me.risks),
            ("Prepare for next time", &me.prepare_next),
        ];
        for (heading, items) in sections.iter().take(1) {
            if !items.is_empty() {
                md.push_str(&format!("### {}\n\n", heading));
                bullet_list(&mut md, items);
                md.push('\n');
            }
        }
        if !me.questions_asked.is_empty() {
            md.push_str("### Questions you were asked\n\n| Question | Answered | Note |\n| --- | --- | --- |\n");
            for q in &me.questions_asked {
                let answered = match q.answered.as_str() {
                    "yes" => "✅ Yes",
                    "partly" => "🔵 Partly",
                    _ => "⚪ No",
                };
                md.push_str(&format!("| {} | {} | {} |\n", cell(&q.question), answered, cell(&q.note)));
            }
            md.push('\n');
        }
        for (heading, items) in sections.iter().skip(1) {
            if !items.is_empty() {
                md.push_str(&format!("### {}\n\n", heading));
                bullet_list(&mut md, items);
                md.push('\n');
            }
        }
    }

    if !context.replies.is_empty() {
        md.push_str("## Replies you were given\n\n");
        for reply in &context.replies {
            let label = if reply.question.trim().is_empty() {
                "Answer".to_string()
            } else {
                format!("You asked: {}", reply.question.trim())
            };
            md.push_str(&format!("**{} · {}**\n\n", mmss(reply.at_secs), label));
            for line in reply.answer.trim().lines() {
                md.push_str(&format!("> {}\n", line));
            }
            md.push('\n');
        }
    }

    if !transcript.trim().is_empty() {
        md.push_str("## Full transcript\n\n<details>\n<summary>Show transcript</summary>\n\n");
        for line in transcript.lines() {
            md.push_str(line);
            md.push_str("  \n");
        }
        md.push_str("\n</details>\n");
    }
    md
}

/// Titles the recording screen generates: "Meeting DD_MM_YY_HH_MM_SS".
fn is_automatic_title(title: &str) -> bool {
    let Some(stamp) = title.strip_prefix("Meeting ") else { return false };
    let parts: Vec<&str> = stamp.split('_').collect();
    parts.len() == 6 && parts.iter().all(|p| p.len() == 2 && p.chars().all(|c| c.is_ascii_digit()))
}

/// "2026-10-07T09:00:00Z" (stored in UTC) → "2026-10-07 14:30" in local time.
fn local_start_time(created_at: &str) -> String {
    chrono::DateTime::parse_from_rfc3339(created_at)
        .map(|t| t.with_timezone(&chrono::Local).format("%Y-%m-%d %H:%M").to_string())
        .unwrap_or_else(|_| created_at.replace('T', " ").chars().take(16).collect())
}

// ---------------------------------------------------------------------------
// Storage
// ---------------------------------------------------------------------------

pub(crate) fn report_dir<R: Runtime>(app: &AppHandle<R>, meeting_id: &str) -> Result<PathBuf, String> {
    let safe: String = meeting_id
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '_')
        .collect();
    if safe.is_empty() {
        return Err("Invalid meeting id".to_string());
    }
    let dir = app
        .path()
        .app_data_dir_portable()
        .map_err(|e| format!("Could not find the app data folder: {}", e))?
        .join("exports")
        .join(safe);
    std::fs::create_dir_all(&dir).map_err(|e| format!("Could not create {}: {}", dir.display(), e))?;
    Ok(dir)
}

fn read_context(dir: &PathBuf) -> Option<ReportContext> {
    let text = std::fs::read_to_string(dir.join(CONTEXT_FILE)).ok()?;
    serde_json::from_str(&text).ok()
}

// ---------------------------------------------------------------------------
// Commands
// ---------------------------------------------------------------------------

/// The saved report for a meeting, if one was generated.
#[tauri::command]
pub async fn live_assist_get_report<R: Runtime>(app: AppHandle<R>, meeting_id: String) -> Result<Option<ReportResult>, String> {
    let dir = report_dir(&app, &meeting_id)?;
    match std::fs::read_to_string(dir.join(REPORT_FILE)) {
        Ok(markdown) => Ok(Some(ReportResult {
            markdown,
            folder: dir.display().to_string(),
            model: None,
            renamed_to: None,
        })),
        Err(_) => Ok(None),
    }
}

/// Generate (or regenerate) the report. `replies` comes from the recording
/// screen right after a meeting; later regenerations reuse the saved context.
#[tauri::command]
pub async fn live_assist_generate_report<R: Runtime>(
    app: AppHandle<R>,
    state: State<'_, AppState>,
    meeting_id: String,
    replies: Option<Vec<PreviousReply>>,
    extra_context: Option<String>,
) -> Result<ReportResult, String> {
    let meeting = MeetingsRepository::get_meeting(state.db_manager.pool(), &meeting_id)
        .await
        .map_err(|e| format!("Could not load the meeting: {}", e))?
        .ok_or("Meeting not found")?;
    if meeting.transcripts.iter().all(|t| t.text.trim().is_empty()) {
        return Err("This meeting has no transcript to summarize.".to_string());
    }

    let dir = report_dir(&app, &meeting_id)?;
    let context = match (replies, read_context(&dir)) {
        (Some(replies), _) => ReportContext {
            brief: brief::current(),
            replies: replies.into_iter().map(SavedReply::from).collect(),
        },
        (None, Some(saved)) => saved,
        (None, None) => ReportContext { brief: brief::current(), replies: Vec::new() },
    };
    std::fs::write(
        dir.join(CONTEXT_FILE),
        serde_json::to_string_pretty(&context).map_err(|e| e.to_string())?,
    )
    .map_err(|e| format!("Could not save report context: {}", e))?;

    let transcript: String = meeting
        .transcripts
        .iter()
        .filter(|t| !t.text.trim().is_empty())
        .map(|t| format!("[{}] {}", mmss(t.audio_start_time.unwrap_or(0.0)), t.text.trim()))
        .collect::<Vec<_>>()
        .join("\n");
    let duration_secs = meeting
        .transcripts
        .iter()
        .filter_map(|t| t.audio_end_time.or(t.audio_start_time))
        .fold(0.0_f64, f64::max);
    let started = local_start_time(&meeting.created_at);
    let date: String = started.chars().take(10).collect();
    let info = MeetingInfo { title: &meeting.title, started: &started, date: &date, duration_secs };

    // Reports aren't time-critical: allow some reasoning and a long answer.
    let mut model_settings = settings::load(&app);
    if matches!(model_settings.reasoning_effort.as_str(), "none" | "minimal") {
        model_settings.reasoning_effort = "low".to_string();
    }
    model_settings.max_answer_tokens = REPORT_MAX_TOKENS;

    let messages = report_prompt(&info, &context, extra_context.as_deref(), &transcript);
    let cancel = CancellationToken::new();
    let mut errors = Vec::new();
    for step in model_settings.chain.iter().filter(|s| s.enabled) {
        // Get the model's JSON answer: the built-in model returns it at once,
        // cloud models stream it.
        let (text, model) = if step.backend == super::settings::Backend::Local {
            info!("Live Assist: writing meeting report for {} offline with {}", meeting_id, step.label());
            match super::local::generate(&app, &step.model, &messages, &cancel).await {
                Ok(text) => (text, step.model.clone()),
                Err(e) => {
                    warn!("Live Assist: report with {} failed: {}", step.label(), e);
                    errors.push(format!("{}: {}", step.label(), e));
                    continue;
                }
            }
        } else {
            let key = super::commands::api_key_for(step.backend, &model_settings, &state).await;
            let mut request = match build_request(step, &model_settings, key, &messages) {
                Ok(request) => request,
                Err(e) => {
                    errors.push(format!("{}: {}", step.label(), e));
                    continue;
                }
            };
            request.first_token_timeout = request.first_token_timeout.max(Duration::from_secs(30));
            request.total_timeout = REPORT_TIMEOUT;

            info!("Live Assist: writing meeting report for {} with {}", meeting_id, step.label());
            match stream_chat(&HTTP_CLIENT, &request, &cancel, |_| {}).await {
                Ok(outcome) => (outcome.text, request.model),
                Err(e) => {
                    warn!("Live Assist: report with {} failed: {}", step.label(), e.message);
                    errors.push(format!("{}: {}", step.label(), e.message));
                    continue;
                }
            }
        };
        let data = match parse_report_json(&text) {
            Ok(data) => data,
            Err(e) => {
                warn!("Live Assist: report from {} was not valid JSON: {}", step.label(), e);
                errors.push(format!("{}: {}", step.label(), e));
                continue;
            }
        };

        let markdown = render_markdown(&info, &context, &data, &transcript);
        std::fs::write(dir.join(REPORT_FILE), &markdown)
            .map_err(|e| format!("Could not save the report: {}", e))?;
        // Any older HTML copy no longer matches.
        let _ = std::fs::remove_file(dir.join(HTML_FILE));

        // Like the old summary did: replace "Meeting 07_10_26_14_30_05" with a real title.
        let new_title = data.title.trim();
        let mut renamed_to = None;
        if is_automatic_title(&meeting.title) && !new_title.is_empty() {
            match MeetingsRepository::update_meeting_title(state.db_manager.pool(), &meeting_id, new_title).await {
                Ok(true) => renamed_to = Some(new_title.to_string()),
                Ok(false) => {}
                Err(e) => warn!("Live Assist: could not rename meeting {}: {}", meeting_id, e),
            }
        }
        return Ok(ReportResult {
            markdown,
            folder: dir.display().to_string(),
            model: Some(model),
            renamed_to,
        });
    }
    Err(if errors.is_empty() {
        "No model is enabled in the Live Assist chain.".to_string()
    } else {
        errors.join("; ")
    })
}

/// Save the standalone HTML version rendered by the viewer (charts as SVG).
#[tauri::command]
pub async fn live_assist_save_report_html<R: Runtime>(
    app: AppHandle<R>,
    meeting_id: String,
    html: String,
) -> Result<String, String> {
    let path = report_dir(&app, &meeting_id)?.join(HTML_FILE);
    std::fs::write(&path, html).map_err(|e| format!("Could not save the HTML report: {}", e))?;
    Ok(path.display().to_string())
}

#[tauri::command]
pub async fn live_assist_open_report_folder<R: Runtime>(app: AppHandle<R>, meeting_id: String) -> Result<(), String> {
    let dir = report_dir(&app, &meeting_id)?;
    #[cfg(target_os = "windows")]
    let opener = "explorer";
    #[cfg(target_os = "macos")]
    let opener = "open";
    #[cfg(all(not(target_os = "windows"), not(target_os = "macos")))]
    let opener = "xdg-open";
    std::process::Command::new(opener)
        .arg(&dir)
        .spawn()
        .map_err(|e| format!("Could not open {}: {}", dir.display(), e))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn info() -> MeetingInfo<'static> {
        MeetingInfo { title: "Weekly sync", started: "2026-10-07 14:30", date: "2026-10-07", duration_secs: 1800.0 }
    }

    fn sample() -> ReportData {
        parse_report_json(
            r#"Here you go:
```json
{
  "title": "Payments weekly sync",
  "overview": "Rollout is on track.",
  "agenda": [
    {"item": "Q3 rollout", "status": "covered", "minutes": 18, "summary": "Webhooks left.", "decisions": ["Ship Oct 20"], "open_questions": []},
    {"item": "Hiring", "status": "not_covered", "minutes": 0}
  ],
  "other_topics": [{"topic": "Vendor: sandbox [access]", "minutes": 9, "summary": "Still blocked."}],
  "decisions": ["Ship Oct 20"],
  "action_items": [
    {"owner": "Chaithanya", "task": "Finish webhooks: retries", "due": "2026-10-20", "for_me": true},
    {"owner": "Priya", "task": "Chase vendor", "due": "next week", "for_me": false}
  ],
  "for_me": {"commitments": ["Webhooks by Oct 20"], "questions_asked": [{"question": "ETA?", "answered": "partly", "note": "No buffer given"}], "follow_ups": [], "risks": ["Sandbox delay"], "prepare_next": []},
  "timeline": [{"minute": 12, "topic": "Vendor"}, {"minute": 0, "topic": "Rollout status"}]
}
```"#,
        )
        .unwrap()
    }

    #[test]
    fn parses_json_inside_fences_and_ignores_missing_fields() {
        let data = sample();
        assert_eq!(data.agenda.len(), 2);
        assert_eq!(data.agenda[1].summary, "");
        assert!(parse_report_json("no json here").is_err());
        assert!(parse_report_json("} {").is_err());
    }

    #[test]
    fn renders_sections_charts_and_safe_labels() {
        let context = ReportContext {
            brief: MeetingBrief { name: "Chaithanya".into(), ..Default::default() },
            replies: vec![SavedReply { at_secs: 125.0, question: String::new(), answer: "Webhooks are left.".into() }],
        };
        let md = render_markdown(&info(), &context, &sample(), "[00:05] hello\n[00:09] bye");
        assert!(md.starts_with("# Payments weekly sync\n\n*2026-10-07 14:30 · 30 min* · *Report for Chaithanya*"));
        assert!(md.contains("| 1 | Q3 rollout | ✅ Covered | 18 min |"));
        assert!(md.contains("| 2 | Hiring | ⚪ Not covered | 0 min |"));
        // Pie: zero-minute items are skipped, unsafe characters stripped.
        assert!(md.contains("pie showData title Minutes per topic\n    \"Q3 rollout\" : 18\n    \"Vendor sandbox access\" : 9\n"));
        // Timeline sorted by minute, periods without ':'.
        assert!(md.contains("    min 0 : Rollout status\n    min 12 : Vendor\n"));
        // Gantt only for ISO due dates, mine in their own section.
        assert!(md.contains("    section For me\n    Finish webhooks retries : 2026-10-07, 2026-10-20\n"));
        assert!(!md.contains("Chase vendor :"));
        assert!(md.contains("| **Chaithanya (you)** | Finish webhooks: retries | 2026-10-20 |"));
        assert!(md.contains("| ETA? | 🔵 Partly | No buffer given |"));
        assert!(md.contains("### Risks to your work\n\n- Sandbox delay"));
        assert!(md.contains("**02:05 · Answer**\n\n> Webhooks are left."));
        assert!(md.contains("<details>\n<summary>Show transcript</summary>\n\n[00:05] hello  \n"));
    }

    #[test]
    fn charts_are_skipped_without_enough_data() {
        let data = ReportData { overview: "Short.".into(), ..Default::default() };
        let md = render_markdown(&info(), &ReportContext::default(), &data, "");
        assert!(!md.contains("```mermaid"));
        assert!(!md.contains("## For you"));
        assert!(!md.contains("Full transcript"));
        assert!(action_gantt(&sample(), "not-a-date").is_none());
    }

    #[test]
    fn start_time_falls_back_to_the_stored_text() {
        assert_eq!(local_start_time("2026-10-07 14:30:12"), "2026-10-07 14:30");
        assert_eq!(local_start_time("2026-10-07T14:30:12.123Z").len(), 16);
    }

    #[test]
    fn only_automatic_titles_are_replaced() {
        assert!(is_automatic_title("Meeting 07_10_26_14_30_05"));
        assert!(!is_automatic_title("Meeting with vendor"));
        assert!(!is_automatic_title("Payments weekly sync"));
        assert!(!is_automatic_title("Meeting 07_10_26"));
    }

    #[test]
    fn labels_and_dates() {
        assert_eq!(chart_label("  a \"quoted\": [x]  "), "a quoted x");
        assert_eq!(chart_label(""), "Untitled");
        assert!(chart_label(&"word ".repeat(30)).ends_with('…'));
        assert!(is_iso_date("2026-10-20"));
        assert!(!is_iso_date("2026/10/20"));
        assert!(!is_iso_date("next week"));
    }

    #[test]
    fn prompt_includes_brief_replies_and_schema() {
        let context = ReportContext {
            brief: MeetingBrief { name: "Chaithanya".into(), agenda: "1. Q3 rollout".into(), ..Default::default() },
            replies: vec![SavedReply { at_secs: 61.0, question: String::new(), answer: "Auth is done.".into() }],
        };
        let messages = report_prompt(&info(), &context, Some("  Vendor is Acme  "), "[00:05] hello");
        assert!(messages[0].content.contains("\"for_me\""));
        assert!(messages[1].content.contains("Length: 30 minutes"));
        assert!(messages[1].content.contains("Agenda:\n1. Q3 rollout"));
        assert!(messages[1].content.contains("[01:01] Auth is done."));
        assert!(messages[1].content.contains("Extra context from the user:\nVendor is Acme\n"));
        assert!(messages[1].content.ends_with("[00:05] hello\n</transcript>"));
    }
}
