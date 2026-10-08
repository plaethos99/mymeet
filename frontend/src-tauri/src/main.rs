#![cfg_attr(
    all(not(debug_assertions), target_os = "windows"),
    windows_subsystem = "windows"
)]

use log;
use env_logger;

fn main() {
    std::env::set_var("RUST_LOG", "info");
    env_logger::init();

    // Portable mode: keep the WebView's storage in the portable data folder.
    app_lib::paths::configure_webview_storage();

    // Async logger will be initialized lazily when first needed (after Tauri runtime starts)
    log::info!("Starting application...");
    if let Some(dir) = app_lib::paths::portable_data_dir() {
        log::info!("Portable mode: all data in {}", dir.display());
    }
    app_lib::run();
}
