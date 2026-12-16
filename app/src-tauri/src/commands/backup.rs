//! The function the window calls to back up RetroDate's data. Thin: the work is in `services/backup.rs`.

use super::blocking;
use crate::services::backup;
use crate::state::AppState;
use serde::Serialize;
use tauri::{AppHandle, Manager};

/// What the window is told after a backup.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BackupDone {
    /// The folder that was made.
    pub folder: String,
    /// How many files it holds.
    pub files: usize,
}

/// Copy everything RetroDate keeps into a new folder inside `dest` (a folder the user chose).
#[tauri::command]
pub async fn backup_data(app: AppHandle, dest: String) -> Result<BackupDone, String> {
    blocking(move || {
        let state = app.state::<AppState>();
        let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0);
        let b = backup::back_up(&state.config_dir, std::path::Path::new(&dest), now)?;
        Ok(BackupDone { folder: b.folder.to_string_lossy().to_string(), files: b.files })
    })
    .await
}
