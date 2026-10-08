// live_assist/local.rs
//
// The offline failsafe: the built-in model (Qwen via llama-helper) running on
// this PC. Slower than the cloud models, but works without internet.

use super::prompt::ChatMessage;
use crate::paths::PortablePaths;
use tauri::{AppHandle, Manager, Runtime};
use tokio_util::sync::CancellationToken;

fn join_role(messages: &[ChatMessage], role: &str) -> String {
    messages
        .iter()
        .filter(|m| m.role == role)
        .map(|m| m.content.as_str())
        .collect::<Vec<_>>()
        .join("\n\n")
}

/// Generate a complete answer with the built-in model.
pub async fn generate<R: Runtime>(
    app: &AppHandle<R>,
    model: &str,
    messages: &[ChatMessage],
    cancel: &CancellationToken,
) -> Result<String, String> {
    let data_dir = app
        .path()
        .app_data_dir_portable()
        .map_err(|e| format!("Could not find the data folder: {}", e))?;
    let system = join_role(messages, "system");
    let user = join_role(messages, "user");
    let text = crate::summary::summary_engine::generate_with_builtin(&data_dir, model, &system, &user, Some(cancel))
        .await
        .map_err(|e| format!("Built-in model: {}", e))?;
    let text = text.trim().to_string();
    if text.is_empty() {
        return Err("The built-in model returned an empty answer".to_string());
    }
    Ok(text)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn joins_messages_by_role() {
        let messages = vec![
            ChatMessage { role: "system", content: "rules".into(), cache_until: None },
            ChatMessage { role: "user", content: "a".into(), cache_until: Some(1) },
            ChatMessage { role: "user", content: "b".into(), cache_until: None },
        ];
        assert_eq!(join_role(&messages, "system"), "rules");
        assert_eq!(join_role(&messages, "user"), "a\n\nb");
    }
}
