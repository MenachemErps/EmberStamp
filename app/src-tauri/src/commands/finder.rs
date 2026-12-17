//! The functions the window calls for the stamp finder. Thin: the work is in `services/finder_teach.rs`.

use super::blocking;
use crate::services::finder_teach::{self, Status};
use tauri::AppHandle;

/// What the finder in use is, what has been taught, and whether a run can start.
#[tauri::command]
pub async fn finder_status(app: AppHandle) -> Result<Status, String> {
    blocking(move || Ok(finder_teach::status(&app))).await
}

/// Start a run in the background (`from_original` = start again from the built-in finder; `no_early_stop` = keep going
/// to the last round even when the score stops improving). Progress comes as events.
#[tauri::command]
pub async fn finder_start(app: AppHandle, from_original: Option<bool>, no_early_stop: Option<bool>) -> Result<(), String> {
    blocking(move || finder_teach::start(&app, from_original.unwrap_or(false), no_early_stop.unwrap_or(false))).await
}

/// Stop the run; nothing is changed.
#[tauri::command]
pub fn finder_stop() {
    finder_teach::stop();
}

/// The window has shown how the last run ended; forget it.
#[tauri::command]
pub fn finder_dismiss() {
    finder_teach::dismiss();
}

/// Switch to a saved finder, or (`None`) back to the one built into the program.
#[tauri::command]
pub async fn finder_use(app: AppHandle, id: Option<String>) -> Result<(), String> {
    blocking(move || finder_teach::use_finder(&app, id)).await
}

#[tauri::command]
pub async fn finder_delete(app: AppHandle, id: String) -> Result<(), String> {
    blocking(move || finder_teach::delete_finder(&app, &id)).await
}

/// Use a finder file you already have; it is tried first and only kept if the program can run it.
#[tauri::command]
pub async fn finder_import(app: AppHandle, path: String) -> Result<String, String> {
    blocking(move || finder_teach::import_file(&app, &path)).await
}

/// Save a finder as finder.onnx in a folder you choose (for the repository).
#[tauri::command]
pub async fn finder_export(app: AppHandle, id: Option<String>, folder: String) -> Result<String, String> {
    blocking(move || finder_teach::export_finder(&app, id, &folder)).await
}

/// "Use it anyway": the finder the last run made although the run did not find it clearly better. It is checked, saved
/// and switched on; the one that was in use stays saved. Returns the id it was saved under.
#[tauri::command]
pub async fn finder_keep_anyway(app: AppHandle) -> Result<String, String> {
    blocking(move || finder_teach::keep_anyway(&app)).await
}
