// live_assist/settings.rs
//
// Live Assist (mid-meeting Q&A) settings, persisted in the Tauri store.

use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Runtime};
use tauri_plugin_store::StoreExt;

const STORE_FILE: &str = "live_assist.json";
const STORE_KEY: &str = "settings";

pub const OPENROUTER_CHAT_URL: &str = "https://openrouter.ai/api/v1/chat/completions";
pub const DEFAULT_OPENROUTER_MODEL: &str = "openai/gpt-6-luna";
pub const DEFAULT_DEEPSEEK_BASE_URL: &str = "https://api.deepseek.com";
pub const DEFAULT_DEEPSEEK_MODEL: &str = "deepseek-flash";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Backend {
    OpenRouter,
    DeepSeek,
}

impl Backend {
    pub fn label(self) -> &'static str {
        match self {
            Backend::OpenRouter => "OpenRouter",
            Backend::DeepSeek => "DeepSeek",
        }
    }

    pub fn other(self) -> Backend {
        match self {
            Backend::OpenRouter => Backend::DeepSeek,
            Backend::DeepSeek => Backend::OpenRouter,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct LiveAssistSettings {
    /// Backend tried first; the other one is the fallback.
    pub primary: Backend,
    pub fallback_enabled: bool,

    pub openrouter_model: String,
    /// OpenRouter provider routing: "latency" (fastest first token),
    /// "throughput" (fastest tokens/sec) or "price".
    pub openrouter_sort: String,
    /// Empty means "use the OpenRouter key from Summary settings".
    pub openrouter_api_key: Option<String>,

    pub deepseek_base_url: String,
    pub deepseek_model: String,
    pub deepseek_api_key: Option<String>,

    /// "none" | "minimal" | "low" | "medium" | "high"
    pub reasoning_effort: String,
    pub max_answer_tokens: u32,
    /// Who the user is (name, role, project); used for suggested replies.
    pub about_me: String,
}

impl Default for LiveAssistSettings {
    fn default() -> Self {
        Self {
            primary: Backend::OpenRouter,
            fallback_enabled: true,
            openrouter_model: DEFAULT_OPENROUTER_MODEL.to_string(),
            openrouter_sort: "latency".to_string(),
            openrouter_api_key: None,
            deepseek_base_url: DEFAULT_DEEPSEEK_BASE_URL.to_string(),
            deepseek_model: DEFAULT_DEEPSEEK_MODEL.to_string(),
            deepseek_api_key: None,
            reasoning_effort: "low".to_string(),
            max_answer_tokens: 600,
            about_me: String::new(),
        }
    }
}

impl LiveAssistSettings {
    /// Clamp user-editable values to ones the backends accept.
    pub fn normalized(mut self) -> Self {
        let defaults = Self::default();
        if !matches!(self.openrouter_sort.as_str(), "latency" | "throughput" | "price") {
            self.openrouter_sort = defaults.openrouter_sort;
        }
        if !matches!(
            self.reasoning_effort.as_str(),
            "none" | "minimal" | "low" | "medium" | "high"
        ) {
            self.reasoning_effort = defaults.reasoning_effort;
        }
        if self.openrouter_model.trim().is_empty() {
            self.openrouter_model = defaults.openrouter_model;
        }
        if self.deepseek_model.trim().is_empty() {
            self.deepseek_model = defaults.deepseek_model;
        }
        if self.deepseek_base_url.trim().is_empty() {
            self.deepseek_base_url = defaults.deepseek_base_url;
        }
        self.max_answer_tokens = self.max_answer_tokens.clamp(100, 4000);
        for key in [&mut self.openrouter_api_key, &mut self.deepseek_api_key] {
            if key.as_deref().is_some_and(|k| k.trim().is_empty()) {
                *key = None;
            }
        }
        self
    }
}

pub fn load<R: Runtime>(app: &AppHandle<R>) -> LiveAssistSettings {
    let Ok(store) = app.store(STORE_FILE) else {
        log::warn!("Live Assist: settings store unavailable, using defaults");
        return LiveAssistSettings::default();
    };
    store
        .get(STORE_KEY)
        .and_then(|value| serde_json::from_value::<LiveAssistSettings>(value).ok())
        .unwrap_or_default()
        .normalized()
}

pub fn save<R: Runtime>(app: &AppHandle<R>, settings: LiveAssistSettings) -> Result<LiveAssistSettings, String> {
    let settings = settings.normalized();
    let store = app
        .store(STORE_FILE)
        .map_err(|e| format!("Failed to open Live Assist settings: {}", e))?;
    store.set(
        STORE_KEY,
        serde_json::to_value(&settings).map_err(|e| e.to_string())?,
    );
    store
        .save()
        .map_err(|e| format!("Failed to save Live Assist settings: {}", e))?;
    Ok(settings)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn missing_fields_take_defaults_and_bad_values_are_clamped() {
        let parsed: LiveAssistSettings = serde_json::from_value(serde_json::json!({
            "primary": "deepseek",
            "openrouterSort": "fastest",
            "reasoningEffort": "extreme",
            "maxAnswerTokens": 5,
            "deepseekApiKey": "  "
        }))
        .unwrap();
        let settings = parsed.normalized();
        assert_eq!(settings.primary, Backend::DeepSeek);
        assert_eq!(settings.openrouter_model, DEFAULT_OPENROUTER_MODEL);
        assert_eq!(settings.openrouter_sort, "latency");
        assert_eq!(settings.reasoning_effort, "low");
        assert_eq!(settings.max_answer_tokens, 100);
        assert_eq!(settings.deepseek_api_key, None);
        assert!(settings.fallback_enabled);
    }
}
