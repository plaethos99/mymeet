// live_assist/brief.rs
//
// The meeting brief: who the user is and what they bring to this meeting.
// It is fed to every answer and drives name-mention alerts. The last brief is
// remembered so only the parts that change (agenda, status) need editing.

use serde::{Deserialize, Serialize};
use std::sync::{LazyLock, RwLock};
use tauri::{AppHandle, Runtime};
use tauri_plugin_store::StoreExt;

const STORE_FILE: &str = "live_assist.json";
const STORE_KEY: &str = "brief";
const MAX_FIELD_CHARS: usize = 20_000;
const MAX_NICKNAMES: usize = 10;

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct MeetingBrief {
    /// How people address the user, e.g. "Chaithanya".
    pub name: String,
    /// Other names speech recognition or colleagues may use, e.g. "Chai", "CC".
    pub nicknames: Vec<String>,
    /// Role and background, e.g. "Backend lead on the payments team".
    pub role: String,
    /// Agenda for this meeting, one item per line.
    pub agenda: String,
    /// What the user is working on and how far along it is.
    pub work_status: String,
    /// Anything else the user may be asked about: numbers, decisions, links.
    pub notes: String,
}

impl MeetingBrief {
    pub fn normalized(mut self) -> Self {
        for field in [
            &mut self.name,
            &mut self.role,
            &mut self.agenda,
            &mut self.work_status,
            &mut self.notes,
        ] {
            *field = field.trim().chars().take(MAX_FIELD_CHARS).collect();
        }
        let mut seen = Vec::new();
        self.nicknames = self
            .nicknames
            .iter()
            .map(|n| n.trim().to_string())
            .filter(|n| !n.is_empty())
            .filter(|n| {
                let key = n.to_lowercase();
                let new = !seen.contains(&key) && key != self.name.to_lowercase();
                seen.push(key);
                new
            })
            .take(MAX_NICKNAMES)
            .collect();
        self
    }

    /// The name plus nicknames, i.e. everything that should trigger an alert.
    pub fn names(&self) -> Vec<&str> {
        std::iter::once(self.name.as_str())
            .chain(self.nicknames.iter().map(String::as_str))
            .filter(|n| !n.is_empty())
            .collect()
    }

    pub fn is_empty(&self) -> bool {
        self.names().is_empty()
            && self.role.is_empty()
            && self.agenda.is_empty()
            && self.work_status.is_empty()
            && self.notes.is_empty()
    }

    /// Agenda lines with list markers ("1.", "-", "*") removed.
    pub fn agenda_items(&self) -> Vec<String> {
        self.agenda
            .lines()
            .map(|line| strip_list_marker(line.trim()).trim().to_string())
            .filter(|line| !line.is_empty())
            .collect()
    }
}

/// "1. Item", "2) Item", "- Item", "* Item", "• Item" → "Item"; other text unchanged.
fn strip_list_marker(line: &str) -> &str {
    if let Some(rest) = line.strip_prefix(['-', '*', '•']) {
        return rest;
    }
    let digits = line.chars().take_while(|c| c.is_ascii_digit()).count();
    if digits > 0 {
        if let Some(rest) = line[digits..].strip_prefix(['.', ')']) {
            return rest;
        }
    }
    line
}

/// In-memory copy so the name matcher never touches disk per transcript line.
static CURRENT: LazyLock<RwLock<MeetingBrief>> = LazyLock::new(|| RwLock::new(MeetingBrief::default()));

pub fn current() -> MeetingBrief {
    CURRENT.read().map(|b| b.clone()).unwrap_or_default()
}

/// Load the saved brief into memory (called once at startup).
pub fn load_into_memory<R: Runtime>(app: &AppHandle<R>) {
    let brief = app
        .store(crate::paths::store_path(STORE_FILE))
        .ok()
        .and_then(|store| store.get(STORE_KEY))
        .and_then(|value| serde_json::from_value::<MeetingBrief>(value).ok())
        .unwrap_or_default()
        .normalized();
    if let Ok(mut current) = CURRENT.write() {
        *current = brief;
    }
}

pub fn save<R: Runtime>(app: &AppHandle<R>, brief: MeetingBrief) -> Result<MeetingBrief, String> {
    let brief = brief.normalized();
    let store = app
        .store(crate::paths::store_path(STORE_FILE))
        .map_err(|e| format!("Failed to open meeting brief storage: {}", e))?;
    store.set(STORE_KEY, serde_json::to_value(&brief).map_err(|e| e.to_string())?);
    store
        .save()
        .map_err(|e| format!("Failed to save meeting brief: {}", e))?;
    if let Ok(mut current) = CURRENT.write() {
        *current = brief.clone();
    }
    Ok(brief)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalizes_whitespace_and_duplicate_nicknames() {
        let brief = MeetingBrief {
            name: "  Chaithanya ".into(),
            nicknames: vec!["Chai".into(), " chai ".into(), "".into(), "chaithanya".into(), "CC".into()],
            agenda: "\n 1. Q3 rollout\n- Vendor contract\n\n* Hiring \n".into(),
            ..Default::default()
        }
        .normalized();
        assert_eq!(brief.name, "Chaithanya");
        assert_eq!(brief.nicknames, vec!["Chai", "CC"]);
        assert_eq!(brief.names(), vec!["Chaithanya", "Chai", "CC"]);
        assert_eq!(brief.agenda_items(), vec!["Q3 rollout", "Vendor contract", "Hiring"]);
        assert_eq!(strip_list_marker("2025 budget review"), "2025 budget review");
        assert_eq!(strip_list_marker("12) Hiring"), " Hiring");
        assert!(!brief.is_empty());
        assert!(MeetingBrief::default().is_empty());
    }
}
