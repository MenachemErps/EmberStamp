use crate::services::scanner;
use crate::state::{AppState, ReviewStatus};
use chrono::NaiveDate;
use ember_core::export::{export_one_to, target_for, ExportOptions, ExportResult};
use serde::Serialize;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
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

/// A path in a form that is the same however it was written (slashes, capital letters), for telling whether two
/// photos are about to be saved under one name. (Windows does not tell `A.jpg` from `a.jpg`.)
fn name_key(p: &Path) -> String {
    p.to_string_lossy().replace('\\', "/").to_lowercase()
}

/// A file name no earlier photo in this save was written under. A second photo called `IMG_1.jpg` becomes
/// `IMG_1_2.jpg`, a third `IMG_1_3.jpg`, and so on. Returns the name and whether it had to be changed.
/// Without this, a folder with sub-folders (each with its own `IMG_0001.jpg`) saved the later photos over the
/// earlier ones, and the summary still counted every one as saved.
fn unique_target(target: PathBuf, used: &mut HashSet<String>) -> (PathBuf, bool) {
    if used.insert(name_key(&target)) {
        return (target, false);
    }
    let stem = target.file_stem().map(|s| s.to_string_lossy().to_string()).unwrap_or_default();
    let ext = target.extension().map(|e| e.to_string_lossy().to_string());
    let mut n = 2u32;
    loop {
        let name = match &ext {
            Some(e) => format!("{stem}_{n}.{e}"),
            None => format!("{stem}_{n}"),
        };
        let candidate = target.with_file_name(name);
        if used.insert(name_key(&candidate)) {
            return (candidate, true);
        }
        n += 1;
    }
}

/// Save one photo; a panic inside becomes an error for that photo instead of ending the whole save (which would
/// leave the window waiting for a result that never comes).
fn guarded_export(src: &Path, target: &Path, date: NaiveDate, seq: u32, rotation: u16, opts: &ExportOptions) -> ExportResult {
    let run = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| export_one_to(src, target, date, seq, rotation, opts)));
    run.unwrap_or_else(|_| ExportResult {
        source: src.to_string_lossy().to_string(),
        target: None,
        exif_written: false,
        note: None,
        error: Some("saving this photo failed unexpectedly".to_string()),
    })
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
        // The dated copies must not be read again as new photos the next time a folder above them is read.
        if !options.in_place {
            if let Some(dir) = options.output_dir.as_deref().filter(|d| !d.trim().is_empty()) {
                scanner::mark_output_folder(Path::new(dir));
            }
        }
        let mut per_day: HashMap<NaiveDate, u32> = HashMap::new();
        let mut used: HashSet<String> = HashSet::new();
        let mut results = Vec::with_capacity(total);
        for (i, (id, path, date, rotation)) in jobs.into_iter().enumerate() {
            let seq = per_day.entry(date).or_insert(0);
            let src = Path::new(&path);
            let res = match target_for(src, date, &options) {
                Ok(t) => {
                    let (target, renamed) = unique_target(t, &mut used);
                    let mut res = guarded_export(src, &target, date, *seq, rotation, &options);
                    if renamed && res.error.is_none() {
                        let shown = target.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
                        let why = format!("saved as {shown} because another photo in this save already has that name");
                        res.note = Some(match res.note.take() {
                            Some(old) => format!("{old}; {why}"),
                            None => why,
                        });
                    }
                    res
                }
                Err(e) => ExportResult { source: path.clone(), target: None, exif_written: false, note: None, error: Some(e) },
            };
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn two_photos_with_one_name_get_two_files() {
        let mut used = HashSet::new();
        let a = PathBuf::from("out/IMG_1.jpg");
        assert_eq!(unique_target(a.clone(), &mut used), (a.clone(), false));
        assert_eq!(unique_target(a.clone(), &mut used), (PathBuf::from("out/IMG_1_2.jpg"), true));
        // capital letters do not make a different file on Windows
        assert_eq!(unique_target(PathBuf::from("OUT/img_1.JPG"), &mut used), (PathBuf::from("OUT/img_1_3.JPG"), true));
        // a different folder is a different file
        assert_eq!(unique_target(PathBuf::from("out/1998/IMG_1.jpg"), &mut used), (PathBuf::from("out/1998/IMG_1.jpg"), false));
        // no extension
        let mut used = HashSet::new();
        assert_eq!(unique_target(PathBuf::from("out/scan"), &mut used), (PathBuf::from("out/scan"), false));
        assert_eq!(unique_target(PathBuf::from("out/scan"), &mut used), (PathBuf::from("out/scan_2"), true));
    }
}
