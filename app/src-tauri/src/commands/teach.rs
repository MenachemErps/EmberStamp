//! The functions the window calls for "Teach Emberstamp". Thin: the work is in `services/teach.rs`.

use super::blocking;
use crate::services::finder_teach;
use crate::services::settings_store::Settings;
use crate::services::teach::{self, Status};
use crate::state::AppState;
use tauri::{AppHandle, Manager};

/// What there is to learn from, what has been taught so far, and whether a run can start.
#[tauri::command]
pub async fn teach_status(app: AppHandle) -> Result<Status, String> {
    blocking(move || Ok(teach::status(&app))).await
}

/// Start a run in the background (`thorough` = the longer one; `finish` = do not stop early when the test stamps stop
/// improving). Progress comes as events.
#[tauri::command]
pub async fn teach_start(app: AppHandle, thorough: Option<bool>, finish: Option<bool>) -> Result<(), String> {
    blocking(move || {
        // Both kinds of teaching use every core; running them together would make each crawl.
        if finder_teach::running() {
            return Err("Wait for the stamp finder teaching run to finish (or stop it) first.".to_string());
        }
        teach::start(&app, thorough.unwrap_or(false), finish.unwrap_or(false))
    })
    .await
}

/// Stop the run; nothing is changed.
#[tauri::command]
pub fn teach_stop() {
    teach::stop();
}

/// Switch to a saved reader, or (`None`) back to the one built into the program.
#[tauri::command]
pub async fn teach_use(app: AppHandle, id: Option<String>) -> Result<(), String> {
    blocking(move || teach::use_reader(&app, id)).await
}

#[tauri::command]
pub async fn teach_delete(app: AppHandle, id: String) -> Result<(), String> {
    blocking(move || teach::delete_reader(&app, &id)).await
}

/// Save a reader's files (for the repository) in a folder you choose.
#[tauri::command]
pub async fn teach_export(app: AppHandle, id: Option<String>, folder: String) -> Result<String, String> {
    blocking(move || teach::export_reader(&app, id, &folder)).await
}

/// "Keep a picture of every stamp I confirm" on or off.
#[tauri::command]
pub async fn teach_keep(app: AppHandle, on: bool) -> Result<Settings, String> {
    blocking(move || teach::keep_pictures(&app, on)).await
}

#[tauri::command]
pub async fn teach_add_folder(app: AppHandle, folder: String) -> Result<(), String> {
    blocking(move || {
        let state = app.state::<AppState>();
        teach::add_folder(&state, &folder)
    })
    .await
}

#[tauri::command]
pub async fn teach_remove_folder(app: AppHandle, folder: String) -> Result<(), String> {
    blocking(move || {
        let state = app.state::<AppState>();
        teach::remove_folder(&state, &folder)
    })
    .await
}

/// Read the photos still marked "check" or "no stamp" again with the reader now in use.
#[tauri::command]
pub async fn teach_reread_unsure(app: AppHandle) -> Result<usize, String> {
    blocking(move || {
        if finder_teach::running() {
            return Err("Wait for the stamp finder teaching run to finish (or stop it) first.".to_string());
        }
        teach::reread_unsure(&app)
    })
    .await
}
