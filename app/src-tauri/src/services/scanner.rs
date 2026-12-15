//! Scanning a folder: list the scans, read them in parallel, report each one as it finishes.
//! Photos that need the AI helper are collected and asked about several at a time.
//! With the log on (Settings > Troubleshooting) each photo leaves a block saying what was looked at.

use super::{ai, consensus, decide, logger};
use crate::state::{AiReading, AppState, PhotoRecord, ReviewStatus};
use ember_core::SearchWindow;
use rayon::prelude::*;
use serde::Serialize;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Mutex;
use tauri::{AppHandle, Emitter, Manager};

const EXTENSIONS: [&str; 8] = ["jpg", "jpeg", "png", "tif", "tiff", "bmp", "webp", "jpe"];

pub fn list_images(folder: &Path, recursive: bool) -> Vec<PathBuf> {
    let mut out = Vec::new();
    let mut stack = vec![folder.to_path_buf()];
    while let Some(dir) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(&dir) else { continue };
        for e in entries.flatten() {
            let p = e.path();
            // The kind of the entry itself: a link to a folder is not followed, so a link that
            // points back up the tree cannot make the walk go round for ever.
            let Ok(kind) = e.file_type() else { continue };
            if kind.is_dir() {
                let backups = p.file_name().map(|n| n.to_string_lossy().contains(".emberstamp-")).unwrap_or(false);
                if recursive && !backups {
                    stack.push(p);
                }
                continue;
            }
            if !(kind.is_file() || (kind.is_symlink() && p.is_file())) {
                continue;
            }
            let ok = p
                .extension()
                .map(|x| EXTENSIONS.contains(&x.to_string_lossy().to_ascii_lowercase().as_str()))
                .unwrap_or(false);
            let backup = p.to_string_lossy().contains(".emberstamp-");
            if ok && !backup {
                out.push(p);
            }
        }
    }
    out.sort_by_key(|p| natural_key(&p.to_string_lossy()));
    out
}

/// Sort "scan 2" before "scan 10".
fn natural_key(s: &str) -> Vec<(u8, u64, String)> {
    let mut out = Vec::new();
    let mut num = String::new();
    let mut txt = String::new();
    for c in s.to_lowercase().chars() {
        if c.is_ascii_digit() {
            if !txt.is_empty() {
                out.push((1, 0, std::mem::take(&mut txt)));
            }
            num.push(c);
        } else {
            if !num.is_empty() {
                out.push((0, num.parse().unwrap_or(u64::MAX), std::mem::take(&mut num)));
            }
            txt.push(c);
        }
    }
    if !num.is_empty() {
        out.push((0, num.parse().unwrap_or(u64::MAX), num));
    }
    if !txt.is_empty() {
        out.push((1, 0, txt));
    }
    out
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Progress {
    pub done: usize,
    pub total: usize,
    pub ai_calls: u32,
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Finished {
    pub done: usize,
    pub total: usize,
    pub cancelled: bool,
}

/// A photo waiting for the AI: the crops to show it, already encoded.
struct Pending {
    id: usize,
    windows: Vec<SearchWindow>,
    jpegs: Vec<String>,
}

/// Analyse one record. With `batch`, a photo that wants the AI is returned as [`Pending`] (its
/// stamp close-ups encoded) instead of being asked about on its own. Blocking.
fn analyse(app: &AppHandle, id: usize, batch: bool) -> Result<(PhotoRecord, Option<Pending>), String> {
    let state = app.state::<AppState>();
    let settings = state.settings();
    let mut rec = state.record(id)?;
    let mut pending = None;
    match ember_core::load_rgb(Path::new(&rec.path)) {
        Ok(img) => {
            // `enhanced` is set only when the optional brightened read (off by default) found the date.
            let (analysis, enhanced) = ember_core::analyze_image_ex(&img, &settings.engine);
            // Always take the notes the engine left on this thread: worker threads are reused, so
            // notes left behind (the log can be switched off mid-scan) would pile up and land in
            // the next photo's block.
            let notes = ember_core::diag::take();
            if logger::enabled(1) {
                logger::write(
                    1,
                    &format!(
                        "photo #{id} \"{}\" ({}x{}): {:?} after {} ms\n{}",
                        rec.name,
                        img.width(),
                        img.height(),
                        analysis.status,
                        analysis.elapsed_ms,
                        notes.join("\n")
                    ),
                );
            }
            rec.analysis = Some(analysis);
            rec.enhanced = enhanced;
            rec.error = None;
            if decide::wants_ai(&rec, &settings) {
                if batch {
                    // In a batch only the stamp close-ups go (corners when none was found).
                    let windows = ai::panels_for(&img, rec.analysis.as_ref(), &[], false);
                    match ai::encode_panels(&img, &windows) {
                        Ok(jpegs) => pending = Some(Pending { id, windows, jpegs }),
                        Err(e) => rec.ai = Some(AiReading { error: Some(e), ..Default::default() }),
                    }
                } else {
                    let limit = settings.ai.max_calls;
                    let used = state.ai_calls.fetch_add(1, Ordering::SeqCst);
                    if limit == 0 || used < limit {
                        let reading = ai::read_photo(&img, rec.analysis.as_ref(), &[], &settings.ai, &settings.engine);
                        logger::note(1, || {
                            format!(
                                "  photo #{id}: asked the AI on its own -> {:?} {}{}",
                                reading.text,
                                reading.date.as_deref().unwrap_or("no date"),
                                reading.error.as_ref().map(|e| format!(" (error: {e})")).unwrap_or_default()
                            )
                        });
                        rec.ai = Some(reading);
                    } else {
                        logger::write(1, &format!("  photo #{id}: the AI call limit ({limit}) is reached, so it was not asked"));
                    }
                }
            }
        }
        Err(e) => {
            logger::write(1, &format!("photo #{id} \"{}\" could not be opened: {e}", rec.name));
            rec.error = Some(e.to_string());
            rec.enhanced = None;
        }
    }
    decide::apply(&mut rec, &settings);
    logger::note(1, || {
        format!(
            "  photo #{id}: decided {} (from {:?}), review status {:?}{}",
            rec.date.as_deref().unwrap_or("no date"),
            rec.source,
            rec.status,
            rec.error.as_ref().map(|e| format!(", error: {e}")).unwrap_or_default()
        )
    });
    state.update_record(id, move |r| {
        // Keep anything you did while it was being read.
        let keep_manual = matches!(r.status, ReviewStatus::Confirmed | ReviewStatus::Skipped);
        let (date, source, status) = (r.date.clone(), r.source, r.status);
        let (rotation, rotation_by) = (r.rotation, r.rotation_by);
        *r = rec;
        if keep_manual {
            r.date = date;
            r.source = source;
            r.status = status;
        }
        // Never turned automatically while scanning: the stamp's way up is wrong for photos taken
        // with the camera held sideways. Auto-rotate runs only when you ask for it.
        r.rotation = rotation;
        r.rotation_by = rotation_by;
    })?;
    Ok((state.record(id)?, pending))
}

/// Analyse one record (and ask the AI about it on its own if wanted). Blocking.
#[allow(dead_code)]
pub fn process(app: &AppHandle, id: usize) -> Result<PhotoRecord, String> {
    analyse(app, id, false).map(|(r, _)| r)
}

/// One AI request for several photos; each updated photo is sent as a `scan-item` event.
/// Counts as one call against the AI call limit.
fn send_batch(app: &AppHandle, batch: Vec<Pending>) {
    if batch.is_empty() {
        return;
    }
    let state = app.state::<AppState>();
    let settings = state.settings();
    let limit = settings.ai.max_calls;
    let used = state.ai_calls.fetch_add(1, Ordering::SeqCst);
    if limit != 0 && used >= limit {
        logger::write(1, &format!("AI: the call limit ({limit}) is reached, so a request for {} photos was not sent", batch.len()));
        return;
    }
    let photos: Vec<ai::BatchPhoto> = batch.iter().map(|p| ai::BatchPhoto { windows: &p.windows, jpegs: &p.jpegs }).collect();
    let readings = ai::read_batch(&photos, &settings.ai, &settings.engine);
    logger::note(1, || {
        let with_date = readings.iter().filter(|r| r.date.is_some()).count();
        let first_error = readings.iter().find_map(|r| r.error.as_deref());
        format!(
            "AI: one request for {} photos ({:?}, {}) -> {} with a date{}",
            batch.len(),
            settings.ai.provider,
            settings.ai.model(),
            with_date,
            first_error.map(|e| format!("; error: {e}")).unwrap_or_default()
        )
    });
    for (p, reading) in batch.iter().zip(readings) {
        let updated = state.update_record(p.id, |r| {
            r.ai = Some(reading);
            decide::apply(r, &settings);
        });
        if let Ok(rec) = updated {
            let _ = app.emit("scan-item", &rec);
        }
    }
}

/// Start reading `folder` on a background thread. Results arrive as `scan-item` events. Photos
/// that need the AI are collected and sent `batch_size` at a time.
pub fn start(app: AppHandle, folder: PathBuf, recursive: bool) -> Result<usize, String> {
    let state = app.state::<AppState>();
    if state.scanning.swap(true, Ordering::SeqCst) {
        return Err("a scan is already running".into());
    }
    let files = list_images(&folder, recursive);
    let total = files.len();
    {
        let Ok(mut recs) = state.records.lock() else {
            // Without this the app would think a scan is running for ever and refuse every new one.
            state.scanning.store(false, Ordering::SeqCst);
            return Err("busy".into());
        };
        *recs = files.into_iter().enumerate().map(|(i, p)| PhotoRecord::new(i, p)).collect();
    }
    if let Ok(mut c) = state.image_cache.lock() {
        c.clear();
    }
    state.cancel.store(false, Ordering::SeqCst);
    state.ai_calls.store(0, Ordering::SeqCst);
    let _ = app.emit("scan-started", total);
    logger::note(1, || {
        let s = state.settings();
        format!(
            "scan started: {} ({} images{}); AI mode {:?}; neighbouring photos {}; settings: {}",
            folder.display(),
            total,
            if recursive { ", including sub-folders" } else { "" },
            s.ai.mode,
            if s.neighbors { "on" } else { "off" },
            ember_core::diag::options_text(&s.engine)
        )
    });

    let app2 = app.clone();
    std::thread::spawn(move || {
        let state = app2.state::<AppState>();
        let batch_size = state.settings().ai.batch_size.clamp(1, 30) as usize;
        let queue: Mutex<Vec<Pending>> = Mutex::new(Vec::new());
        let done = AtomicUsize::new(0);
        // Leave a core free so the window stays smooth.
        let threads = std::thread::available_parallelism().map(|n| n.get().saturating_sub(1).max(1)).unwrap_or(2);
        let pool = rayon::ThreadPoolBuilder::new().num_threads(threads).build();
        let work = |id: usize| {
            if state.cancel.load(Ordering::SeqCst) {
                return;
            }
            let res = analyse(&app2, id, true);
            let n = done.fetch_add(1, Ordering::SeqCst) + 1;
            match res {
                Ok((r, pending)) => {
                    let _ = app2.emit("scan-item", &r);
                    if let Some(p) = pending {
                        let full = {
                            let mut q = queue.lock().unwrap_or_else(|e| e.into_inner());
                            q.push(p);
                            if q.len() >= batch_size {
                                Some(std::mem::take(&mut *q))
                            } else {
                                None
                            }
                        };
                        if let Some(b) = full {
                            send_batch(&app2, b);
                        }
                    }
                }
                Err(e) => logger::write(1, &format!("photo #{id} failed: {e}")),
            }
            let _ = app2.emit(
                "scan-progress",
                Progress { done: n, total, ai_calls: state.ai_calls.load(Ordering::SeqCst) },
            );
        };
        // A photo that makes the engine panic must not take the whole scan with it (the app would
        // then think it is still scanning until restarted).
        let guarded = |id: usize| {
            if std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| work(id))).is_err() {
                logger::write(1, &format!("photo #{id}: reading it failed unexpectedly; it was skipped"));
                let _ = state.update_record(id, |r| {
                    r.error = Some("reading this scan failed unexpectedly".into());
                    r.status = ReviewStatus::Error;
                });
                if let Ok(r) = state.record(id) {
                    let _ = app2.emit("scan-item", &r);
                }
                let n = (done.fetch_add(1, Ordering::SeqCst) + 1).min(total);
                let _ = app2.emit("scan-progress", Progress { done: n, total, ai_calls: state.ai_calls.load(Ordering::SeqCst) });
            }
        };
        match pool {
            Ok(p) => p.install(|| (0..total).into_par_iter().for_each(|id| guarded(id))),
            Err(_) => (0..total).for_each(|id| guarded(id)),
        }
        let rest = std::mem::take(&mut *queue.lock().unwrap_or_else(|e| e.into_inner()));
        if !state.cancel.load(Ordering::SeqCst) {
            send_batch(&app2, rest);
            let n = done.load(Ordering::SeqCst);
            let _ = app2.emit("scan-progress", Progress { done: n, total, ai_calls: state.ai_calls.load(Ordering::SeqCst) });
        }
        // With every photo read, the neighbouring photos can help: the unsure ones are read again with their
        // confident neighbours' dates, and each photo is marked with how many neighbours agree.
        if !state.cancel.load(Ordering::SeqCst) {
            consensus::after_scan(&app2);
        }
        let cancelled = state.cancel.load(Ordering::SeqCst);
        state.scanning.store(false, Ordering::SeqCst);
        logger::write(
            1,
            &format!("scan finished: {} of {} photos read{}", done.load(Ordering::SeqCst), total, if cancelled { " (stopped early)" } else { "" }),
        );
        let _ = app2.emit("scan-finished", Finished { done: done.load(Ordering::SeqCst), total, cancelled });
    });
    Ok(total)
}
