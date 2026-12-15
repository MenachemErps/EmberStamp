use crate::state::{AppState, ReviewStatus};
use chrono::NaiveDate;
use ember_core::export::{export_one, ExportOptions, ExportResult};
use serde::Serialize;
use std::collections::HashMap;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use tauri::{AppHandle, Emitter, Manager};

/// True while dated copies are being saved. Two saves at once would write the same files, and
/// reading a new folder meanwhile would replace the photo list under it (see library.rs).
pub static EXPORTING: AtomicBool = AtomicBool::new(false);

/// Clears [`EXPORTING`] when dropped - also on an early return, or if the save panics.
struct Running;

impl Drop for Running {
    fn drop(&mut self) {
        EXPORTING.store(false, Ordering::SeqCst);
    }
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ExportProgress {
    pub done: usize,
    pub total: usize,
    pub current: String,
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ExportSummary {
    pub written: usize,
    pub failed: usize,
    pub with_notes: usize,
    pub output_dir: Option<String>,
    pub results: Vec<ExportResult>,
}

/// Save dated copies of every photo that has a date and is `ok` or confirmed (and, if asked,
/// those still marked "check"). Runs in the background; progress arrives as events.
#[tauri::command]
pub fn export_photos(app: AppHandle, options: ExportOptions, include_unchecked: bool) -> Result<usize, String> {
    let state = app.state::<AppState>();
    if state.scanning.load(Ordering::SeqCst) {
        return Err("wait for the folder to finish reading first".into());
    }
    if EXPORTING.swap(true, Ordering::SeqCst) {
        return Err("dated copies are already being saved".into());
    }
    let running = Running;
    {
        let mut s = state.settings();
        s.export = options.clone();
        let _ = s.save(&state.config_dir);
        if let Ok(mut cur) = state.settings.lock() {
            *cur = s;
        }
    }
    let records = state.records.lock().map_err(|_| "busy".to_string())?.clone();
    let mut jobs = Vec::new();
    for r in records {
        let wanted = matches!(r.status, ReviewStatus::Ok | ReviewStatus::Confirmed)
            || (include_unchecked && r.status == ReviewStatus::Check);
        let date = r.date.as_deref().and_then(|d| NaiveDate::parse_from_str(d, "%Y-%m-%d").ok());
        if let (true, Some(d)) = (wanted, date) {
            jobs.push((r.id, r.path.clone(), d, r.rotation));
        }
    }
    let total = jobs.len();
    if total == 0 {
        return Err("nothing to save yet - confirm some dates first".into());
    }
    let app2 = app.clone();
    std::thread::spawn(move || {
        let state = app2.state::<AppState>();
        let mut per_day: HashMap<NaiveDate, u32> = HashMap::new();
        let mut results = Vec::with_capacity(total);
        for (i, (id, path, date, rotation)) in jobs.into_iter().enumerate() {
            let seq = per_day.entry(date).or_insert(0);
            let res = export_one(Path::new(&path), date, *seq, rotation, &options);
            *seq += 1;
            if let Some(t) = &res.target {
                let t = t.clone();
                // Only the same photo: never mark another file as saved.
                let _ = state.update_record(id, move |r| {
                    if r.path == path {
                        r.exported_to = Some(t);
                    }
                });
            }
            let _ = app2.emit(
                "export-progress",
                ExportProgress { done: i + 1, total, current: res.source.clone() },
            );
            results.push(res);
        }
        let summary = ExportSummary {
            written: results.iter().filter(|r| r.error.is_none()).count(),
            failed: results.iter().filter(|r| r.error.is_some()).count(),
            with_notes: results.iter().filter(|r| r.note.is_some()).count(),
            output_dir: options.output_dir.clone(),
            results,
        };
        // Free for the next save before the window hears it is done.
        drop(running);
        let _ = app2.emit("export-finished", summary);
    });
    Ok(total)
}

/// Open a folder (or the folder holding a file) in the system file manager.
#[tauri::command]
pub fn reveal(path: String) -> Result<(), String> {
    let p = Path::new(&path);
    let dir = if p.is_dir() { p.to_path_buf() } else { p.parent().map(|d| d.to_path_buf()).unwrap_or_default() };
    if dir.as_os_str().is_empty() || !dir.is_dir() {
        return Err(format!("{path} is not there any more"));
    }
    #[cfg(target_os = "windows")]
    let cmd = "explorer";
    #[cfg(target_os = "macos")]
    let cmd = "open";
    #[cfg(not(any(target_os = "windows", target_os = "macos")))]
    let cmd = "xdg-open";
    std::process::Command::new(cmd).arg(dir).spawn().map(|_| ()).map_err(|e| e.to_string())
}
