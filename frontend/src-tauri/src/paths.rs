// paths.rs
//
// Where MyMeeting keeps its files.
//
// Portable mode: when the folder holding the executable contains a `data`
// folder or a `portable.txt` file, everything (database, settings, models,
// recordings, summaries, browser storage) lives in `<exe folder>\data`, and
// nothing is written to AppData, Music or Documents.
//
// Otherwise (development builds) the usual per-user app data folder is used.

use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use tauri::path::PathResolver;
use tauri::Runtime;

const PORTABLE_MARKER: &str = "portable.txt";
const DATA_DIR: &str = "data";

static PORTABLE_DATA_DIR: OnceLock<Option<PathBuf>> = OnceLock::new();

fn detect(exe_dir: &Path) -> Option<PathBuf> {
    let data = exe_dir.join(DATA_DIR);
    (data.is_dir() || exe_dir.join(PORTABLE_MARKER).is_file()).then_some(data)
}

/// `<exe folder>\data` in portable mode, `None` otherwise. Created on first use.
pub fn portable_data_dir() -> Option<&'static Path> {
    PORTABLE_DATA_DIR
        .get_or_init(|| {
            let exe = std::env::current_exe().ok()?;
            let data = detect(exe.parent()?)?;
            if let Err(e) = std::fs::create_dir_all(&data) {
                eprintln!("MyMeeting: cannot create portable data folder {}: {}", data.display(), e);
                return None;
            }
            Some(data)
        })
        .as_deref()
}

pub fn is_portable() -> bool {
    portable_data_dir().is_some()
}

/// Data folder for code that has no app handle (fallbacks, settings files).
pub fn fallback_data_dir() -> Option<PathBuf> {
    match portable_data_dir() {
        Some(dir) => Some(dir.to_path_buf()),
        None => dirs::data_dir().map(|d| d.join("MyMeeting")),
    }
}

/// Default folder for new recordings.
pub fn portable_recordings_dir() -> Option<PathBuf> {
    portable_data_dir().map(|d| d.join("recordings"))
}

/// Settings file path for tauri-plugin-store. In portable mode an absolute
/// path inside `data`, otherwise the name (resolved against AppData).
pub fn store_path(name: &str) -> PathBuf {
    match portable_data_dir() {
        Some(dir) => dir.join(name),
        None => PathBuf::from(name),
    }
}

/// Portable-aware replacement for `PathResolver::app_data_dir`.
pub trait PortablePaths {
    fn app_data_dir_portable(&self) -> tauri::Result<PathBuf>;
}

impl<R: Runtime> PortablePaths for PathResolver<R> {
    fn app_data_dir_portable(&self) -> tauri::Result<PathBuf> {
        match portable_data_dir() {
            Some(dir) => Ok(dir.to_path_buf()),
            None => self.app_data_dir(),
        }
    }
}

/// Keep the WebView's own storage (cache, IndexedDB, localStorage) in the
/// portable folder too. WebView2 reads this variable when it starts.
pub fn configure_webview_storage() {
    if let Some(dir) = portable_data_dir() {
        std::env::set_var("WEBVIEW2_USER_DATA_FOLDER", dir.join("webview"));
    }
}

/// The folder the app stores its data in (for the UI and diagnostics).
#[tauri::command]
pub fn get_app_data_dir<R: Runtime>(app: tauri::AppHandle<R>) -> Result<String, String> {
    use tauri::Manager;
    app.path()
        .app_data_dir_portable()
        .map(|p| p.to_string_lossy().to_string())
        .map_err(|e| e.to_string())
}

/// Absolute path for a settings file, so the UI's settings stores follow the
/// app into the portable folder.
#[tauri::command]
pub fn get_store_path(name: String) -> Result<String, String> {
    if name.contains(['/', '\\']) || name.contains("..") {
        return Err("Invalid settings file name".to_string());
    }
    Ok(store_path(&name).to_string_lossy().to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn portable_mode_needs_a_data_folder_or_marker() {
        let root = std::env::temp_dir().join(format!("mymeeting-paths-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        assert_eq!(detect(&root), None);

        std::fs::write(root.join(PORTABLE_MARKER), "").unwrap();
        assert_eq!(detect(&root), Some(root.join("data")));
        std::fs::remove_file(root.join(PORTABLE_MARKER)).unwrap();

        std::fs::create_dir_all(root.join("data")).unwrap();
        assert_eq!(detect(&root), Some(root.join("data")));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn store_names_cannot_escape_the_data_folder() {
        assert!(get_store_path("../x.json".into()).is_err());
        assert!(get_store_path("a\\b.json".into()).is_err());
        assert!(get_store_path("preferences.json".into()).unwrap().ends_with("preferences.json"));
    }
}
