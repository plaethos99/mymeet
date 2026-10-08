// live_assist/prompt.rs
//
// Prompt construction for mid-meeting questions. The system prompt (with the
// meeting brief) and the transcript come first and only grow at the end, so
// repeated questions in the same meeting reuse the providers' prompt cache
// (cheaper, faster). Everything that changes per click comes after.

use super::brief::MeetingBrief;
use serde::{Deserialize, Serialize};

/// ~150k tokens. Keeps GPT-6 Luna under its higher-priced >272k input tier
/// even for very long meetings; older lines are dropped first.
const MAX_TRANSCRIPT_CHARS: usize = 600_000;
/// Earlier replies shown to the model so it builds on them instead of
/// repeating itself.
const MAX_PREVIOUS_REPLIES: usize = 5;
const MAX_PREVIOUS_REPLY_CHARS: usize = 800;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum AskMode {
    /// Answer a question the user typed about the meeting.
    Answer,
    /// The Answer button: draft what the user should say right now.
    Reply,
}

#[derive(Debug, Clone, Serialize)]
pub struct ChatMessage {
    pub role: &'static str,
    pub content: String,
    /// Byte offset where the stable, cacheable part of `content` ends. Only
    /// backends that need explicit cache breakpoints (Anthropic) use it.
    #[serde(skip)]
    pub cache_until: Option<usize>,
}

pub struct TranscriptLine<'a> {
    pub start_secs: f64,
    pub text: &'a str,
}

/// A reply already shown to the user earlier in this meeting.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PreviousReply {
    /// Recording time the reply was requested at, in seconds.
    #[serde(default)]
    pub at_secs: f64,
    /// What the user typed, empty for the Answer button.
    #[serde(default)]
    pub question: String,
    pub answer: String,
}

fn system_prompt(brief: &MeetingBrief) -> String {
    let mut prompt = String::from(
        "You are MyMeeting Live Assist. The user is in a meeting right now and reads your reply \
         while the meeting continues, often to say it out loud.\n\
         You receive the transcript so far. It comes from speech recognition: there are no \
         speaker labels, people talk over each other, and some words are misheard or garbled.\n\
         Rules:\n\
         - Ground everything in the transcript and the user's brief below. If neither covers \
           something, say so in a few words; mark anything from general knowledge as such.\n\
         - Never invent what someone said, numbers, dates, progress or commitments.\n\
         - Be brief and scannable. Plain text only; simple '-' bullets are fine. No headings or tables.\n\
         - Reply in the language of the meeting unless the user writes in another language.",
    );
    if brief.is_empty() {
        return prompt;
    }

    prompt.push_str("\n\n<user_brief>\n");
    let names = brief.names();
    if !names.is_empty() {
        prompt.push_str(&format!("Name: {}\n", names.join(" / ")));
    }
    let sections = [
        ("Role", &brief.role),
        ("Meeting agenda", &brief.agenda),
        ("What I'm working on and progress", &brief.work_status),
        ("Notes", &brief.notes),
    ];
    for (title, value) in sections {
        if !value.is_empty() {
            prompt.push_str(&format!("{}:\n{}\n", title, value));
        }
    }
    prompt.push_str("</user_brief>\nWhen speaking for the user, use their brief as their own knowledge.");
    prompt
}

fn format_time(secs: f64) -> String {
    let total = secs.max(0.0).floor() as u64;
    let (h, m, s) = (total / 3600, (total / 60) % 60, total % 60);
    if h > 0 {
        format!("{}:{:02}:{:02}", h, m, s)
    } else {
        format!("{:02}:{:02}", m, s)
    }
}

/// Render transcript lines, keeping the most recent ones if over budget.
pub fn render_transcript(lines: &[TranscriptLine]) -> (String, bool) {
    let rendered: Vec<String> = lines
        .iter()
        .filter(|line| !line.text.trim().is_empty())
        .map(|line| format!("[{}] {}", format_time(line.start_secs), line.text.trim()))
        .collect();

    let mut total = 0;
    let mut first_kept = rendered.len();
    for (i, line) in rendered.iter().enumerate().rev() {
        if total + line.len() + 1 > MAX_TRANSCRIPT_CHARS {
            break;
        }
        total += line.len() + 1;
        first_kept = i;
    }
    (rendered[first_kept..].join("\n"), first_kept > 0)
}

fn render_previous_replies(previous: &[PreviousReply]) -> String {
    let recent = &previous[previous.len().saturating_sub(MAX_PREVIOUS_REPLIES)..];
    let mut out = String::new();
    for reply in recent.iter().filter(|r| !r.answer.trim().is_empty()) {
        let answer: String = reply.answer.trim().chars().take(MAX_PREVIOUS_REPLY_CHARS).collect();
        let asked = if reply.question.trim().is_empty() {
            "Answer button".to_string()
        } else {
            format!("asked \"{}\"", reply.question.trim())
        };
        out.push_str(&format!("[{}] ({}) {}\n", format_time(reply.at_secs), asked, answer));
    }
    out
}

pub fn build_messages(
    brief: &MeetingBrief,
    meeting_name: Option<&str>,
    lines: &[TranscriptLine],
    mode: AskMode,
    question: &str,
    previous: &[PreviousReply],
) -> Vec<ChatMessage> {
    let (transcript, truncated) = render_transcript(lines);
    let mut user = String::new();
    if let Some(name) = meeting_name.filter(|n| !n.trim().is_empty()) {
        user.push_str(&format!("Meeting: {}\n", name.trim()));
    }
    user.push_str("Transcript so far ([mm:ss] from the start of the recording):\n");
    if truncated {
        user.push_str("(earlier part omitted for length)\n");
    }
    user.push_str("<transcript>\n");
    user.push_str(&transcript);
    user.push_str("\n</transcript>\n\n");
    let cache_until = Some(user.len());

    let earlier = render_previous_replies(previous);
    if !earlier.is_empty() {
        user.push_str(
            "Replies already shown to the user in this meeting (build on these; don't repeat \
             them unless the same thing is asked again):\n",
        );
        user.push_str(&earlier);
        user.push('\n');
    }

    let question = question.trim();
    match mode {
        AskMode::Answer => {
            user.push_str("Question from the user: ");
            user.push_str(question);
        }
        AskMode::Reply => {
            user.push_str(
                "The user just pressed Answer: they need something to say right now.\n\
                 1. Find the most recent question, request or point the user should respond to, \
                 near the end of the transcript: addressed to them by name, to \"you\", or to the \
                 group. Look through crosstalk and garbled words.\n\
                 2. Write what the user can say now: first person, 2-4 natural spoken sentences, \
                 using facts from their brief (progress, numbers, dates, blockers).\n\
                 3. Then up to 3 short '-' bullets with the key facts to mention.\n\
                 If several questions came at once, answer the most recent or most important \
                 first and add one line on each other one. If the transcript is too unclear to \
                 tell what was asked, say so in a few words and give one short clarifying line \
                 the user can say. If the meeting moved on since an earlier reply, answer the new \
                 point.",
            );
            if !question.is_empty() {
                user.push_str("\nExtra guidance from the user: ");
                user.push_str(question);
            }
        }
    }

    vec![
        ChatMessage {
            role: "system",
            content: system_prompt(brief),
            cache_until: None,
        },
        ChatMessage {
            role: "user",
            content: user,
            cache_until,
        },
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lines() -> Vec<TranscriptLine<'static>> {
        vec![
            TranscriptLine { start_secs: 5.2, text: "Budget is 40k for Q3." },
            TranscriptLine { start_secs: 3725.0, text: "  Can you own the rollout?  " },
            TranscriptLine { start_secs: 3730.0, text: "   " },
        ]
    }

    fn brief() -> MeetingBrief {
        MeetingBrief {
            name: "Chaithanya".into(),
            nicknames: vec!["Chai".into()],
            role: "Backend lead, payments".into(),
            agenda: "1. Q3 rollout\n2. Hiring".into(),
            work_status: "Payments API migration 70% done; webhooks left; ETA Oct 20".into(),
            notes: String::new(),
        }
    }

    #[test]
    fn transcript_prefix_is_identical_across_modes_for_prompt_caching() {
        let previous = vec![PreviousReply { at_secs: 61.0, question: String::new(), answer: "Auth is done.".into() }];
        let a = build_messages(&brief(), Some("Standup"), &lines(), AskMode::Answer, "What's the budget?", &[]);
        let r = build_messages(&brief(), Some("Standup"), &lines(), AskMode::Reply, "", &previous);
        assert_eq!(a[0].content, r[0].content);
        assert!(a[1].content.contains("[00:05] Budget is 40k for Q3."));
        assert!(a[1].content.contains("[1:02:05] Can you own the rollout?"));
        assert!(a[1].content.ends_with("What's the budget?"));
        // The cacheable prefix ends right after the transcript; previous replies
        // and the request come after it.
        let split = a[1].cache_until.unwrap();
        assert!(a[1].content[..split].ends_with("</transcript>\n\n"));
        assert_eq!(a[1].content[..split], r[1].content[..split]);
        assert!(r[1].content[split..].contains("[01:01] (Answer button) Auth is done."));
    }

    #[test]
    fn brief_is_in_the_system_prompt_only_when_filled() {
        let system = &build_messages(&brief(), None, &lines(), AskMode::Reply, "", &[])[0].content;
        assert!(system.contains("Name: Chaithanya / Chai"));
        assert!(system.contains("Meeting agenda:\n1. Q3 rollout\n2. Hiring"));
        assert!(system.contains("ETA Oct 20"));
        assert!(!system.contains("Notes:"));
        let empty = &build_messages(&MeetingBrief::default(), None, &lines(), AskMode::Reply, "", &[])[0].content;
        assert!(!empty.contains("<user_brief>"));
    }

    #[test]
    fn only_the_latest_previous_replies_are_included() {
        let previous: Vec<PreviousReply> = (0..8)
            .map(|i| PreviousReply { at_secs: i as f64, question: format!("q{}", i), answer: format!("a{}", i) })
            .collect();
        let rendered = render_previous_replies(&previous);
        assert!(!rendered.contains("a2"));
        assert!(rendered.contains("(asked \"q3\") a3"));
        assert!(rendered.ends_with("a7\n"));
    }

    #[test]
    fn long_transcripts_keep_the_most_recent_lines() {
        let text = "x".repeat(1000);
        let many: Vec<TranscriptLine> = (0..1000)
            .map(|i| TranscriptLine { start_secs: i as f64, text: &text })
            .collect();
        let (rendered, truncated) = render_transcript(&many);
        assert!(truncated);
        assert!(rendered.len() <= MAX_TRANSCRIPT_CHARS);
        assert!(rendered.ends_with(&format!("[16:39] {}", text)));
    }
}
