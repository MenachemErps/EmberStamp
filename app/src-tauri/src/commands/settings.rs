use super::blocking;
use crate::services::settings_store::{AiSettings, Settings};
use crate::services::{ai, consensus, logger, marks, training};
use crate::state::AppState;
use serde::Serialize;
use tauri::{AppHandle, Manager, State};

#[tauri::command]
pub fn get_settings(state: State<'_, AppState>) -> Settings {
    state.settings()
}

#[tauri::command]
pub fn save_settings(app: AppHandle, state: State<'_, AppState>, settings: Settings) -> Result<Settings, String> {
    // Anything that makes no sense (the first year after the last, a batch of 500, an empty model name) is put right
    // here, so what is saved and what the rest of the app uses is always something a person could have chosen.
    let mut settings = settings.sanitized();
    // The remembered stamp spots are kept by the app itself (see state.rs). The screen's copy may be
    // older than they are, so whatever it sends back for them is ignored.
    settings.engine.spots.clear();
    // So are the folder you read last and whether sub-folders were included: reading a folder saves them, and the
    // window's copy of the settings is older than that. Without this, changing any unrelated setting afterwards
    // put the old folder back.
    if let Ok(cur) = state.settings.lock() {
        settings.last_folder = cur.last_folder.clone();
        settings.recursive = cur.recursive;
    }
    settings.save(&state.config_dir)?;
    let level = settings.log_level;
    let neighbors_changed = state.settings.lock().map(|s| s.neighbors != settings.neighbors).unwrap_or(false);
    if let Ok(mut s) = state.settings.lock() {
        *s = settings;
    }
    logger::set_level(level);
    let now = state.settings();
    logger::note(1, || format!("settings saved: {}", ember_core::diag::options_text(&now.engine)));
    // Switching neighbouring photos on or off takes effect at once (their notes and suggestions appear or go).
    if neighbors_changed {
        consensus::refresh(&app);
    }
    Ok(now)
}

/// Check that the AI key and model name work (one tiny call).
#[tauri::command]
pub async fn test_ai(app: AppHandle, ai_settings: Option<AiSettings>) -> Result<String, String> {
    let ai_settings = match ai_settings {
        Some(a) => a,
        None => app.state::<AppState>().settings().ai,
    };
    blocking(move || ai::test_connection(&ai_settings)).await
}

/// Where the log file is and how big it is.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LogInfo {
    pub path: Option<String>,
    pub bytes: u64,
}

#[tauri::command]
pub fn log_info() -> LogInfo {
    LogInfo { path: logger::path().map(|p| p.display().to_string()), bytes: logger::size() }
}

/// The last lines of the log, to show or to copy.
#[tauri::command]
pub fn log_tail(lines: Option<usize>) -> String {
    logger::tail(lines.unwrap_or(300).clamp(10, 5000))
}

#[tauri::command]
pub fn clear_log() -> Result<(), String> {
    logger::clear()
}

/// Open the folder the log is in (File Explorer on Windows).
#[tauri::command]
pub fn open_log_folder() -> Result<(), String> {
    let dir = logger::dir().ok_or("the app has no log folder yet")?;
    std::fs::create_dir_all(&dir).map_err(|e| format!("could not create {}: {e}", dir.display()))?;
    let program = if cfg!(windows) {
        "explorer"
    } else if cfg!(target_os = "macos") {
        "open"
    } else {
        "xdg-open"
    };
    std::process::Command::new(program)
        .arg(&dir)
        .spawn()
        .map_err(|e| format!("could not open {}: {e}", dir.display()))?;
    Ok(())
}

/// How much teaching data has been kept (see services/marks.rs).
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MarksInfo {
    pub path: String,
    pub marks: usize,
    pub dates: usize,
}

/// Reads marks.jsonl, which grows with every box and date, so it runs off the window's own thread.
#[tauri::command]
pub async fn marks_info(app: AppHandle) -> Result<MarksInfo, String> {
    blocking(move || {
        let state = app.state::<AppState>();
        let (marks, dates) = marks::counts(&state.config_dir);
        Ok(MarksInfo { path: marks::path(&state.config_dir).display().to_string(), marks, dates })
    })
    .await
}

/// What is in the training-crops folder (see services/training.rs). That folder may be on another PC, so it runs
/// off the window's own thread.
#[tauri::command]
pub async fn training_info(app: AppHandle) -> Result<training::TrainingInfo, String> {
    blocking(move || {
        let state = app.state::<AppState>();
        Ok(training::info(&state))
    })
    .await
}

/// Save the crop of every photo confirmed so far.
#[tauri::command]
pub async fn training_save_all(app: AppHandle) -> Result<training::SaveAllResult, String> {
    blocking(move || training::save_all(&app)).await
}
