// live_assist/prompt.rs
//
// Prompt construction for mid-meeting questions. The system prompt and the
// transcript come first and only grow at the end, so repeated questions in
// the same meeting reuse the providers' prompt cache (cheaper, faster).

use serde::{Deserialize, Serialize};

/// ~150k tokens. Keeps GPT-6 Luna under its higher-priced >272k input tier
/// even for very long meetings; older lines are dropped first.
const MAX_TRANSCRIPT_CHARS: usize = 600_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum AskMode {
    /// Answer the user's question about the meeting.
    Answer,
    /// Draft what the user should say next.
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

fn system_prompt(about_me: &str) -> String {
    let mut prompt = String::from(
        "You are Meetily Live Assist. The user is in a meeting right now and reads your answer \
         while it is still going on.\n\
         You receive the transcript so far. It comes from speech recognition: there are no \
         speaker labels and some words may be misheard.\n\
         Rules:\n\
         - Base answers on the transcript. If it does not cover the question, say so in one \
           short sentence, then answer from general knowledge and mark that part as such.\n\
         - Never invent what someone said, numbers, dates or commitments.\n\
         - Be brief and scannable: lead with the direct answer, then at most 4 short bullets.\n\
         - Reply in the language the user asks in.\n\
         - Plain text only; simple '-' bullets are fine. No headings or tables.",
    );
    let about_me = about_me.trim();
    if !about_me.is_empty() {
        prompt.push_str("\n\nAbout the user (use this when speaking for them):\n");
        prompt.push_str(about_me);
    }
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

pub fn build_messages(
    about_me: &str,
    meeting_name: Option<&str>,
    lines: &[TranscriptLine],
    mode: AskMode,
    question: &str,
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

    let question = question.trim();
    match mode {
        AskMode::Answer => {
            user.push_str("Question from the user: ");
            user.push_str(question);
        }
        AskMode::Reply => {
            user.push_str(
                "Task: someone in the meeting just asked the user something or is waiting for \
                 their input. Find the most recent question or request aimed at the user near the \
                 end of the transcript and write what the user can say now: first person, ready \
                 to speak aloud, 2-4 sentences. Then add up to 3 short bullet talking points if \
                 useful. If nothing is aimed at the user, say so in one line and suggest a useful \
                 contribution instead.",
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
            content: system_prompt(about_me),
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

    #[test]
    fn transcript_prefix_is_identical_across_modes_for_prompt_caching() {
        let a = build_messages("", Some("Standup"), &lines(), AskMode::Answer, "What's the budget?");
        let r = build_messages("", Some("Standup"), &lines(), AskMode::Reply, "");
        assert_eq!(a[0].content, r[0].content);
        let end = a[1].content.find("</transcript>").unwrap();
        assert_eq!(a[1].content[..end], r[1].content[..end]);
        assert!(a[1].content.contains("[00:05] Budget is 40k for Q3."));
        assert!(a[1].content.contains("[1:02:05] Can you own the rollout?"));
        assert!(a[1].content.ends_with("What's the budget?"));
        // The cacheable prefix ends right after the transcript, before the question.
        let split = a[1].cache_until.unwrap();
        assert!(a[1].content[..split].ends_with("</transcript>\n\n"));
        assert_eq!(a[1].content[..split], r[1].content[..split]);
    }

    #[test]
    fn about_me_only_added_when_present() {
        assert!(!build_messages(" ", None, &lines(), AskMode::Reply, "")[0]
            .content
            .contains("About the user"));
        assert!(build_messages("PM for payments", None, &lines(), AskMode::Reply, "")[0]
            .content
            .contains("PM for payments"));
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
