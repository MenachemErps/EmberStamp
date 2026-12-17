use super::blocking;
use crate::services::ai::{self, orient};
use crate::services::settings_store::Settings;
use crate::services::{consensus, decide, logger, marks, preview, training, undo};
use crate::state::{AppState, DateSource, PhotoRecord, ReviewStatus, RotationSource};
use ember_core::{layout, read_marked_ex, upright_crop, view_enhance, Corner, Rect, SearchWindow, Status};
use rayon::prelude::*;
use serde::Serialize;
use std::path::Path;
use std::sync::atomic::{AtomicU32, AtomicUsize, Ordering};
use std::sync::Mutex;
use tauri::{AppHandle, Emitter, Manager};

/// Readings kept per photo. Each box you draw adds one; without a cap, marking the same photo over and
/// over made its record (sent to the window on every change) grow without end.
const MAX_CANDIDATES: usize = 8;

/// What a change meant for one photo says when that photo is not the one with that number any more (a folder was read
/// again in between).
const PHOTOS_REPLACED: &str = "The folder was read again, so that change was not applied. Look at the photo again and repeat it.";

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Preview {
    pub data_url: String,
    /// Size of the original scan (all boxes are in these pixels).
    pub width: u32,
    pub height: u32,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CropView {
    pub label: String,
    pub corner: Option<Corner>,
    pub rotation: u16,
    pub rect: Rect,
    pub data_url: String,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct StampViews {
    pub stamp: Option<CropView>,
    pub corners: Vec<CropView>,
}

fn corner_label(c: Corner) -> &'static str {
    match c {
        Corner::BottomRight => "Bottom right",
        Corner::BottomLeft => "Bottom left",
        Corner::TopLeft => "Top left",
        Corner::TopRight => "Top right",
        Corner::LeftBottom => "Left side, bottom",
        Corner::LeftTop => "Left side, top",
        Corner::RightTop => "Right side, top",
        Corner::RightBottom => "Right side, bottom",
        Corner::Custom => "Your box",
    }
}

/// You confirmed a date, or chose to leave the photo undated.
fn is_decided(s: ReviewStatus) -> bool {
    matches!(s, ReviewStatus::Confirmed | ReviewStatus::Skipped)
}

/// A reading has just finished. Should it leave the photo exactly as it is?
/// * A corner you clicked to look at (`explicit` = false) never changes a date you chose.
/// * A box you drew, or a brightened read you asked for (`explicit` = true), may re-read a photo you had already decided -
///   you asked for that - but never overrules a decision you made WHILE it was being read (`at_start` was not decided,
///   `now` is): the slow answer would otherwise turn your Enter back into "check".
fn keep_decision(explicit: bool, at_start: ReviewStatus, now: ReviewStatus) -> bool {
    is_decided(now) && (!explicit || !is_decided(at_start))
}

/// Change photo number `id` - but with `expected_path`, only if it is still that file. The window knows the photos by their
/// number, and reading a new folder replaces the whole list, so a change the window made a moment before (a date typed, a
/// turn) could otherwise land on whatever other photo has that number now. Without a path it is a plain
/// [`AppState::update_record`].
fn update_expecting<F: FnOnce(&mut PhotoRecord)>(state: &AppState, id: usize, expected_path: Option<&str>, f: F) -> Result<PhotoRecord, String> {
    match expected_path {
        Some(p) => state.update_record_if(id, p, f).map_err(|e| if e.starts_with("the photos were replaced") { PHOTOS_REPLACED.to_string() } else { e }),
        None => state.update_record(id, f),
    }
}

/// The whole scan, shrunk for the screen.
#[tauri::command]
pub async fn photo_preview(app: AppHandle, id: usize, max_side: Option<u32>) -> Result<Preview, String> {
    blocking(move || {
        let state = app.state::<AppState>();
        let img = state.image(id)?;
        let small = preview::fit(&img, max_side.unwrap_or(1600).clamp(400, 4000));
        Ok(Preview { data_url: preview::data_url(&small, 85)?, width: img.width(), height: img.height() })
    })
    .await
}

/// The stamp, enlarged and upright, plus the four corner windows.
#[tauri::command]
pub async fn stamp_views(app: AppHandle, id: usize) -> Result<StampViews, String> {
    blocking(move || {
        let state = app.state::<AppState>();
        let settings = state.settings();
        let rec = state.record(id)?;
        let img = state.image(id)?;
        let analysis = rec.analysis.clone();
        let windows = match &analysis {
            Some(a) => a.windows.clone(),
            None => layout::search_windows(layout::print_rect(&img), &settings.engine),
        };
        let stamp = match analysis.as_ref().and_then(|a| a.best.clone()) {
            Some(b) => {
                let short = b.stamp.w.min(b.stamp.h);
                let pad = (short as f32 * 0.9) as u32;
                let rect = Rect::new(
                    b.stamp.x.saturating_sub(pad),
                    b.stamp.y.saturating_sub(pad),
                    b.stamp.w + 2 * pad,
                    b.stamp.h + 2 * pad,
                )
                .clamp_to(img.width(), img.height());
                let crop = view_enhance(&upright_crop(&img, rect, b.rotation));
                let width = (crop.width() * 3).clamp(300, 900);
                Some(CropView {
                    label: "Stamp".into(),
                    corner: Some(b.corner),
                    rotation: b.rotation,
                    rect,
                    data_url: preview::data_url(&preview::to_width(&crop, width), 90)?,
                })
            }
            None => None,
        };
        let mut corners = Vec::new();
        for w in &windows {
            let crop = view_enhance(&upright_crop(&img, w.rect, w.rotation));
            corners.push(CropView {
                label: corner_label(w.corner).into(),
                corner: Some(w.corner),
                rotation: w.rotation,
                rect: w.rect,
                data_url: preview::data_url(&preview::to_width(&crop, 640), 85)?,
            });
        }
        Ok(StampViews { stamp, corners })
    })
    .await
}

/// You said the stamp is in `rect`, so search it hard: several sizes, looser thresholds. A stamp is
/// always printed facing outward from the nearest edge of the print, so that is the only way up it is
/// read (or `rotation`, when a window's turn is known) - never upside down or sideways. If that gives
/// no date and an AI key is set, the box - and only the box - goes to the AI, the same way up. Never
/// silent: no date means a clear error.
///
/// `user_box` is true for a box you drew (not one of the corner windows): it is written to the log and
/// kept in marks.jsonl as a true answer to "where is the stamp on this print?".
///
/// A photo whose date you chose (confirmed, or left undated) keeps it when only a corner is read; a box you drew
/// re-reads it on purpose. Either way, if you decide while the reading is still running, your decision wins (see
/// [`keep_decision`]), and the answer is only written if photo number `id` is still the same file.
fn apply_area_reading(
    app: &AppHandle,
    id: usize,
    rect: Rect,
    rotation: Option<u16>,
    user_box: bool,
) -> Result<PhotoRecord, String> {
    let state = app.state::<AppState>();
    let settings = state.settings();
    // The photo as it was when this started: its file, and whether you had already decided about it.
    let start = state.record(id)?;
    let img = state.image(id)?;
    // A drag can end outside the photo, or be a stray click: keep the box on the photo and refuse a sliver.
    let rect = rect.clamp_to(img.width(), img.height());
    if rect.w < 4 || rect.h < 4 {
        return Err("That box is too small - drag a box around the whole date.".to_string());
    }
    let print = layout::print_rect(&img);
    // The way the stamp is printed: facing outward from the nearest edge of the print.
    let turn = rotation.unwrap_or_else(|| ember_core::outward_rotation(print, rect));
    let started = std::time::Instant::now();
    // `enhanced` is the brightened variant's name when the optional brightened read (off by default)
    // found the date in this box; such a date always waits for a check.
    let (reading, enhanced) = read_marked_ex(&img, rect, rotation, &settings.engine);
    // The engine leaves notes on this worker thread, and worker threads are reused, so they must be taken
    // every time (they used to pile up for as long as the app ran). With the log on, they are written.
    let notes = ember_core::diag::take();
    if logger::enabled(1) && !notes.is_empty() {
        logger::write(1, &notes.join("\n"));
    }
    if user_box {
        // recorded against the photo this started on, not whatever has that number by now
        marks::record_mark(&state.config_dir, &start, print, rect, turn, reading.as_ref());
    }
    logger::note(1, || {
        format!(
            "{} on photo #{id}: box {} turn {turn} -> read {:?} = {} (confidence {:.2}) in {} ms",
            if user_box { "mark" } else { "corner" },
            ember_core::diag::rect_text(rect),
            reading.as_ref().map(|r| r.text.as_str()).unwrap_or(""),
            reading.as_ref().and_then(|r| r.date.as_deref()).unwrap_or("no date"),
            reading.as_ref().map(|r| r.confidence).unwrap_or(0.0),
            started.elapsed().as_millis()
        )
    });
    let stamp_date = reading.as_ref().and_then(|r| r.date.clone());
    let ai_reading = if stamp_date.is_none() && settings.ai.key().is_some() {
        let windows: Vec<SearchWindow> = vec![SearchWindow { corner: Corner::Custom, rect, rotation: turn }];
        Some(ai::read_stamp(&img, &windows, &settings.ai, &settings.engine))
    } else {
        None
    };
    if let Some(ar) = &ai_reading {
        logger::note(1, || {
            format!(
                "  the reader found no date in that box, so the AI was asked about it -> {:?} {}{}",
                ar.text,
                ar.date.as_deref().unwrap_or("no date"),
                ar.error.as_ref().map(|e| format!(" (error: {e})")).unwrap_or_default()
            )
        });
    }
    let ai_date = ai_reading.as_ref().and_then(|r| r.date.clone());
    let was_confirmed = start.status == ReviewStatus::Confirmed;
    let mut kept_yours = false;
    let rec = state.update_record_if(id, &start.path, |r| {
        if keep_decision(user_box, start.status, r.status) {
            kept_yours = true;
            return;
        }
        if let Some(reading) = &reading {
            if let Some(a) = r.analysis.as_mut() {
                a.candidates.insert(0, reading.clone());
                a.candidates.truncate(MAX_CANDIDATES);
                if reading.date.is_some() || ai_date.is_none() {
                    a.best = Some(reading.clone());
                }
                if reading.date.is_some() {
                    a.status = Status::Check;
                }
            }
        }
        if let Some(ar) = &ai_reading {
            r.ai = Some(ar.clone());
        }
        if let Some(d) = &stamp_date {
            r.date = Some(d.clone());
            r.source = DateSource::Stamp;
            r.status = ReviewStatus::Check;
            r.enhanced = enhanced.clone();
            // A new reading of a box you drew: nothing about the old one (neighbour help, a swap) applies.
            r.hinted = false;
            r.swapped = false;
            r.note = None;
            // A photo that failed to open earlier but could be read now is not an error any more.
            r.error = None;
        } else if let Some(d) = &ai_date {
            r.date = Some(d.clone());
            r.source = DateSource::Ai;
            r.status = ReviewStatus::Check;
            r.enhanced = None;
            r.hinted = false;
            r.swapped = false;
            r.note = None;
            r.error = None;
        }
    })?;
    if kept_yours {
        if let Some(d) = stamp_date.as_ref().or(ai_date.as_ref()) {
            return Err(format!("That read {d}, but the date you chose for this photo was left as it is."));
        }
    }
    // A new reading takes the photo out of "confirmed", so the training crop saved when it was
    // confirmed no longer matches it: take it out again (it is saved afresh when you confirm).
    if was_confirmed && rec.status != ReviewStatus::Confirmed {
        training::on_date_set(app, &rec);
    }
    if stamp_date.is_some() || ai_date.is_some() {
        consensus::refresh(app);
        return state.record(id);
    }
    let seen = reading.map(|r| r.text).unwrap_or_default();
    let mut msg = if seen.trim().is_empty() {
        "No stamp-coloured digits found in your box - try a slightly bigger box around the whole date.".to_string()
    } else {
        format!("Saw \"{seen}\" in your box but not a full date - drag a box around just the date, or type it.")
    };
    match &ai_reading {
        Some(ar) => {
            if let Some(e) = &ar.error {
                msg.push_str(&format!(" (AI: {e})"));
            } else if let Some(t) = &ar.text {
                msg.push_str(&format!(" The AI read \"{t}\"."));
            }
        }
        None => msg.push_str(" With an AI key in Settings, a box the reader can't finish goes to the AI (just the box)."),
    }
    Err(msg)
}

/// Read a box you drew on the photo (full-scan pixels). Without a rotation it is read facing outward
/// from the nearest edge of the print, the way a stamp is printed.
#[tauri::command]
pub async fn read_area(app: AppHandle, id: usize, rect: Rect, rotation: Option<u16>) -> Result<PhotoRecord, String> {
    blocking(move || apply_area_reading(&app, id, rect, rotation, true)).await
}

/// Read one of the search windows on its own (when the reader picked the wrong corner). On a photo whose date you
/// already chose, this only tells you what the corner says: your date is not touched.
#[tauri::command]
pub async fn read_corner(app: AppHandle, id: usize, index: usize) -> Result<PhotoRecord, String> {
    blocking(move || {
        let state = app.state::<AppState>();
        let rec = state.record(id)?;
        // The same windows Review shows: the reader's, or - for a photo not read yet - the layout's.
        let win = match rec.analysis.as_ref() {
            Some(a) => a.windows.get(index).copied(),
            None => {
                let img = state.image(id)?;
                layout::search_windows(layout::print_rect(&img), &state.settings().engine).get(index).copied()
            }
        }
        .ok_or("that corner is not available")?;
        apply_area_reading(&app, id, win.rect, Some(win.rotation), false)
    })
    .await
}

/// Read a brightened copy of the stamp box now - an explicit action, so it works whatever the "brightened
/// read" setting says. The box is the one you give (the one you last marked), else the photo's current
/// best stamp box. A date it finds waits for you to check, like any other (never accepted on its own).
///
/// Because you are waiting for this one answer, it tries the whole "lab" of brightened copies (black and white, colour
/// masks, hue, local contrast, hard masks, other margins - see `ember_core::enhance::read_box_thorough`) for up to a few
/// seconds, not just the four copies a scan uses. The date most copies agree on wins, and how many agreed is kept with it.
#[tauri::command]
pub async fn read_enhanced(app: AppHandle, id: usize, rect: Option<Rect>) -> Result<PhotoRecord, String> {
    blocking(move || {
        let state = app.state::<AppState>();
        let settings = state.settings();
        let rec = state.record(id)?;
        let img = state.image(id)?;
        let (stamp, turn) = match rect {
            Some(r) => {
                let r = r.clamp_to(img.width(), img.height());
                (r, ember_core::outward_rotation(layout::print_rect(&img), r))
            }
            None => {
                let b = rec
                    .analysis
                    .as_ref()
                    .and_then(|a| a.best.as_ref())
                    .ok_or("Mark the stamp first (M), then try the brightened read.")?;
                (b.stamp, b.rotation)
            }
        };
        let lab = ember_core::enhance::read_box_thorough(&img, stamp, turn, &settings.engine);
        let notes = ember_core::diag::take();
        if logger::enabled(1) && !notes.is_empty() {
            logger::write(1, &notes.join("\n"));
        }
        let Some((reading, variant)) = lab.found.clone() else {
            logger::note(1, || format!("brightened read on photo #{id}: no valid date in box {} ({} copies tried)", ember_core::diag::rect_text(stamp), lab.tried));
            let mut msg = if lab.tried == 0 {
                "No brightened copy could be made of that box (it is too small, flat, or the trained reader is not available).".to_string()
            } else {
                format!("Tried {} different brightened copies of that box and none gave a valid date.", lab.tried)
            };
            if !lab.closest.is_empty() {
                let seen: Vec<String> =
                    lab.closest.iter().map(|(name, text, conf)| format!("\"{text}\" ({:.0}% sure, {name})", conf * 100.0)).collect();
                msg.push_str(&format!(" The closest the reader got: {}.", seen.join("; ")));
            }
            msg.push_str(" Try marking the stamp more tightly (M), or type the date.");
            return Err(msg);
        };
        let how = format!("{variant}; {} of {} copies agree", lab.agree, lab.tried);
        logger::note(1, || {
            format!(
                "brightened read on photo #{id} (asked for): {how} {:?} -> {} (confidence {:.2}); it waits for you to check",
                reading.text,
                reading.date.as_deref().unwrap_or("no date"),
                reading.confidence
            )
        });
        let was_confirmed = rec.status == ReviewStatus::Confirmed;
        let mut kept_yours = false;
        let updated = state.update_record_if(id, &rec.path, |r| {
            if keep_decision(true, rec.status, r.status) {
                kept_yours = true;
                return;
            }
            if let Some(a) = r.analysis.as_mut() {
                a.candidates.insert(0, reading.clone());
                a.candidates.truncate(MAX_CANDIDATES);
                a.best = Some(reading.clone());
                a.status = Status::Check;
            }
            r.date = reading.date.clone();
            r.source = DateSource::Stamp;
            r.status = ReviewStatus::Check;
            r.enhanced = Some(how.clone());
            r.hinted = false;
            r.swapped = false;
            r.note = None;
            r.error = None;
        })?;
        if kept_yours {
            return Err(format!(
                "The brightened copy read {}, but you decided about this photo while it was being read, so your choice was kept.",
                reading.date.as_deref().unwrap_or("a date")
            ));
        }
        // The photo is no longer "confirmed", so the crop saved when it was confirmed is taken out again.
        if was_confirmed {
            training::on_date_set(&app, &updated);
        }
        consensus::refresh(&app);
        state.record(id)
    })
    .await
}

/// Ask the AI helper about this photo now (whatever the AI mode). It sees the stamp close-up(s)
/// the reader found - what you see in Review - and then the corner strips.
#[tauri::command]
pub async fn ai_read(app: AppHandle, id: usize) -> Result<PhotoRecord, String> {
    blocking(move || {
        let state = app.state::<AppState>();
        let settings = state.settings();
        let img = state.image(id)?;
        let rec = state.record(id)?;
        let fallback = layout::search_windows(layout::print_rect(&img), &settings.engine);
        let reading = ai::read_photo(&img, rec.analysis.as_ref(), &fallback, &settings.ai, &settings.engine);
        logger::note(1, || {
            format!(
                "Ask AI on photo #{id}: text {:?}, date {}, error {:?}",
                reading.text,
                reading.date.as_deref().unwrap_or("none"),
                reading.error
            )
        });
        if let Some(e) = reading.error.clone() {
            state.update_record_if(id, &rec.path, move |r| r.ai = Some(reading))?;
            return Err(e);
        }
        state.update_record_if(id, &rec.path, |r| {
            r.ai = Some(reading);
            // A date you typed or confirmed, or a photo you left undated on purpose, is your decision:
            // the AI's reading is kept beside it (Review offers it) but does not change it. This is checked now,
            // after the (slow) answer came back, so an Enter pressed meanwhile counts.
            if is_decided(r.status) {
                return;
            }
            r.status = ReviewStatus::Pending;
            decide::apply(r, &settings);
        })?;
        consensus::refresh(&app);
        state.record(id)
    })
    .await
}

fn valid_date(d: &str) -> bool {
    chrono::NaiveDate::parse_from_str(d, "%Y-%m-%d").is_ok()
}

/// Tell the window a decision was just made, so it can offer "Undo" for it (see `services/undo.rs`). Best effort.
/// Only call this for a decision that was REMEMBERED (`undo::record` said so): Undo takes back the most recent remembered
/// decision, so announcing one that was not remembered would offer to undo some other photo's.
fn announce(app: &AppHandle, text: String) {
    let _ = app.emit("decision-made", &DecisionNotice { text, remaining: undo::remaining() });
}

/// What the window is told after a decision that can be undone.
#[derive(Serialize, Clone)]
#[serde(rename_all = "camelCase")]
pub struct DecisionNotice {
    /// For example "Confirmed IMG_0042.jpg: 1998-07-15".
    pub text: String,
    /// How many decisions can be undone now.
    pub remaining: usize,
}

/// Type a date (or clear it to leave the photo undated). Saving the training crop, the marks file and the
/// neighbours' notes take a moment, so it runs off the window's own thread. `expected_path` is the file of the photo the
/// window means: if photo number `id` is another file by now (a folder was read again), nothing is changed.
#[tauri::command]
pub async fn set_date(app: AppHandle, id: usize, date: Option<String>, expected_path: Option<String>) -> Result<PhotoRecord, String> {
    blocking(move || set_date_now(&app, id, date, expected_path.as_deref())).await
}

fn set_date_now(app: &AppHandle, id: usize, date: Option<String>, expected_path: Option<&str>) -> Result<PhotoRecord, String> {
    let state = app.state::<AppState>();
    let date = date.map(|d| d.trim().to_string()).filter(|d| !d.is_empty());
    if let Some(d) = &date {
        if !valid_date(d) {
            return Err(format!("{d} is not a date (use YYYY-MM-DD)"));
        }
    }
    // How the photo stands now, so Undo can put it back.
    let mut before: Option<undo::Snapshot> = None;
    let rec = update_expecting(&state, id, expected_path, |r| {
        before = Some(undo::snapshot(r));
        match date {
            Some(d) => {
                if r.date.as_deref() != Some(d.as_str()) {
                    r.source = DateSource::Manual;
                }
                r.date = Some(d);
                r.status = ReviewStatus::Confirmed;
            }
            None => {
                r.date = None;
                r.source = DateSource::None;
                r.status = ReviewStatus::Skipped;
            }
        }
        r.suggested = None;
        r.swapped = false;
        r.note = None;
    })?;
    marks::record_date(&state.config_dir, &rec);
    training::on_date_set(app, &rec);
    logger::note(1, || {
        format!("date on photo #{id} set to {} (status {:?}, source {:?})", rec.date.as_deref().unwrap_or("none"), rec.status, rec.source)
    });
    if let Some(b) = before {
        if undo::record(undo::new_group(), b, &rec) {
            announce(
                app,
                match rec.date.as_deref() {
                    Some(d) => format!("Confirmed {}: {d}", rec.name),
                    None => format!("{}: left without a date", rec.name),
                },
            );
        }
    }
    // Its neighbours' support and suggestions depend on this date now.
    consensus::refresh(app);
    state.record(id)
}

/// Confirm one photo's date as it stands. Used by [`confirm`] and by [`confirm_agreeing`]. With `expected_path`, it
/// only confirms if photo number `id` is still that file (a list of photos made earlier may be out of date). `group`
/// ties the decision to the action that made it, for Undo (one "confirm all that agree" is one group).
///
/// Returns the photo and whether the decision was REMEMBERED for Undo: confirming a photo that was already confirmed as
/// it stands changes nothing, so nothing is remembered (and nothing may be announced).
fn confirm_one(app: &AppHandle, id: usize, expected_path: Option<&str>, group: u64) -> Result<(PhotoRecord, bool), String> {
    let state = app.state::<AppState>();
    let rec = state.record(id)?;
    if let Some(p) = expected_path {
        if rec.path != p {
            return Err(PHOTOS_REPLACED.into());
        }
    }
    if rec.date.is_none() {
        return Err("there is no date to confirm - type one first".into());
    }
    let mut before: Option<undo::Snapshot> = None;
    let confirmed = state.update_record_if(id, &rec.path, |r| {
        before = Some(undo::snapshot(r));
        r.status = ReviewStatus::Confirmed;
        r.suggested = None;
    })?;
    let remembered = match before {
        Some(b) => undo::record(group, b, &confirmed),
        None => false,
    };
    marks::record_date(&state.config_dir, &confirmed);
    training::on_date_set(app, &confirmed);
    logger::note(1, || format!("date on photo #{id} confirmed as {} (source {:?})", confirmed.date.as_deref().unwrap_or("none"), confirmed.source));
    Ok((confirmed, remembered))
}

/// Accept the date as shown (off the window's own thread, like [`set_date`]). `expected_path` is the file of the photo the
/// window means: if photo number `id` is another file by now, nothing is confirmed.
#[tauri::command]
pub async fn confirm(app: AppHandle, id: usize, expected_path: Option<String>) -> Result<PhotoRecord, String> {
    blocking(move || {
        let (done, remembered) = confirm_one(&app, id, expected_path.as_deref(), undo::new_group())?;
        if remembered {
            announce(&app, format!("Confirmed {}: {}", done.name, done.date.as_deref().unwrap_or("")));
        }
        consensus::refresh(&app);
        app.state::<AppState>().record(id)
    })
    .await
}

/// Confirm every photo whose date neighbouring photos back up (see `consensus::eligible_to_confirm`):
/// two or more neighbours say the same date, and the photo's own stamp reading was fairly sure. Returns how
/// many were confirmed. Only ever on your say-so: nothing calls this by itself. All of them are one decision for Undo.
#[tauri::command]
pub async fn confirm_agreeing(app: AppHandle) -> Result<usize, String> {
    blocking(move || {
        let state = app.state::<AppState>();
        if state.scanning.load(Ordering::SeqCst) {
            return Err("wait for the folder to finish reading first".into());
        }
        // Each photo is remembered with its file, so one that is not the same photo any more is left alone.
        let picked: Vec<(usize, String)> = state
            .records
            .lock()
            .map_err(|_| "busy".to_string())?
            .iter()
            .filter(|r| consensus::eligible_to_confirm(r))
            .map(|r| (r.id, r.path.clone()))
            .collect();
        let group = undo::new_group();
        let mut n = 0;
        let mut remembered = 0;
        for (id, path) in picked {
            if let Ok((_, kept)) = confirm_one(&app, id, Some(path.as_str()), group) {
                n += 1;
                if kept {
                    remembered += 1;
                }
            }
        }
        if remembered > 0 {
            announce(&app, format!("Confirmed {remembered} photo{} whose date neighbouring photos back up", if remembered == 1 { "" } else { "s" }));
        }
        consensus::refresh(&app);
        Ok(n)
    })
    .await
}

/// What an undo did, for the window.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct UndoDone {
    /// The photos as they are now (the one decision, or all of a "confirm all that agree").
    pub records: Vec<PhotoRecord>,
    /// A sentence saying what is back the way it was.
    pub message: String,
    /// How many decisions can still be undone.
    pub remaining: usize,
}

/// Take back the most recent decision: a confirm, a typed date, "no date", or one "confirm all that agree". The photo goes
/// back to how it was before (see `services/undo.rs`). It never overwrites what you did to the photo after that.
#[tauri::command]
pub async fn undo_decision(app: AppHandle) -> Result<UndoDone, String> {
    blocking(move || undo_now(&app)).await
}

fn undo_now(app: &AppHandle) -> Result<UndoDone, String> {
    let state = app.state::<AppState>();
    let group = undo::take_group();
    if group.is_empty() {
        return Err("There is nothing to undo.".to_string());
    }
    let mut restored: Vec<PhotoRecord> = Vec::new();
    for e in &group {
        let mut applied = false;
        // Only while photo number `id` is still that file; and only if it is still as the decision left it.
        let put_back = state.update_record_if(e.id, &e.path, |r| {
            applied = undo::restore(r, e);
        });
        let Ok(rec) = put_back else { continue };
        if !applied {
            continue;
        }
        // The photo is no longer (or is again) what it was: the stamp picture kept for teaching follows, exactly as it does
        // when a new reading takes a photo out of "confirmed". The marks file is only ever added to, so a date that is
        // confirmed again is recorded again and the latest line wins.
        training::on_date_set(app, &rec);
        if rec.status == ReviewStatus::Confirmed {
            marks::record_date(&state.config_dir, &rec);
        }
        logger::note(1, || {
            format!("undo on photo #{}: back to {}", rec.id, undo::what_it_is(rec.status, rec.date.as_deref()))
        });
        restored.push(rec);
    }
    if restored.is_empty() {
        return Err("That cannot be undone any more: the photo was changed again since, or the folder was read again.".to_string());
    }
    consensus::refresh(app);
    let records: Vec<PhotoRecord> = restored.iter().filter_map(|r| state.record(r.id).ok()).collect();
    let skipped = group.len() - restored.len();
    let mut message = if restored.len() == 1 {
        let r = &restored[0];
        format!("Undone: {} is back to {}.", r.name, undo::what_it_is(r.status, r.date.as_deref()))
    } else {
        format!("Undone: {} photos are back to how they were.", restored.len())
    };
    if skipped > 0 {
        message.push_str(&format!(" ({skipped} could not be put back because {} changed since.)", if skipped == 1 { "it" } else { "they" }));
    }
    Ok(UndoDone { records, message, remaining: undo::remaining() })
}

/// Read the photos the reader was unsure of again, with their confident neighbours' dates as hints
/// (after you have confirmed more, there are more neighbours to go by). Returns how many were improved;
/// each stays "check".
#[tauri::command]
pub async fn reread_with_neighbors(app: AppHandle) -> Result<usize, String> {
    blocking(move || {
        let state = app.state::<AppState>();
        if state.scanning.load(Ordering::SeqCst) {
            return Err("wait for the folder to finish reading first".into());
        }
        if !state.settings().neighbors {
            return Err("Switch on \"Use neighbouring photos\" in Settings first.".into());
        }
        state.cancel.store(false, Ordering::SeqCst);
        let n = consensus::second_pass(&app);
        consensus::annotate_now(&app);
        Ok(n)
    })
    .await
}

/// Turn the photo (clockwise degrees to view it upright; saved as EXIF orientation). A turn you make yourself is kept by
/// the scan and by "Auto-rotate all"; "Auto-rotate" on this one photo (O) is a request about it, so it may replace it.
/// `expected_path` is the file of the photo the window means: if photo number `id` is another file by now (a folder was read
/// again), nothing is changed.
#[tauri::command]
pub fn set_rotation(app: AppHandle, id: usize, rotation: i32, expected_path: Option<String>) -> Result<PhotoRecord, String> {
    let state = app.state::<AppState>();
    update_expecting(&state, id, expected_path.as_deref(), |r| {
        r.rotation = ember_core::norm_rotation(rotation);
        r.rotation_by = RotationSource::Manual;
    })
}

/// Auto-rotate may ask the AI (which sees a small copy of the whole photo) only when a key is set AND
/// "let auto-rotate send whole photos to the AI" is on. Without the AI there is no auto-rotate at all: the date stamp
/// cannot tell which way up a photo is (see `ai/orient.rs`).
fn rotate_ai_allowed(settings: &Settings) -> bool {
    settings.ai.rotate_with_ai && settings.ai.key().is_some()
}

/// Work out which way up this photo goes, by asking the AI to look at the picture. Only a SURE answer turns the photo; with no
/// AI available, or an unsure one, the photo is left exactly as it is and the error says why. A turn you make yourself WHILE
/// this is being worked out is kept. A turn you made BEFORE is replaced by a sure answer: you asked about this one photo, and
/// (unlike "Auto-rotate all", which skips such photos) pressing it here is the request. R turns it back.
#[tauri::command]
pub async fn auto_rotate(app: AppHandle, id: usize, use_ai: Option<bool>) -> Result<PhotoRecord, String> {
    blocking(move || {
        let state = app.state::<AppState>();
        let settings = state.settings();
        let rec = state.record(id)?;
        let img = state.image(id)?;
        let use_ai = use_ai.unwrap_or_else(|| rotate_ai_allowed(&settings));
        if !use_ai {
            return Err(orient::NEEDS_AI.to_string());
        }
        let Some(turn) = orient::decide(&img, &settings.ai)? else {
            logger::note(1, || format!("auto-rotate photo #{id}: the AI was not sure, left as it is"));
            return Err(orient::UNSURE.to_string());
        };
        logger::note(1, || format!("auto-rotate photo #{id}: the AI says turn {turn} (it was {})", rec.rotation));
        state.update_record_if(id, &rec.path, |r| {
            if r.rotation_by == RotationSource::Manual && rec.rotation_by != RotationSource::Manual {
                return;
            }
            r.rotation = turn;
            r.rotation_by = RotationSource::Ai;
        })
    })
    .await
}

/// What "auto-rotate all" did, so the window can say it truthfully. The date stamp plays no part: only the AI turns a photo.
#[derive(Serialize, Default, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct RotateSummary {
    /// Photos whose turn changed.
    pub changed: usize,
    /// Photos the AI was sure about that were already the right way up.
    pub already_right: usize,
    /// Photos the AI was not sure about: left as they were.
    pub unsure: usize,
    /// Photos the AI could not be asked about, or answered nonsense for: left as they were.
    pub ai_failed: usize,
    /// Photos not asked because the AI call limit for this run was reached: left as they were.
    pub not_asked: usize,
    /// The first thing that went wrong with the AI, if anything did (so a missing key or a rate limit is visible).
    pub first_error: Option<String>,
}

/// Auto-rotate every photo you have not turned yourself, by asking the AI to look at each one. Each turned photo is also sent
/// as a `scan-item` event. AI calls stop at the AI call limit (the rest are left as they were). Each answer is only written to
/// the photo it was worked out for, even if a new folder was read in the meantime. Without the AI it does nothing and says why.
#[tauri::command]
pub async fn auto_rotate_all(app: AppHandle, use_ai: Option<bool>) -> Result<RotateSummary, String> {
    blocking(move || {
        let state = app.state::<AppState>();
        if state.scanning.load(Ordering::SeqCst) {
            return Err("wait for the scan to finish".into());
        }
        let settings = state.settings();
        let use_ai = use_ai.unwrap_or_else(|| rotate_ai_allowed(&settings));
        if !use_ai {
            return Err(orient::NEEDS_AI.to_string());
        }
        let ids: Vec<usize> = state
            .records
            .lock()
            .map_err(|_| "busy".to_string())?
            .iter()
            .filter(|r| r.rotation_by != RotationSource::Manual && r.error.is_none())
            .map(|r| r.id)
            .collect();
        let limit = settings.ai.max_calls;
        let calls = AtomicU32::new(0);
        let changed = AtomicUsize::new(0);
        let already_right = AtomicUsize::new(0);
        let unsure = AtomicUsize::new(0);
        let ai_failed = AtomicUsize::new(0);
        let not_asked = AtomicUsize::new(0);
        let first_error: Mutex<Option<String>> = Mutex::new(None);
        let note_error = |e: String| {
            let mut g = first_error.lock().unwrap_or_else(|p| p.into_inner());
            if g.is_none() {
                *g = Some(e.chars().take(200).collect());
            }
        };
        let pool = rayon::ThreadPoolBuilder::new().num_threads(4).build().map_err(|e| e.to_string())?;
        pool.install(|| {
            ids.par_iter().for_each(|&id| {
                let Ok(rec) = state.record(id) else { return };
                if !(limit == 0 || calls.fetch_add(1, Ordering::SeqCst) < limit) {
                    not_asked.fetch_add(1, Ordering::SeqCst);
                    return;
                }
                let img = match ember_core::load_rgb(Path::new(&rec.path)) {
                    Ok(i) => i,
                    Err(e) => {
                        ai_failed.fetch_add(1, Ordering::SeqCst);
                        note_error(format!("could not open {}: {e}", rec.name));
                        return;
                    }
                };
                match orient::decide(&img, &settings.ai) {
                    Err(e) => {
                        logger::write(1, &format!("auto-rotate photo #{id}: the AI could not answer ({e}); left as it is"));
                        ai_failed.fetch_add(1, Ordering::SeqCst);
                        note_error(e);
                    }
                    Ok(None) => {
                        unsure.fetch_add(1, Ordering::SeqCst);
                    }
                    Ok(Some(turn)) => {
                        let turned = turn != rec.rotation;
                        if turned {
                            changed.fetch_add(1, Ordering::SeqCst);
                        } else {
                            already_right.fetch_add(1, Ordering::SeqCst);
                        }
                        let updated = state.update_record_if(id, &rec.path, |r| {
                            if r.rotation_by != RotationSource::Manual {
                                r.rotation = turn;
                                r.rotation_by = RotationSource::Ai;
                            }
                        });
                        if turned {
                            if let Ok(rec) = updated {
                                let _ = app.emit("scan-item", &rec);
                            }
                        }
                    }
                }
            })
        });
        let summary = RotateSummary {
            changed: changed.load(Ordering::SeqCst),
            already_right: already_right.load(Ordering::SeqCst),
            unsure: unsure.load(Ordering::SeqCst),
            ai_failed: ai_failed.load(Ordering::SeqCst),
            not_asked: not_asked.load(Ordering::SeqCst),
            first_error: first_error.into_inner().unwrap_or_else(|p| p.into_inner()),
        };
        logger::write(1, &format!("auto-rotate all: {summary:?}"));
        Ok(summary)
    })
    .await
}

#[cfg(test)]
mod tests {
    use super::*;
    use ReviewStatus::*;

    #[test]
    fn a_corner_you_click_never_changes_a_date_you_chose() {
        for chosen in [Confirmed, Skipped] {
            assert!(keep_decision(false, chosen, chosen), "{chosen:?}");
        }
        for open in [Pending, Ok, Check, NoStamp, Error] {
            assert!(!keep_decision(false, open, open), "{open:?} may be re-read");
        }
    }

    #[test]
    fn a_box_you_drew_may_re_read_a_chosen_date_but_not_overrule_your_enter_while_it_ran() {
        // asked on purpose, on a photo already confirmed: it re-reads
        assert!(!keep_decision(true, Confirmed, Confirmed));
        assert!(!keep_decision(true, Skipped, Skipped));
        // the photo was open when the read started and you confirmed while it ran: your decision stays
        assert!(keep_decision(true, Check, Confirmed));
        assert!(keep_decision(true, NoStamp, Skipped));
        // nothing decided at either end: it applies
        assert!(!keep_decision(true, Check, Check));
        // the slow answer for a corner is dropped the same way
        assert!(keep_decision(false, Check, Confirmed));
    }

    /// The window knows photos by number; a folder read again replaces the list. A change made for photo 0 must not land on the
    /// other photo that has number 0 afterwards.
    #[test]
    fn a_change_meant_for_one_photo_does_not_land_on_another_after_the_folder_is_read_again() {
        let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0);
        let dir = std::env::temp_dir().join(format!("retrodate-review-{}-{nanos}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let st = AppState::load(dir);
        *st.records.lock().unwrap() = vec![PhotoRecord::new(0, std::path::PathBuf::from("a.jpg"))];
        // the photo the window shows is still number 0: the change is made
        let r = update_expecting(&st, 0, Some("a.jpg"), |r| r.rotation = 90).unwrap();
        assert_eq!(r.rotation, 90);
        // a folder was read again: number 0 is another photo now
        *st.records.lock().unwrap() = vec![PhotoRecord::new(0, std::path::PathBuf::from("b.jpg"))];
        let late = update_expecting(&st, 0, Some("a.jpg"), |r| r.rotation = 180);
        assert_eq!(late.unwrap_err(), PHOTOS_REPLACED);
        assert_eq!(st.record(0).unwrap().rotation, 0, "the new photo was left alone");
        // a number that is not there says so
        assert!(update_expecting(&st, 5, Some("a.jpg"), |_| {}).is_err());
        // with no path given it is the plain change, as before
        let r = update_expecting(&st, 0, None, |r| r.rotation = 270).unwrap();
        assert_eq!(r.rotation, 270);
    }
}
