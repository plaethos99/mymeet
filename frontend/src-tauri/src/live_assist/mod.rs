// live_assist/mod.rs
//
// Live Assist: ask questions about the meeting while it is being recorded.
// Answers stream from GPT-6 Luna on OpenRouter (fastest provider first) with
// DeepSeek's own API as the fallback, or the reverse if configured.

pub mod commands;
pub mod prompt;
pub mod settings;
pub mod stream;
