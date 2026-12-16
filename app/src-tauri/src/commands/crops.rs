//! The functions the window calls to look through the crops that are waiting for a look. Thin: the work is in
//! `services/training.rs`.

use super::blocking;
use crate::services::training::{self, PendingCrops};
use crate::services::{finder_teach, teach};
use crate::state::AppState;
use tauri::{AppHandle, Manager};

/// A run that is reading labels.csv or boxes.csv would see them change under it.
fn refuse_while_teaching() -> Result<(), String> {
    if teach::running() {
        return Err("Wait for the teaching run to finish (or stop it) first.".to_string());
    }
    if finder_teach::running() {
        return Err("Wait for the stamp finder teaching run to finish (or stop it) first.".to_string());
    }
    Ok(())
}

/// How many crops are waiting for a look, and the first `limit` of them with their pictures.
#[tauri::command]
pub async fn crops_pending(app: AppHandle, limit: Option<usize>) -> Result<PendingCrops, String> {
    blocking(move || {
        let state = app.state::<AppState>();
        training::pending(&state, limit.unwrap_or(30).clamp(1, 60))
    })
    .await
}

/// "Looks right": the label (as you typed it) goes into training.
#[tauri::command]
pub async fn crops_accept(app: AppHandle, image: String, text: String) -> Result<(), String> {
    blocking(move || {
        refuse_while_teaching()?;
        let state = app.state::<AppState>();
        training::resolve(&state, &image, true, Some(text.as_str()))
    })
    .await
}

/// "Wrong spot": the crop, its row and an unsure box are deleted.
#[tauri::command]
pub async fn crops_remove(app: AppHandle, image: String) -> Result<(), String> {
    blocking(move || {
        refuse_while_teaching()?;
        let state = app.state::<AppState>();
        training::resolve(&state, &image, false, None)
    })
    .await
}
