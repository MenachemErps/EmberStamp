use super::export::EXPORTING;
use crate::services::{finder_teach, scanner, teach};
use crate::state::{AppState, PhotoRecord};
use std::path::PathBuf;
use std::sync::atomic::Ordering;
use tauri::{AppHandle, Manager, State};

/// Start reading every scan in `folder`. Returns how many files were found.
#[tauri::command]
pub fn start_scan(app: AppHandle, folder: String, recursive: bool) -> Result<usize, String> {
    let path = PathBuf::from(&folder);
    if !path.is_dir() {
        return Err(format!("{folder} is not a folder"));
    }
    // Reading replaces the photo list; a save in progress is still working from it.
    if EXPORTING.load(Ordering::SeqCst) {
        return Err("wait for the dated copies to finish saving first".into());
    }
    // Teaching the reader uses every core; reading a folder at the same time would crawl.
    if teach::running() {
        return Err("wait for the teaching run to finish (or stop it) first".into());
    }
    // Teaching the stamp finder uses every core and the graphics card, and when it finishes it may switch the
    // finder, which must not happen half-way through a folder.
    if finder_teach::running() {
        return Err("wait for the stamp finder teaching run to finish (or stop it) first".into());
    }
    {
        let state = app.state::<AppState>();
        let mut s = state.settings();
        s.last_folder = Some(folder.clone());
        s.recursive = recursive;
        let _ = s.save(&state.config_dir);
        // The semicolon drops the lock guard before `state` goes out of scope.
        if let Ok(mut cur) = state.settings.lock() {
            *cur = s;
        };
    }
    scanner::start(app, path, recursive)
}

#[tauri::command]
pub fn cancel_scan(state: State<'_, AppState>) {
    state.cancel.store(true, Ordering::SeqCst);
}

#[tauri::command]
pub fn get_records(state: State<'_, AppState>) -> Vec<PhotoRecord> {
    state.records.lock().map(|r| r.clone()).unwrap_or_default()
}

#[tauri::command]
pub fn clear_records(state: State<'_, AppState>) -> Result<(), String> {
    if state.scanning.load(Ordering::SeqCst) {
        return Err("stop the scan first".into());
    }
    if EXPORTING.load(Ordering::SeqCst) {
        return Err("wait for the dated copies to finish saving first".into());
    }
    if let Ok(mut r) = state.records.lock() {
        r.clear();
    }
    if let Ok(mut c) = state.image_cache.lock() {
        c.clear();
    }
    Ok(())
}
