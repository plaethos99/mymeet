// live_assist/settings.rs
//
// Live Assist (mid-meeting Q&A) settings, persisted in the Tauri store.

use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Runtime};
use tauri_plugin_store::StoreExt;

const STORE_FILE: &str = "live_assist.json";
const STORE_KEY: &str = "settings";

pub const OPENROUTER_CHAT_URL: &str = "https://openrouter.ai/api/v1/chat/completions";
pub const DEFAULT_HAIKU_MODEL: &str = "anthropic/claude-haiku-5.5";
pub const DEFAULT_LUNA_MODEL: &str = "openai/gpt-6-luna";
pub const DEFAULT_DEEPSEEK_BASE_URL: &str = "https://api.deepseek.com";
pub const DEFAULT_DEEPSEEK_MODEL: &str = "deepseek-flash";
/// Built-in model run by llama-helper on this PC (offline failsafe).
pub const DEFAULT_LOCAL_MODEL: &str = "qwen3.5:4b";
/// Bumped when new default chain steps should be added to saved settings.
const CHAIN_VERSION: u32 = 2;
const MAX_CHAIN_STEPS: usize = 5;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Backend {
    OpenRouter,
    DeepSeek,
    /// The built-in model on this PC (no internet needed).
    Local,
}

impl Backend {
    pub fn label(self) -> &'static str {
        match self {
            Backend::OpenRouter => "OpenRouter",
            Backend::DeepSeek => "DeepSeek",
            Backend::Local => "this PC",
        }
    }
}

/// One model in the answer chain. Steps are tried in order; the next one
/// runs only if the previous fails, times out or has no API key.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ChainStep {
    pub backend: Backend,
    pub model: String,
    #[serde(default = "enabled_by_default")]
    pub enabled: bool,
}

fn enabled_by_default() -> bool {
    true
}

impl ChainStep {
    fn new(backend: Backend, model: &str) -> Self {
        Self { backend, model: model.to_string(), enabled: true }
    }

    /// Display name for status messages, e.g. "claude-haiku-5.5 (OpenRouter)".
    pub fn label(&self) -> String {
        let short = self.model.rsplit('/').next().unwrap_or(&self.model);
        format!("{} ({})", short, self.backend.label())
    }
}

pub fn default_chain() -> Vec<ChainStep> {
    vec![
        ChainStep::new(Backend::OpenRouter, DEFAULT_HAIKU_MODEL),
        ChainStep::new(Backend::OpenRouter, DEFAULT_LUNA_MODEL),
        ChainStep::new(Backend::DeepSeek, DEFAULT_DEEPSEEK_MODEL),
        ChainStep::new(Backend::Local, DEFAULT_LOCAL_MODEL),
    ]
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct LiveAssistSettings {
    /// Models tried in order: first answer wins, later ones are failsafes.
    pub chain: Vec<ChainStep>,
    /// Which default steps saved settings already know about (see CHAIN_VERSION).
    /// Missing in older saved settings, which therefore read as 0.
    #[serde(default)]
    pub chain_version: u32,

    /// OpenRouter provider routing: "latency" (fastest first token),
    /// "throughput" (fastest tokens/sec) or "price".
    pub openrouter_sort: String,
    /// Empty means "use the OpenRouter key from Summary settings".
    pub openrouter_api_key: Option<String>,

    pub deepseek_base_url: String,
    pub deepseek_api_key: Option<String>,

    /// "none" | "minimal" | "low" | "medium" | "high"
    pub reasoning_effort: String,
    pub max_answer_tokens: u32,
}

impl Default for LiveAssistSettings {
    fn default() -> Self {
        Self {
            chain: default_chain(),
            chain_version: CHAIN_VERSION,
            openrouter_sort: "latency".to_string(),
            openrouter_api_key: None,
            deepseek_base_url: DEFAULT_DEEPSEEK_BASE_URL.to_string(),
            deepseek_api_key: None,
            // Answers are read mid-meeting: speed over deliberation.
            reasoning_effort: "none".to_string(),
            max_answer_tokens: 600,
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
        if self.deepseek_base_url.trim().is_empty() {
            self.deepseek_base_url = defaults.deepseek_base_url;
        }
        // Settings saved before the offline failsafe existed get it appended once.
        if self.chain_version < 2 && !self.chain.iter().any(|s| s.backend == Backend::Local) {
            self.chain.push(ChainStep::new(Backend::Local, DEFAULT_LOCAL_MODEL));
        }
        self.chain_version = CHAIN_VERSION;
        self.chain.retain(|step| !step.model.trim().is_empty());
        for step in &mut self.chain {
            step.model = step.model.trim().to_string();
        }
        self.chain.truncate(MAX_CHAIN_STEPS);
        if self.chain.is_empty() {
            self.chain = default_chain();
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
    let Ok(store) = app.store(crate::paths::store_path(STORE_FILE)) else {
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
        .store(crate::paths::store_path(STORE_FILE))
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
    fn default_chain_is_haiku_then_luna_then_deepseek_then_local() {
        let chain = LiveAssistSettings::default().chain;
        assert_eq!(
            chain.iter().map(|s| (s.backend, s.model.as_str())).collect::<Vec<_>>(),
            vec![
                (Backend::OpenRouter, "anthropic/claude-haiku-5.5"),
                (Backend::OpenRouter, "openai/gpt-6-luna"),
                (Backend::DeepSeek, "deepseek-flash"),
                (Backend::Local, "qwen3.5:4b"),
            ]
        );
        assert_eq!(chain[3].label(), "qwen3.5:4b (this PC)");
        assert_eq!(chain[0].label(), "claude-haiku-5.5 (OpenRouter)");
    }

    #[test]
    fn missing_fields_take_defaults_and_bad_values_are_clamped() {
        let parsed: LiveAssistSettings = serde_json::from_value(serde_json::json!({
            "openrouterSort": "fastest",
            "reasoningEffort": "extreme",
            "maxAnswerTokens": 5,
            "deepseekApiKey": "  "
        }))
        .unwrap();
        let settings = parsed.normalized();
        assert_eq!(settings.chain, default_chain());
        assert_eq!(settings.openrouter_sort, "latency");
        assert_eq!(settings.reasoning_effort, "none");
        assert_eq!(settings.max_answer_tokens, 100);
        assert_eq!(settings.deepseek_api_key, None);
    }

    #[test]
    fn chains_saved_before_the_local_failsafe_get_it_once() {
        let saved = serde_json::json!({
            "chain": [{"backend": "openrouter", "model": "openai/gpt-6-luna", "enabled": true}]
        });
        let settings: LiveAssistSettings = serde_json::from_value(saved).unwrap();
        let settings = settings.normalized();
        assert_eq!(settings.chain.len(), 2);
        assert_eq!(settings.chain[1].backend, Backend::Local);
        // Once upgraded, removing it sticks.
        let mut removed = settings.clone();
        removed.chain.truncate(1);
        assert_eq!(removed.normalized().chain.len(), 1);
    }

    #[test]
    fn settings_saved_by_the_old_two_backend_layout_keep_their_keys() {
        // Earlier versions stored primary/fallbackEnabled/openrouterModel.
        let parsed: LiveAssistSettings = serde_json::from_value(serde_json::json!({
            "primary": "deepseek",
            "fallbackEnabled": true,
            "openrouterModel": "openai/gpt-6-luna",
            "openrouterApiKey": "or-key",
            "deepseekApiKey": "ds-key"
        }))
        .unwrap();
        let settings = parsed.normalized();
        assert_eq!(settings.chain, default_chain());
        assert_eq!(settings.openrouter_api_key.as_deref(), Some("or-key"));
        assert_eq!(settings.deepseek_api_key.as_deref(), Some("ds-key"));
    }

    #[test]
    fn empty_models_are_dropped_and_an_empty_chain_resets() {
        let mut settings = LiveAssistSettings::default();
        settings.chain = vec![ChainStep::new(Backend::DeepSeek, "  ")];
        assert_eq!(settings.normalized().chain, default_chain());

        let mut settings = LiveAssistSettings::default();
        settings.chain = vec![
            ChainStep::new(Backend::OpenRouter, " openai/gpt-6-luna "),
            ChainStep::new(Backend::OpenRouter, ""),
        ];
        let chain = settings.normalized().chain;
        assert_eq!(chain, vec![ChainStep::new(Backend::OpenRouter, "openai/gpt-6-luna")]);
    }
}
