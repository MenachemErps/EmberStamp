//! Scanning a folder: list the scans, read them in parallel, report each one as it finishes.
//! Photos that need the AI helper are collected and asked about several at a time.
//! With the log on (Settings > Troubleshooting) each photo leaves a block saying what was looked at.

use super::settings_store::Settings;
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

/// A folder holding this file is where RetroDate saved dated copies: reading a folder (with its sub-folders) skips it, so
/// the copies are not read again as if they were new photos.
pub const OUTPUT_MARKER: &str = ".retrodate-output";

/// The same marker as the program wrote when it was called Emberstamp. A folder that has it is still skipped.
const OLD_OUTPUT_MARKER: &str = ".emberstamp-output";

/// Backup folders and temporary files of ours have one of these in their names (`.retrodate-backups`, `x.jpg.retrodate-tmp`),
/// and so do the ones the program made under its old name. None of them is a photo to read.
const OUR_NAME_MARKS: [&str; 2] = [".retrodate-", ".emberstamp-"];

fn is_ours(name: &str) -> bool {
    OUR_NAME_MARKS.iter().any(|m| name.contains(m))
}

/// Put [`OUTPUT_MARKER`] in `dir` (made if needed). Failing is harmless: the copies would then be found by a scan of a
/// folder above them, as before.
pub fn mark_output_folder(dir: &Path) {
    if std::fs::create_dir_all(dir).is_ok() {
        let _ = std::fs::write(
            dir.join(OUTPUT_MARKER),
            "Dated copies saved by RetroDate are in this folder, so reading a folder above it skips it.\nDelete this file to read it, or choose this folder itself when reading.\n",
        );
    }
}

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
                // Backups and the saved dated copies are not photos to read. Only the folder's own NAME counts: a
                // scan folder that happens to have ".retrodate-" somewhere in its path is still read.
                let backups = p.file_name().map(|n| is_ours(&n.to_string_lossy())).unwrap_or(false);
                let saved_copies = p.join(OUTPUT_MARKER).is_file() || p.join(OLD_OUTPUT_MARKER).is_file();
                if recursive && !backups && !saved_copies {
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
            // A file of ours (a temporary or backup copy), by its own name
            let ours = p.file_name().map(|n| is_ours(&n.to_string_lossy())).unwrap_or(false);
            if ok && !ours {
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

/// Take one AI request out of the scan's allowance (`limit` of 0 = no limit). The count only goes up for a request that
/// is really going to be made - before, a photo past the limit still added one, so the counter shown while scanning
/// climbed past the limit.
fn take_ai_call(state: &AppState, limit: u32) -> bool {
    state
        .ai_calls
        .fetch_update(Ordering::SeqCst, Ordering::SeqCst, |n| if limit == 0 || n < limit { Some(n.saturating_add(1)) } else { None })
        .is_ok()
}

/// What Review says when a photo's best reading is NOT the one the plain search settled on: a remembered stamp spot, the
/// second-chance search for faint dots or dashes, or the brightened read took its place. The plain search's reason would be
/// about a different reading, so it is not shown; what all three have in common is true of each.
const EXTRA_SEARCH_WHY: &str = "it came from an extra search (a stamp spot you remembered, the second-chance search for faint dots or dashes, or the brightened read), and a date found that way always waits for you to confirm it";

/// Why a photo needs a look, in words, for Review to show without the log: the engine's own sentence, but only when it is
/// about the reading that ended up best (`verdict` is the sentence and a key of the reading it was about). `None` for a
/// photo that does not need a look.
fn why_for(a: &ember_core::Analysis, verdict: Option<(String, String)>) -> Option<String> {
    if a.status != ember_core::Status::Check {
        return None;
    }
    let best = a.best.as_ref()?;
    match verdict {
        Some((why, about)) if about == ember_core::diag::reading_key(&best.text, best.stamp) => Some(why),
        _ => Some(EXTRA_SEARCH_WHY.to_string()),
    }
}

/// Analyse one record. With `batch`, a photo that wants the AI is returned as [`Pending`] (its
/// stamp close-ups encoded) instead of being asked about on its own. Blocking. `settings` are the ones the scan
/// started with, so a setting changed half-way does not make one folder read two different ways.
fn analyse(app: &AppHandle, id: usize, batch: bool, settings: &Settings) -> Result<(PhotoRecord, Option<Pending>), String> {
    let state = app.state::<AppState>();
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
            // The engine's reason this photo needs a look is kept whatever the log level; take it on the same thread, now.
            let verdict = ember_core::diag::take_verdict();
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
            rec.why = why_for(&analysis, verdict);
            rec.analysis = Some(analysis);
            rec.enhanced = enhanced;
            rec.error = None;
            if decide::wants_ai(&rec, settings) {
                if batch {
                    // In a batch only the stamp close-ups go (corners when none was found).
                    let windows = ai::panels_for(&img, rec.analysis.as_ref(), &[], false);
                    match ai::encode_panels(&img, &windows) {
                        Ok(jpegs) => pending = Some(Pending { id, windows, jpegs }),
                        Err(e) => rec.ai = Some(AiReading { error: Some(e), ..Default::default() }),
                    }
                } else {
                    let limit = settings.ai.max_calls;
                    if take_ai_call(&state, limit) {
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
                        rec.ai = Some(AiReading {
                            error: Some(format!("The AI call limit ({limit}) for this scan was reached, so this photo was not asked.")),
                            ..Default::default()
                        });
                    }
                }
            }
        }
        Err(e) => {
            logger::write(1, &format!("photo #{id} \"{}\" could not be opened: {e}", rec.name));
            rec.error = Some(e.to_string());
            rec.enhanced = None;
            rec.why = None;
        }
    }
    decide::apply(&mut rec, settings);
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

/// These photos will not be asked about: say why on each of them (Review shows it) instead of leaving them as if
/// nobody had tried. Each updated photo is sent as a `scan-item` event.
fn mark_unasked(app: &AppHandle, batch: &[Pending], why: &str, settings: &Settings) {
    let state = app.state::<AppState>();
    for p in batch {
        let why = why.to_string();
        let updated = state.update_record(p.id, |r| {
            r.ai = Some(AiReading { error: Some(why), ..Default::default() });
            decide::apply(r, settings);
        });
        if let Ok(rec) = updated {
            let _ = app.emit("scan-item", &rec);
        }
    }
}

/// The AI request(s) for several photos; each updated photo is sent as a `scan-item` event.
/// Every request that is really made takes one place in the AI call limit: a batch is usually one request, but one that
/// has more pictures than a request carries is several, and one the provider turns away is sent again in pieces. Once the
/// limit is used up the rest are not sent, and each photo not sent says so. Whatever goes wrong - the limit, a crash, an
/// answer for fewer photos than were sent - every photo in the batch ends up with an answer or a reason, none are dropped.
fn send_batch(app: &AppHandle, batch: Vec<Pending>, settings: &Settings) {
    if batch.is_empty() {
        return;
    }
    let state = app.state::<AppState>();
    let limit = settings.ai.max_calls;
    let photos: Vec<ai::BatchPhoto> = batch.iter().map(|p| ai::BatchPhoto { windows: &p.windows, jpegs: &p.jpegs }).collect();
    let allow = || take_ai_call(&state, limit);
    let asked = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| ai::read_batch_limited(&photos, &settings.ai, &settings.engine, &allow)));
    let mut readings: Vec<AiReading> = match asked {
        Ok(r) => r,
        Err(_) => {
            logger::write(1, "AI: the request for a batch failed unexpectedly");
            Vec::new()
        }
    };
    // one answer for every photo sent (a short reply used to drop the last ones without a word)
    while readings.len() < batch.len() {
        readings.push(AiReading { error: Some("The AI gave no answer for this photo.".to_string()), ..Default::default() });
    }
    readings.truncate(batch.len());
    // a photo whose request the limit did not allow says so in the scan's own words
    let not_sent = readings.iter().filter(|r| r.error.as_deref() == Some(ai::CALL_LIMIT)).count();
    if not_sent > 0 {
        logger::write(1, &format!("AI: the call limit ({limit}) is reached, so {not_sent} of {} photos were not sent", batch.len()));
        let why = format!("The AI call limit ({limit}) for this scan was reached, so this photo was not asked.");
        for r in readings.iter_mut().filter(|r| r.error.as_deref() == Some(ai::CALL_LIMIT)) {
            r.error = Some(why.clone());
        }
    }
    logger::note(1, || {
        let with_date = readings.iter().filter(|r| r.date.is_some()).count();
        let first_error = readings.iter().find_map(|r| r.error.as_deref());
        format!(
            "AI: {} photos asked ({:?}, {}) -> {} with a date{}",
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
            decide::apply(r, settings);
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
    // The settings this folder is read with, taken once: a setting changed while it is being read applies to the next
    // folder, not to just the photos that happen to be left.
    let settings = state.settings();
    logger::note(1, || {
        format!(
            "scan started: {} ({} images{}); AI mode {:?}; neighbouring photos {}; settings: {}",
            folder.display(),
            total,
            if recursive { ", including sub-folders" } else { "" },
            settings.ai.mode,
            if settings.neighbors { "on" } else { "off" },
            ember_core::diag::options_text(&settings.engine)
        )
    });

    let app2 = app.clone();
    std::thread::spawn(move || {
        let state = app2.state::<AppState>();
        let batch_size = settings.ai.batch_size.clamp(1, 30) as usize;
        let queue: Mutex<Vec<Pending>> = Mutex::new(Vec::new());
        let done = AtomicUsize::new(0);
        // Leave a core free so the window stays smooth.
        let threads = std::thread::available_parallelism().map(|n| n.get().saturating_sub(1).max(1)).unwrap_or(2);
        let pool = rayon::ThreadPoolBuilder::new().num_threads(threads).build();
        let work = |id: usize| {
            if state.cancel.load(Ordering::SeqCst) {
                return;
            }
            let res = analyse(&app2, id, true, &settings);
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
                            send_batch(&app2, b, &settings);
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
            send_batch(&app2, rest, &settings);
            let n = done.load(Ordering::SeqCst);
            let _ = app2.emit("scan-progress", Progress { done: n, total, ai_calls: state.ai_calls.load(Ordering::SeqCst) });
        } else {
            // stopped: the photos still waiting for the AI say so, instead of looking as if the AI had not been wanted
            mark_unasked(&app2, &rest, "The scan was stopped before this photo was sent to the AI.", &settings);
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

#[cfg(test)]
mod tests {
    use super::*;
    use ember_core::{Analysis, Rect, Reading, Status};

    fn temp_root(name: &str) -> PathBuf {
        let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0);
        let d = std::env::temp_dir().join(format!("{name}-{}-{nanos}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    fn names(root: &Path, list: &[PathBuf]) -> Vec<String> {
        let mut v: Vec<String> =
            list.iter().map(|p| p.strip_prefix(root).unwrap().to_string_lossy().replace('\\', "/")).collect();
        v.sort();
        v
    }

    #[test]
    fn the_scan_skips_backups_copies_and_our_own_files_under_either_name_but_not_a_folder_with_the_text_in_its_path() {
        // the scan folder's own name has ".retrodate-" in it: it must still be read
        let root = temp_root(".retrodate-scan-test");
        for f in [
            "a.jpg",
            "sub/b.PNG",
            "out/c.jpg",
            "old_out/g.jpg",
            ".retrodate-backups/d.jpg",
            ".emberstamp-backups/d2.jpg",
            "e.jpg.retrodate-tmp",
            "f.jpg.emberstamp-tmp",
            "notes.txt",
        ] {
            let p = root.join(f);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(&p, b"x").unwrap();
        }
        // a folder of saved copies, marked by RetroDate - and one marked under the old name
        mark_output_folder(&root.join("out"));
        std::fs::write(root.join("old_out").join(OLD_OUTPUT_MARKER), b"x").unwrap();
        assert_eq!(names(&root, &list_images(&root, true)), vec!["a.jpg", "sub/b.PNG"]);
        assert_eq!(names(&root, &list_images(&root, false)), vec!["a.jpg"]);
        // choosing the output folder itself is allowed: only a folder ABOVE it skips it
        assert_eq!(names(&root.join("out"), &list_images(&root.join("out"), true)), vec!["c.jpg"]);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn the_ai_call_count_never_goes_past_the_limit() {
        let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0);
        let dir = std::env::temp_dir().join(format!("retrodate-scan-state-{}-{nanos}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let state = AppState::load(dir);
        assert!(take_ai_call(&state, 2) && take_ai_call(&state, 2));
        assert!(!take_ai_call(&state, 2) && !take_ai_call(&state, 2));
        assert_eq!(state.ai_calls.load(Ordering::SeqCst), 2, "requests that were never sent are not counted");
        state.ai_calls.store(0, Ordering::SeqCst);
        for _ in 0..5 {
            assert!(take_ai_call(&state, 0), "0 means no limit");
        }
        assert_eq!(state.ai_calls.load(Ordering::SeqCst), 5);
    }

    fn check_analysis(text: &str) -> Analysis {
        let best: Reading = serde_json::from_value(serde_json::json!({
            "text": text, "date": "1998-07-15", "order": "MDY", "alternatives": [], "confidence": 0.5, "strength": 0.5,
            "corner": "bottom-right", "stamp": { "x": 10, "y": 20, "w": 90, "h": 14 }, "rotation": 0
        }))
        .expect("a Reading");
        Analysis {
            width: 600,
            height: 400,
            print_rect: Rect::new(0, 0, 600, 400),
            windows: Vec::new(),
            best: Some(best.clone()),
            candidates: vec![best],
            status: Status::Check,
            elapsed_ms: 0,
        }
    }

    #[test]
    fn the_engines_reason_is_shown_only_for_the_reading_it_is_about() {
        let a = check_analysis("7 15 '98");
        let key = ember_core::diag::reading_key("7 15 '98", a.best.as_ref().unwrap().stamp);
        // the engine's own sentence, about this very reading
        let why = "the stamp finder saw no stamp on this photo".to_string();
        assert_eq!(why_for(&a, Some((why.clone(), key))).as_deref(), Some(why.as_str()));
        // about some other reading (a spot, the second-chance search or the brightened read took the best place): never the engine's
        let other = ember_core::diag::reading_key("6 4 '99", a.best.as_ref().unwrap().stamp);
        assert_eq!(why_for(&a, Some((why.clone(), other))).as_deref(), Some(EXTRA_SEARCH_WHY));
        // no reason from the plain search at all (the spot reader settled it alone)
        assert_eq!(why_for(&a, None).as_deref(), Some(EXTRA_SEARCH_WHY));
        // a photo that is not "check" needs none
        let mut ok = check_analysis("7 15 '98");
        ok.status = Status::Ok;
        assert!(why_for(&ok, None).is_none());
        // and a check with no reading has nothing to be about
        let mut empty = check_analysis("7 15 '98");
        empty.best = None;
        assert!(why_for(&empty, None).is_none());
    }
}
