// live_assist/mention.rs
//
// Watches the live transcript for the user's name (from the meeting brief)
// and raises an alert. It never generates an answer: the user decides when
// to press Answer.

use crate::audio::transcription::TranscriptUpdate;
use serde::Serialize;
use std::sync::Mutex;
use std::time::{Duration, Instant};
use tauri::{AppHandle, Emitter, Listener, Runtime};

const EVENT_NAME: &str = "live-assist-mention";
/// One alert per burst of mentions ("Chai, ... right, Chai?").
const ALERT_COOLDOWN: Duration = Duration::from_secs(8);

static LAST_ALERT: Mutex<Option<Instant>> = Mutex::new(None);
/// Latest alert with a running number, so remote viewers can notice new ones.
static LATEST: Mutex<Option<(u64, MentionEvent)>> = Mutex::new(None);

/// The most recent name alert and its sequence number (for remote access).
pub fn latest() -> Option<(u64, MentionEvent)> {
    LATEST.lock().ok()?.clone()
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MentionEvent {
    /// Which of the user's names matched.
    pub matched: String,
    /// The transcript line that mentioned them.
    pub text: String,
    pub audio_start_time: f64,
}

fn words(text: &str) -> Vec<String> {
    text.to_lowercase()
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty())
        .map(str::to_string)
        .collect()
}

fn levenshtein(a: &str, b: &str) -> usize {
    let b: Vec<char> = b.chars().collect();
    let mut row: Vec<usize> = (0..=b.len()).collect();
    for (i, ca) in a.chars().enumerate() {
        let mut prev_diag = row[0];
        row[0] = i + 1;
        for (j, &cb) in b.iter().enumerate() {
            let cost = usize::from(ca != cb);
            let next = (row[j + 1] + 1).min(row[j] + 1).min(prev_diag + cost);
            prev_diag = row[j + 1];
            row[j + 1] = next;
        }
    }
    row[b.len()]
}

/// Edits tolerated for a name of this length. Short names must match exactly
/// ("Chai" must not fire on "chat"); longer ones absorb recognition errors
/// ("Chaithanya" heard as "Chaitanya").
fn tolerance(len: usize) -> usize {
    match len {
        0..=4 => 0,
        5..=7 => 1,
        _ => 2,
    }
}

/// Returns the first of `names` mentioned in `text`, allowing for speech
/// recognition misspellings and names split or merged across words.
pub fn find_mention<'a>(text: &str, names: &[&'a str]) -> Option<&'a str> {
    let spoken = words(text);
    names.iter().copied().find(|name| {
        let name_words = words(name);
        if name_words.is_empty() {
            return false;
        }
        let target: String = name_words.concat();
        let allowed = tolerance(target.chars().count());
        // Compare against windows one word shorter/longer too, so
        // "Chai Thanya" or "MaryAnn" still match.
        let sizes = [name_words.len().saturating_sub(1), name_words.len(), name_words.len() + 1];
        sizes.into_iter().filter(|&size| size > 0).any(|size| {
            spoken.windows(size).any(|window| {
                let candidate = window.concat();
                let diff = candidate.chars().count().abs_diff(target.chars().count());
                diff <= allowed && levenshtein(&candidate, &target) <= allowed
            })
        })
    })
}

/// Start listening to transcript updates for name mentions (once, at startup).
pub fn start_listener<R: Runtime>(app: &AppHandle<R>) {
    let handle = app.clone();
    app.listen("transcript-update", move |event| {
        let Ok(update) = serde_json::from_str::<TranscriptUpdate>(event.payload()) else {
            return;
        };
        let brief = super::brief::current();
        let names = brief.names();
        let Some(matched) = find_mention(&update.text, &names) else {
            return;
        };

        if let Ok(mut last) = LAST_ALERT.lock() {
            if last.is_some_and(|t| t.elapsed() < ALERT_COOLDOWN) {
                return;
            }
            *last = Some(Instant::now());
        }
        log::info!("Live Assist: user's name ('{}') mentioned at {:.1}s", matched, update.audio_start_time);
        let mention = MentionEvent {
            matched: matched.to_string(),
            text: update.text,
            audio_start_time: update.audio_start_time,
        };
        if let Ok(mut latest) = LATEST.lock() {
            let next = latest.as_ref().map_or(1, |(id, _)| id + 1);
            *latest = Some((next, mention.clone()));
        }
        let _ = handle.emit(EVENT_NAME, mention);
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    const NAMES: &[&str] = &["Chaithanya", "Chai", "CC"];

    #[test]
    fn exact_and_misheard_names_match() {
        assert_eq!(find_mention("Thanks. Chaithanya, can you give an update?", NAMES), Some("Chaithanya"));
        assert_eq!(find_mention("chaitanya what do you think", NAMES), Some("Chaithanya"));
        assert_eq!(find_mention("Over to you, Chai.", NAMES), Some("Chai"));
        assert_eq!(find_mention("cc, any blockers?", NAMES), Some("CC"));
    }

    #[test]
    fn names_split_or_merged_by_recognition_still_match() {
        assert_eq!(find_mention("so chai thanya are we on track", NAMES), Some("Chaithanya"));
        assert_eq!(find_mention("ask maryann about it", &["Mary Ann"]), Some("Mary Ann"));
    }

    #[test]
    fn short_names_need_an_exact_word_match() {
        assert_eq!(find_mention("let's chat about the roadmap", NAMES), None);
        assert_eq!(find_mention("the chair approved it", NAMES), None);
        assert_eq!(find_mention("we need to CC the vendor", NAMES), Some("CC")); // ambiguous by design
        assert_eq!(find_mention("nothing relevant here", NAMES), None);
        assert_eq!(find_mention("anything", &[]), None);
    }

    #[test]
    fn levenshtein_distances() {
        assert_eq!(levenshtein("chaitanya", "chaithanya"), 1);
        assert_eq!(levenshtein("", "abc"), 3);
        assert_eq!(levenshtein("same", "same"), 0);
    }
}
