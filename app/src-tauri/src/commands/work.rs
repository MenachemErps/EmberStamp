//! The functions the window calls for saved review work. Thin: the work is in `services/saved_work.rs`.

use super::blocking;
use crate::services::saved_work::{self, Offer, WorkStatus};
use crate::state::AppState;
use tauri::{AppHandle, Manager};

/// Is remembering on, and how many photos have a remembered decision.
#[tauri::command]
pub async fn work_status(app: AppHandle) -> Result<WorkStatus, String> {
    blocking(move || {
        let state = app.state::<AppState>();
        Ok(saved_work::status(&state.config_dir))
    })
    .await
}

/// Switch remembering (and offering) off or on.
#[tauri::command]
pub async fn work_set_off(app: AppHandle, off: bool) -> Result<(), String> {
    blocking(move || {
        let state = app.state::<AppState>();
        saved_work::set_off(&state.config_dir, off)
    })
    .await
}

/// After a folder is read: is there remembered work to bring back onto these photos?
#[tauri::command]
pub async fn work_check(app: AppHandle) -> Result<Option<Offer>, String> {
    blocking(move || {
        let state = app.state::<AppState>();
        Ok(saved_work::check(&state))
    })
    .await
}

/// Bring it back (after you said yes).
#[tauri::command]
pub async fn work_restore(app: AppHandle) -> Result<Offer, String> {
    blocking(move || saved_work::restore(&app)).await
}

/// Forget everything that was kept.
#[tauri::command]
pub async fn work_forget(app: AppHandle) -> Result<(), String> {
    blocking(move || {
        let state = app.state::<AppState>();
        saved_work::forget_all(&state.config_dir)
    })
    .await
}
