// live_assist/mod.rs
//
// Live Assist: ask questions about the meeting while it is being recorded.
// Answers stream from an ordered model chain - by default Claude Haiku 5.5,
// then GPT-6 Luna (both via OpenRouter, fastest provider first), then
// DeepSeek's own API as the failsafe.

pub mod brief;
pub mod commands;
pub mod local;
pub mod mention;
pub mod prompt;
pub mod report;
pub mod settings;
pub mod stream;
