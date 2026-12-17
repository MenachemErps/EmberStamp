//! Teaching data with pictures. When you confirm a date (or type one), the stamp is cut out of that
//! photo and saved, with the date written the way the stamp prints it, to a folder you choose - in the
//! `labels.csv` layout `tools/stampnet/train_stamps.py` reads (`--real <folder>`).
//!
//! Where the stamp was on the photo is written too, to `boxes.csv` in the same folder (see
//! `ember_core::learn::boxes`): that is what the stamp *finder* learns from, since a crop alone does not say
//! where on the photo it was cut.
//!
//! Off until you switch it on (Settings > Teach the reader). It runs in the background and never gets in
//! your way: if a crop cannot be saved it is logged and reported, and your date is kept either way.
//! Your scans are only read. In the chosen folder only `labels.csv`, `boxes.csv` and the `crops` folder are
//! written; any other rows already in `labels.csv` (your older hand-made crops) are left exactly as they are.
//!
//! A label is only trusted when it is safe to:
//! * the reader read this stamp as the date you confirmed -> its own reading is the label (`how=read`);
//! * the same, in a box you drew yourself -> the label is the same, but `how=marked`: the reader in the app
//!   gives those the most weight, because you pointed at the stamp yourself;
//! * the same, but the box it cut is far taller or shorter than a row of digits, so the crop is probably
//!   loose -> the reading with a `?` in front (`how=loose`);
//! * the reading came from a brightened copy of the box (the optional brightened read) and the date you
//!   confirmed is the one it read -> the reading is the label (`how=enhanced`). The crop is still cut from
//!   the ORIGINAL pixels: brightened pictures are never saved as training data;
//! * a box you drew, but the reader misread it (you confirmed a different date): the picture IS the stamp, so your
//!   date is right. When the reader's own text has the same shape as a stamp (three groups, the year's apostrophe where
//!   the stamp's order puts it) your date is written the way that stamp prints it and trusted (`how=marked`); when it does
//!   not, the app is only guessing the layout, so the label gets a `?` and waits for a look;
//! * otherwise (you typed a different date) the reader may have cut the wrong place, so the label is
//!   the date in the stamp's order with a `?` in front (`how=check`).
//!   Rows with a `?` are left out of training until you look at them (Settings > Teach the reader > Look at them): you
//!   see the picture, fix the text if you like, and press *Looks right* (it then counts as `how=checked`), or *Wrong spot*
//!   to delete it. `train_stamps.py` also leaves `?` rows out until you delete the `?` yourself.
//!
//! `boxes.csv` is kept for the stamp finder, and what it holds is decided a little differently from the reader's labels,
//! because the finder only needs to know WHERE the stamp is, not what it says:
//! * a stamp the app found and read to the date you confirmed keeps its own kind (`read`, `enhanced`);
//! * a box you drew (Review > Mark the stamp, recorded in `marks.jsonl`) is a true answer even when the reader got
//!   the date wrong and you had to type it - that is the finder's best lesson - so it is `marked` whatever the date;
//! * the engine gives boxes the finder located the same corner as boxes you draw, so that is not how they are told
//!   apart: `marks.jsonl` is. A box the finder found is never called `marked`.
//! The finder's trainer uses only `marked`, `read` and `enhanced` boxes.

use crate::services::{logger, marks};
use crate::state::{AppState, PhotoRecord, ReviewStatus};
use base64::{engine::general_purpose::STANDARD, Engine as _};
use chrono::Datelike;
use ember_core::learn::boxes;
use ember_core::{upright_crop, EngineOptions, Reading, Rect};
use image::{ImageFormat, RgbImage};
use serde::Serialize;
use std::collections::HashMap;
use std::path::Path;
use std::sync::{Arc, Mutex};
use tauri::{AppHandle, Emitter, Manager};

const CSV: &str = "labels.csv";
const CROPS: &str = "crops";
const HEADER: [&str; 5] = ["image", "text", "photo", "date", "how"];

/// One writer at a time: several confirms can be saving at once, and they share one labels.csv.
static WRITE: Mutex<()> = Mutex::new(());
/// One photo's save at a time, in the order they run. Each re-reads the photo as it is by then, so a
/// quick second change (a corrected date) can never be overwritten by the first save finishing last.
static TASK: Mutex<()> = Mutex::new(());

/// What is in the training folder now.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TrainingInfo {
    pub enabled: bool,
    pub folder: Option<String>,
    /// Rows in labels.csv (yours and the app's).
    pub rows: usize,
    /// Rows whose label has a `?` (left out of training until you look).
    pub unsure: usize,
}

/// What "Save all confirmed now" did.
#[derive(Debug, Clone, Serialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct SaveAllResult {
    pub saved: usize,
    pub unsure: usize,
    pub without_stamp: usize,
    pub failed: usize,
    pub message: String,
}

enum Saved {
    Sure,
    Unsure,
    NoStamp,
}

/// A box you drew round the stamp of one photo, as Review recorded it in `marks.jsonl`.
struct Mark {
    /// What you drew, in scan pixels.
    drawn: Rect,
    /// The stamp row the app found inside it, when it found one (what the photo's best reading was then).
    found: Option<Rect>,
    /// The turn that makes the stamp read upright.
    turn: u16,
}

/// A photo's path in a form that is the same however it was written (slashes, case).
fn path_key(p: &str) -> String {
    p.trim().replace('\\', "/").to_lowercase()
}

fn rect_of(v: &serde_json::Value) -> Option<Rect> {
    let n = |k: &str| v.get(k).and_then(|x| x.as_u64()).filter(|x| *x <= u32::MAX as u64).map(|x| x as u32);
    Some(Rect::new(n("x")?, n("y")?, n("w")?, n("h")?))
}

/// The last box you drew on each photo (a later line for the same photo replaces an earlier one). A line that cannot
/// be read is skipped; no file means no boxes.
fn read_marks(config_dir: &Path) -> HashMap<String, Mark> {
    let mut out = HashMap::new();
    let Ok(text) = std::fs::read_to_string(marks::path(config_dir)) else { return out };
    for line in text.lines() {
        if !line.contains("\"t\":\"mark\"") {
            continue;
        }
        let Ok(v) = serde_json::from_str::<serde_json::Value>(line) else { continue };
        let (Some(path), Some(drawn)) = (v.get("path").and_then(|p| p.as_str()), v.get("box").and_then(rect_of)) else { continue };
        let found = v.get("read").and_then(|r| r.get("stamp")).and_then(rect_of);
        let turn = v.get("turn").and_then(|t| t.as_u64()).map(|t| t as u16).unwrap_or(0);
        out.insert(path_key(path), Mark { drawn, found, turn });
    }
    out
}

/// Which box the finder should learn for this photo, the turn that makes it upright, and how far to trust it
/// (`None` = nothing worth keeping).
/// * `how` is the kind the reader's label got; `drawn_best` is true when the app's best reading is the row found
///   inside a box you drew.
fn choose_box(best: Option<&Reading>, how: &str, drawn_best: bool, mark: Option<&Mark>) -> Option<(Rect, u16, String)> {
    let trusted = matches!(how, "read" | "marked" | "enhanced");
    match (best, mark) {
        // The reading agrees with the date you confirmed: its tight row is the stamp. It is yours when it came from
        // a box you drew, and otherwise keeps its own kind.
        (Some(b), _) if trusted => Some((b.stamp, b.rotation, if drawn_best { "marked".to_string() } else { how.to_string() })),
        // The app found nothing, or what it found was not the date you confirmed - but you drew a box. That box is
        // the true answer, and it is where the app failed.
        (_, Some(m)) => Some((m.drawn, m.turn, "marked".to_string())),
        // Only the app's own box, not trusted (it stays in the file so it can be looked at, but is not learned from).
        (Some(b), None) => Some((b.stamp, b.rotation, how.to_string())),
        (None, None) => None,
    }
}

fn folder_of(state: &AppState) -> Option<String> {
    let s = state.settings();
    if !s.training.enabled {
        return None;
    }
    s.training.folder.filter(|f| !f.trim().is_empty())
}

/// Called after a photo's date was set, confirmed or cleared. Saves (or removes) its crop in the
/// background; returns at once.
pub fn on_date_set(app: &AppHandle, rec: &PhotoRecord) {
    if folder_of(&app.state::<AppState>()).is_none() {
        return;
    }
    let app = app.clone();
    let rec = rec.clone();
    std::thread::spawn(move || {
        let _task = TASK.lock().unwrap_or_else(|e| e.into_inner());
        let state = app.state::<AppState>();
        // Training may have been switched off (or the folder changed) while this waited.
        let Some(folder) = folder_of(&state) else { return };
        let rec = match state.record(rec.id) {
            Ok(now) if now.path == rec.path => now,
            _ => rec,
        };
        let engine = state.settings().engine;
        let result = if rec.status == ReviewStatus::Confirmed && rec.date.is_some() {
            let marks = read_marks(&state.config_dir);
            let mark = marks.get(&path_key(&rec.path));
            load(&state, &rec).and_then(|img| save_one(Path::new(&folder), &rec, &img, &engine, mark).map(|_| ()))
        } else {
            remove_one(Path::new(&folder), &rec)
        };
        if let Err(e) = result {
            logger::write(1, &format!("training crop for photo #{} \"{}\" was not saved: {e}", rec.id, rec.name));
            let _ = app.emit("training-error", format!("Training crop for {} was not saved: {e}", rec.name));
        }
    });
}

/// The scan, from the cache when it is the photo on screen (it nearly always is).
fn load(state: &AppState, rec: &PhotoRecord) -> Result<Arc<RgbImage>, String> {
    let same = state.record(rec.id).map(|r| r.path == rec.path).unwrap_or(false);
    if same {
        state.image(rec.id)
    } else {
        ember_core::load_rgb(Path::new(&rec.path)).map(Arc::new).map_err(|e| e.to_string())
    }
}

/// Save the crop of every photo confirmed so far (for the ones confirmed before this was switched on).
/// Blocking; photos are decoded one at a time so memory stays flat.
pub fn save_all(app: &AppHandle) -> Result<SaveAllResult, String> {
    let state = app.state::<AppState>();
    let folder = folder_of(&state).ok_or("Switch on \"Save stamp crops\" and choose a folder first.")?;
    let engine = state.settings().engine;
    let recs: Vec<PhotoRecord> = state
        .records
        .lock()
        .map_err(|_| "busy".to_string())?
        .iter()
        .filter(|r| r.status == ReviewStatus::Confirmed && r.date.is_some())
        .cloned()
        .collect();
    if recs.is_empty() {
        return Err("No confirmed dates yet - confirm some in Review first.".into());
    }
    let marks = read_marks(&state.config_dir);
    let mut res = SaveAllResult::default();
    for rec in &recs {
        let mark = marks.get(&path_key(&rec.path));
        // Nothing found and no box drawn: nothing to learn from.
        if rec.analysis.as_ref().and_then(|a| a.best.as_ref()).is_none() && mark.is_none() {
            res.without_stamp += 1;
            continue;
        }
        let outcome = ember_core::load_rgb(Path::new(&rec.path))
            .map_err(|e| e.to_string())
            .and_then(|img| save_one(Path::new(&folder), rec, &img, &engine, mark));
        match outcome {
            Ok(Saved::Sure) => res.saved += 1,
            Ok(Saved::Unsure) => {
                res.saved += 1;
                res.unsure += 1;
            }
            Ok(Saved::NoStamp) => res.without_stamp += 1,
            Err(e) => {
                res.failed += 1;
                logger::write(1, &format!("training crop for photo #{} \"{}\" was not saved: {e}", rec.id, rec.name));
            }
        }
    }
    res.message = format!(
        "Saved {} crop{}{}{}{}.",
        res.saved,
        if res.saved == 1 { "" } else { "s" },
        if res.unsure > 0 { format!(" ({} need a quick look)", res.unsure) } else { String::new() },
        if res.without_stamp > 0 { format!(", {} had no stamp box to cut", res.without_stamp) } else { String::new() },
        if res.failed > 0 { format!(", {} failed (see the log)", res.failed) } else { String::new() },
    );
    Ok(res)
}

/// What is in the folder now.
pub fn info(state: &AppState) -> TrainingInfo {
    let s = state.settings();
    let folder = s.training.folder.clone().filter(|f| !f.trim().is_empty());
    let (mut rows, mut unsure) = (0, 0);
    if let Some(f) = folder.as_deref() {
        if let Ok(text) = std::fs::read_to_string(Path::new(f).join(CSV)) {
            for r in parse_csv(text.trim_start_matches('\u{feff}')).into_iter().skip(1) {
                if r.iter().all(|c| c.trim().is_empty()) {
                    continue;
                }
                rows += 1;
            }
        }
        // the same rows the window can show you, so the number and the list agree
        unsure = pending_rows(Path::new(f)).len();
    }
    TrainingInfo { enabled: s.training.enabled, folder, rows, unsure }
}

/// The row for `boxes.csv`: where on the whole photo the stamp is, in the photo's own pixels (the scan is read as it
/// is stored; the turn you give a photo in Review is only for viewing it).
/// `None` when the box is too small or not on the photo (nothing sensible to learn from).
fn box_row(rec: &PhotoRecord, img: &RgbImage, rect: Rect, rotation: u16, how: &str, date: &str) -> Option<boxes::BoxRow> {
    let row = boxes::BoxRow {
        photo: rec.path.clone(),
        width: img.width(),
        height: img.height(),
        rect: rect.clamp_to(img.width(), img.height()),
        rotation,
        how: how.to_string(),
        date: date.to_string(),
    };
    row.valid().then_some(row)
}

fn save_one(folder: &Path, rec: &PhotoRecord, img: &RgbImage, engine: &EngineOptions, mark: Option<&Mark>) -> Result<Saved, String> {
    let Some(date) = rec.date.as_deref() else { return Ok(Saved::NoStamp) };
    let Some(best) = rec.analysis.as_ref().and_then(|a| a.best.as_ref()) else {
        // Nowhere to cut: drop an older crop of this photo, if there is one.
        remove_one(folder, rec)?;
        // The app found no stamp at all. A box you drew is still a true answer to "where is it?", and this is
        // exactly the case the finder most needs to learn from.
        if let Some((rect, turn, how)) = choose_box(None, "", false, mark) {
            let _guard = WRITE.lock().unwrap_or_else(|e| e.into_inner());
            boxes::upsert(folder, &rec.path, box_row(rec, img, rect, turn, &how, date))
                .map_err(|e| format!("where the stamp is could not be saved: {e}"))?;
        }
        return Ok(Saved::NoStamp);
    };
    let print_long = rec.analysis.as_ref().map(|a| a.print_rect.w.max(a.print_rect.h) as f32).unwrap_or(0.0);
    // True when the reading the app holds is the row found inside a box you drew (not one the finder or a window found).
    let drawn = mark.map_or(false, |m| m.found == Some(best.stamp));
    let (text, how) = label(date, best, engine, print_long, rec.enhanced.is_some(), drawn)
        .ok_or_else(|| format!("{date} is not a date"))?;
    let crop = cut(img, best.stamp, best.rotation);
    if crop.width() < MIN_CROP_H || crop.height() < MIN_CROP_H {
        return Err("the stamp box is too small to save".into());
    }
    let _guard = WRITE.lock().unwrap_or_else(|e| e.into_inner());
    let crops = folder.join(CROPS);
    std::fs::create_dir_all(&crops).map_err(|e| format!("could not create {}: {e}", crops.display()))?;
    let name = file_name(rec);
    let target = crops.join(&name);
    let tmp = crops.join(format!("{name}.tmp"));
    crop.save_with_format(&tmp, ImageFormat::Png).map_err(|e| format!("could not write {}: {e}", tmp.display()))?;
    std::fs::rename(&tmp, &target).map_err(|e| format!("could not write {}: {e}", target.display()))?;
    let rel = format!("{CROPS}/{name}");
    let row = vec![rel.clone(), text.clone(), rec.path.clone(), date.to_string(), how.to_string()];
    upsert_row(folder, &rel, Some(row))?;
    // Where the stamp is, for the finder. A box that makes no sense replaces an older one with nothing.
    // A label still waiting for a look is not a trusted reading, even when you drew the box: then your box is the answer.
    let box_how = if how == "marked" && text.starts_with('?') { "check" } else { how };
    let row = choose_box(Some(best), box_how, drawn, mark).and_then(|(rect, turn, kind)| box_row(rec, img, rect, turn, &kind, date));
    boxes::upsert(folder, &rec.path, row)
        .map_err(|e| format!("the crop was saved, but where the stamp is was not: {e}"))?;
    Ok(if text.starts_with('?') { Saved::Unsure } else { Saved::Sure })
}

/// The photo no longer has a confirmed date: take its crop (and its box) out again.
fn remove_one(folder: &Path, rec: &PhotoRecord) -> Result<(), String> {
    let _guard = WRITE.lock().unwrap_or_else(|e| e.into_inner());
    let name = file_name(rec);
    let rel = format!("{CROPS}/{name}");
    boxes::upsert(folder, &rec.path, None)?;
    if upsert_row(folder, &rel, None)? {
        let _ = std::fs::remove_file(folder.join(CROPS).join(&name));
    }
    Ok(())
}

/// A stamp row shorter than this (in pixels) is too small to read, so it is left exactly as the app has it: its picture
/// is then under `MIN_CROP_H` high, and is refused.
const MIN_ROW: u32 = 5;
/// The least height (and width), in pixels, of a training picture that is saved. `save_one` refuses anything smaller,
/// and the trainer refuses it again when it opens the picture.
const MIN_CROP_H: u32 = 8;

/// How far, in pixels, the picture of a stamp row reaches beyond the row: `along` the text at each end, and `across` it
/// above and below. `digit` is the row's height with the stamp upright.
///
/// This is the picture the app itself gives the trained reader for a row (`net_region` in `ember-core/src/engine.rs`:
/// 1.5 digit heights at each end and 0.3 above and below, the digit height being taken as at least 4), so the reader is
/// taught from the same kind of picture it will be asked to read. It also gives a small row a little room: the app's
/// picture of a row of 6 is 8 pixels high.
///
/// One difference, for a row of exactly 5: the app's picture would be 7 high, which is under `MIN_CROP_H` and would
/// be refused (it was saved, at 9, before), so it gets 2 above and below instead of 1. A row under `MIN_ROW` is left as
/// the app has it, and so is still refused. The reader scales every picture to 32 high, so none of this adds detail:
/// it only decides how much of the surroundings the reader sees along with the digits.
fn reach(digit: u32) -> (u32, u32) {
    let h = digit.max(4) as f32;
    let along = (1.5 * h) as u32;
    let mut across = (0.3 * h) as u32;
    if digit >= MIN_ROW && digit + 2 * across < MIN_CROP_H {
        across = (MIN_CROP_H - digit + 1) / 2;
    }
    (along, across)
}

/// Where on the scan the training picture of this stamp row is cut from (before it is turned upright): the row's box
/// reaching out by [`reach`] on every side, kept on the scan. `rotation` is the turn that makes the stamp upright: for a
/// quarter turn the text runs down the scan, so the row's height is the box's width and the long reach is up and down.
/// (The app's own picture is cut from the strip it searched, so at the edge of that strip it is shorter than this one is
/// at the edge of the scan.)
fn cut_rect(stamp: Rect, rotation: u16, width: u32, height: u32) -> Rect {
    let sideways = rotation % 180 == 90;
    let digit = if sideways { stamp.w } else { stamp.h };
    let (along, across) = reach(digit);
    let (px, py) = if sideways { (across, along) } else { (along, across) };
    let (x0, y0) = (stamp.x.saturating_sub(px), stamp.y.saturating_sub(py));
    let x1 = stamp.x.saturating_add(stamp.w).saturating_add(px);
    let y1 = stamp.y.saturating_add(stamp.h).saturating_add(py);
    Rect::new(x0, y0, x1 - x0, y1 - y0).clamp_to(width, height)
}

/// The stamp row with the surroundings the app gives the reader (see [`reach`]), turned upright.
fn cut(img: &RgbImage, stamp: Rect, rotation: u16) -> RgbImage {
    upright_crop(img, cut_rect(stamp, rotation, img.width(), img.height()), rotation)
}

/// `<scan name>_<8 hex>.png`: the same photo always gets the same name (so confirming it again replaces
/// its crop), and two scans with the same name in different folders do not collide.
fn file_name(rec: &PhotoRecord) -> String {
    let stem = Path::new(&rec.path).file_stem().map(|s| s.to_string_lossy().to_string()).unwrap_or_default();
    let mut safe: String =
        stem.chars().map(|c| if c.is_ascii_alphanumeric() || c == '-' || c == '_' { c } else { '_' }).take(60).collect();
    if safe.is_empty() {
        safe.push_str("photo");
    }
    // FNV-1a: stable across Rust versions, unlike the standard hasher.
    let mut h: u32 = 0x811c_9dc5;
    for b in rec.path.as_bytes() {
        h ^= *b as u32;
        h = h.wrapping_mul(0x0100_0193);
    }
    format!("{safe}_{h:08x}.png")
}

fn clean(text: &str) -> String {
    let mapped: String =
        text.chars().map(|c| if matches!(c, '\u{2019}' | '\u{2018}' | '`' | '\u{b4}') { '\'' } else { c }).collect();
    mapped.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Only characters the reader can learn, in three groups.
fn usable(text: &str) -> bool {
    !text.is_empty() && text.chars().all(|c| c.is_ascii_digit() || c == '\'' || c == ' ') && text.split(' ').count() == 3
}

/// A stamp box far taller or shorter than a row of digits is probably loose (a slid box rather than the
/// row) or a mismeasure. Training on it teaches the reader a picture it is never given in the app, so
/// it is held back for a look. A box you drew yourself (`drawn`) is always taken as it is.
fn is_loose(best: &Reading, engine: &EngineOptions, print_long: f32, drawn: bool) -> bool {
    if print_long <= 0.0 || drawn {
        return false;
    }
    let expected = print_long * engine.digit_height.clamp(0.005, 0.1);
    // The row's height is the box's width when the photo had to be turned a quarter to read it upright.
    let row_h = (if best.rotation == 90 || best.rotation == 270 { best.stamp.w } else { best.stamp.h }) as f32;
    row_h > 2.5 * expected || row_h < 0.35 * expected
}

/// The label for a confirmed `date` (`YYYY-MM-DD`) and the stamp the app found, and how sure it is.
/// `print_long` is the long side of the print in pixels (0 when unknown); `enhanced` is true when the reading
/// came from a brightened copy rather than the normal reader; `drawn` is true when the reading is the row found inside
/// a box you drew (a box the finder located looks the same to the engine, so the reading itself cannot say).
fn label(date: &str, best: &Reading, engine: &EngineOptions, print_long: f32, enhanced: bool, drawn: bool) -> Option<(String, &'static str)> {
    let d = chrono::NaiveDate::parse_from_str(date, "%Y-%m-%d").ok()?;
    let read = clean(&best.text);
    // The text a stamp prints is the same whichever way its numbers are understood, so a reading that
    // can mean the confirmed date (as read, or with day and month swapped) is the exact label.
    let same = best.date.as_deref() == Some(date) || best.alternatives.iter().any(|a| a == date);
    if same && usable(&read) {
        return Some(if is_loose(best, engine, print_long, drawn) {
            (format!("? {read}"), "loose")
        } else if enhanced {
            (read, "enhanced")
        } else if drawn {
            // you drew this box round the stamp yourself
            (read, "marked")
        } else {
            (read, "read")
        });
    }
    // You drew the box round this stamp, so the picture IS the stamp and your date is right - the reader only misread it.
    // The date is written the way this stamp prints it, which is taken from the reader's own groups, so it is trusted
    // only when those groups look like a stamp in the order the engine believes (the year's apostrophe in its place).
    if drawn && !enhanced && usable(&read) && year_position_ok(&read, &order_of(best, engine)) {
        return Some((build(d, best, engine, &read), "marked"));
    }
    let how = if drawn { "marked" } else { "check" };
    Some((format!("? {}", build(d, best, engine, &read)), how))
}

/// The order the stamp prints its date in: what the reading says, else the setting ("auto" means the US order first).
fn order_of(best: &Reading, engine: &EngineOptions) -> String {
    let from_reading = best.order.as_deref().map(|o| o.to_ascii_uppercase()).filter(|o| matches!(o.as_str(), "YMD" | "MDY" | "DMY"));
    from_reading.unwrap_or_else(|| match format!("{:?}", engine.date_order).to_ascii_lowercase().as_str() {
        "dmy" => "DMY".to_string(),
        "ymd" => "YMD".to_string(),
        _ => "MDY".to_string(),
    })
}

/// The year's apostrophe is on the group the order says holds the year: the first for year-first, else the last.
fn year_position_ok(read: &str, order: &str) -> bool {
    let groups: Vec<&str> = read.split(' ').collect();
    if groups.len() != 3 {
        return false;
    }
    if order == "YMD" {
        groups[0].starts_with('\'')
    } else {
        groups[2].starts_with('\'')
    }
}

/// Write the date the way this stamp prints it: its order, and leading zeros only if it uses them.
fn build(d: chrono::NaiveDate, best: &Reading, engine: &EngineOptions, read: &str) -> String {
    let order = order_of(best, engine);
    let zero = read.split(' ').any(|g| g.len() == 2 && g.starts_with('0'));
    let num = |v: u32| if zero { format!("{v:02}") } else { v.to_string() };
    let y = format!("'{:02}", d.year().rem_euclid(100));
    let (m, dd) = (num(d.month()), num(d.day()));
    match order.as_str() {
        "YMD" => format!("{y} {m} {dd}"),
        "DMY" => format!("{dd} {m} {y}"),
        _ => format!("{m} {dd} {y}"),
    }
}

// ------------------------------------------------------------------------------------------ crops waiting for a look

/// One crop waiting for you to look at it (its label starts with `?`), with its picture.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PendingCrop {
    /// Where the picture is in the teaching folder (`crops/<name>.png`); how the other calls name it.
    pub image: String,
    /// The photo it was cut from.
    pub name: String,
    /// What the app thinks the stamp says, without the `?`. You can change it before accepting.
    pub text: String,
    /// The date you confirmed (`YYYY-MM-DD`).
    pub date: String,
    pub how: String,
    /// Why the app was not sure, in plain words.
    pub why: String,
    /// The picture as a `data:` URL (empty when the file is missing).
    pub data_url: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PendingCrops {
    /// How many are waiting in all.
    pub total: usize,
    /// The first few, with their pictures.
    pub items: Vec<PendingCrop>,
}

struct RawPending {
    image: String,
    text: String,
    photo: String,
    date: String,
    how: String,
}

/// A crop's name in the form this app writes it (`crops/<file>`), or `None` for anything else - so nothing outside the
/// crops folder can be named, whatever the window sends.
fn safe_crop(image: &str) -> Option<String> {
    let k = image.trim().replace('\\', "/");
    let name = k.strip_prefix("crops/")?;
    if name.is_empty() || name.contains('/') || name.contains(':') || name.contains("..") {
        return None;
    }
    Some(k)
}

/// The rows of labels.csv that are waiting for a look: the label starts with `?` (what the trainer leaves out) and the
/// picture is one of the app's own crops. Older hand-made rows outside the crops folder are not touched.
fn pending_rows(folder: &Path) -> Vec<RawPending> {
    let Ok(text) = std::fs::read_to_string(folder.join(CSV)) else { return Vec::new() };
    let rows = parse_csv(text.trim_start_matches('\u{feff}'));
    let Some(first) = rows.first() else { return Vec::new() };
    let header: Vec<String> = first.iter().map(|c| c.trim().to_lowercase()).collect();
    let col = |name: &str| header.iter().position(|c| c == name);
    let (ci, ct) = (col("image").unwrap_or(0), col("text").unwrap_or(1));
    let (cp, cd, ch) = (col("photo"), col("date"), col("how"));
    let mut out = Vec::new();
    for r in rows.iter().skip(1) {
        let cell = |i: usize| r.get(i).map(|s| s.trim().to_string()).unwrap_or_default();
        let opt = |c: Option<usize>| c.map(|i| cell(i)).unwrap_or_default();
        let Some(image) = safe_crop(&cell(ci)) else { continue };
        let text = cell(ct);
        if !text.starts_with('?') {
            continue;
        }
        out.push(RawPending { image, text, photo: opt(cp), date: opt(cd), how: opt(ch).to_lowercase() });
    }
    out
}

/// A label the way the reader is taught it: one space between the groups, and a space before the year's apostrophe.
fn tidy_label(text: &str) -> String {
    let cleaned = clean(text);
    let mut out = String::with_capacity(cleaned.len() + 2);
    let mut prev: Option<char> = None;
    for c in cleaned.chars() {
        if c == '\'' && prev.map_or(false, |p| p.is_ascii_digit()) {
            out.push(' ');
        }
        out.push(c);
        prev = Some(c);
    }
    out.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn why_text(how: &str) -> &'static str {
    match how {
        "check" => "You confirmed a different date than the one the reader read, so the app cannot tell whether this picture matches your date.",
        "loose" => "The box is much taller or shorter than a row of digits, so the picture may be loose.",
        "marked" => "You drew this box, but the reader's own text was not clear enough to copy how the date is printed, so the app guessed.",
        _ => "The app was not sure about this one.",
    }
}

/// The crops waiting for a look in `folder`: how many in all, and the first `limit` of them with their pictures.
fn pending_in(folder: &Path, limit: usize) -> PendingCrops {
    let all = pending_rows(folder);
    let total = all.len();
    let mut items = Vec::new();
    for r in all.into_iter().take(limit) {
        // a crop is a few kilobytes; a file far bigger than that is not one of ours
        let data_url = match std::fs::read(folder.join(&r.image)) {
            Ok(bytes) if bytes.len() <= 4_000_000 => format!("data:image/png;base64,{}", STANDARD.encode(bytes)),
            _ => String::new(),
        };
        // the photo's name: what is after the last slash of either kind (a path is written with backslashes on Windows)
        let name = r.photo.rsplit(|c: char| c == '\\' || c == '/').next().filter(|n| !n.is_empty()).map(|n| n.to_string()).unwrap_or_else(|| r.image.clone());
        items.push(PendingCrop {
            text: tidy_label(r.text.trim_start_matches('?')),
            why: why_text(&r.how).to_string(),
            image: r.image,
            name,
            date: r.date,
            how: r.how,
            data_url,
        });
    }
    PendingCrops { total, items }
}

/// You looked at the crop and it shows the stamp: its box is a true place for the finder to learn from.
fn promote_box(folder: &Path, photo: &str) {
    let Ok(rows) = boxes::read(folder) else { return };
    let key = path_key(photo);
    if let Some(mut b) = rows.into_iter().find(|b| path_key(&b.photo) == key) {
        if !b.trusted() && b.valid() {
            b.how = "read".to_string();
            let at = b.photo.clone();
            let _ = boxes::upsert(folder, &at, Some(b));
        }
    }
}

/// You said the crop was cut from the wrong place: a box the app was unsure about goes too (one you drew stays).
fn drop_untrusted_box(folder: &Path, photo: &str) {
    let Ok(rows) = boxes::read(folder) else { return };
    let key = path_key(photo);
    if let Some(b) = rows.into_iter().find(|b| path_key(&b.photo) == key) {
        if !b.trusted() {
            let _ = boxes::upsert(folder, &b.photo, None);
        }
    }
}

/// Settle one crop waiting for a look. `accept`: its label (as given, or the app's own) goes into training; otherwise
/// the row, its picture and an unsure box are removed. Nothing changes when the label is not three groups of digits.
fn resolve_in(folder: &Path, image: &str, accept: bool, text: Option<&str>) -> Result<(), String> {
    let key = safe_crop(image).ok_or_else(|| "that is not one of the app's crops".to_string())?;
    let _guard = WRITE.lock().unwrap_or_else(|e| e.into_inner());
    let row = pending_rows(folder)
        .into_iter()
        .find(|r| r.image == key)
        .ok_or_else(|| "that crop is not waiting for a look any more".to_string())?;
    if accept {
        let label = tidy_label(text.unwrap_or(row.text.as_str()).trim().trim_start_matches('?'));
        if !usable(&label) {
            return Err("Type the stamp as three groups of digits, like 7 15 '98.".to_string());
        }
        // A box you drew keeps its extra weight; anything else you checked counts as an ordinary label.
        let how = if row.how == "marked" { "marked" } else { "checked" };
        upsert_row(folder, &key, Some(vec![key.clone(), label, row.photo.clone(), row.date.clone(), how.to_string()]))?;
        if !row.photo.is_empty() {
            promote_box(folder, &row.photo);
        }
    } else {
        if upsert_row(folder, &key, None)? {
            let _ = std::fs::remove_file(folder.join(&key));
        }
        if !row.photo.is_empty() {
            drop_untrusted_box(folder, &row.photo);
        }
    }
    Ok(())
}

fn folder_any(state: &AppState) -> Option<String> {
    state.settings().training.folder.filter(|f| !f.trim().is_empty())
}

/// The crops waiting for a look, for the window.
pub fn pending(state: &AppState, limit: usize) -> Result<PendingCrops, String> {
    let folder = folder_any(state).ok_or("Choose the teaching folder first.")?;
    Ok(pending_in(Path::new(&folder), limit))
}

/// Accept (`text` = what you typed, or `None` for the app's own) or delete one crop waiting for a look.
pub fn resolve(state: &AppState, image: &str, accept: bool, text: Option<&str>) -> Result<(), String> {
    let folder = folder_any(state).ok_or("Choose the teaching folder first.")?;
    resolve_in(Path::new(&folder), image, accept, text)
}

// ------------------------------------------------------------------------------------------ labels.csv

fn parse_csv(text: &str) -> Vec<Vec<String>> {
    let mut rows = Vec::new();
    let mut row = Vec::new();
    let mut field = String::new();
    let mut quoted = false;
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        if quoted {
            if c == '"' {
                if chars.peek() == Some(&'"') {
                    field.push('"');
                    chars.next();
                } else {
                    quoted = false;
                }
            } else {
                field.push(c);
            }
            continue;
        }
        match c {
            '"' if field.is_empty() => quoted = true,
            ',' => row.push(std::mem::take(&mut field)),
            '\r' => {}
            '\n' => {
                row.push(std::mem::take(&mut field));
                rows.push(std::mem::take(&mut row));
            }
            c => field.push(c),
        }
    }
    if !field.is_empty() || !row.is_empty() {
        row.push(field);
        rows.push(row);
    }
    rows
}

fn field(s: &str) -> String {
    if s.contains(|c: char| matches!(c, ',' | '"' | '\n' | '\r')) {
        format!("\"{}\"", s.replace('"', "\"\""))
    } else {
        s.to_string()
    }
}

/// Put `row` in place of the row whose image is `key` (or add it); `None` removes that row.
/// Returns whether such a row was there. Every other row is kept as it was. Written to a temporary
/// file first, so a crash never leaves half a labels.csv.
fn upsert_row(folder: &Path, key: &str, row: Option<Vec<String>>) -> Result<bool, String> {
    let path = folder.join(CSV);
    let text = match std::fs::read_to_string(&path) {
        Ok(t) => t,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            if row.is_none() {
                return Ok(false);
            }
            String::new()
        }
        Err(e) => return Err(format!("could not read {}: {e} (is it open in Excel?)", path.display())),
    };
    let text = text.trim_start_matches('\u{feff}');
    if let Some(first) = text.lines().next() {
        let commas = first.matches(',').count();
        if first.matches(';').count() > commas || first.matches('\t').count() > commas {
            return Err(format!("{} is not separated by commas - choose an empty folder for the training crops", path.display()));
        }
    }
    let mut rows = parse_csv(text);
    if rows.is_empty() {
        rows.push(HEADER.iter().map(|s| s.to_string()).collect());
    }
    let same = |c: &String| c.trim().replace('\\', "/") == key;
    let mut found = false;
    let mut out: Vec<Vec<String>> = Vec::with_capacity(rows.len() + 1);
    for (i, r) in rows.into_iter().enumerate() {
        if i > 0 && r.first().map(same).unwrap_or(false) {
            if !found {
                if let Some(new) = &row {
                    out.push(new.clone());
                }
            }
            found = true;
            continue;
        }
        out.push(r);
    }
    if !found {
        match row {
            Some(new) => out.push(new),
            None => return Ok(false),
        }
    }
    let mut body = String::new();
    for r in &out {
        body.push_str(&r.iter().map(|c| field(c)).collect::<Vec<_>>().join(","));
        body.push('\n');
    }
    let tmp = folder.join(format!("{CSV}.tmp"));
    std::fs::write(&tmp, body).map_err(|e| format!("could not write {}: {e}", tmp.display()))?;
    std::fs::rename(&tmp, &path).map_err(|e| format!("could not write {}: {e} (is it open in Excel?)", path.display()))?;
    Ok(found)
}

#[cfg(test)]
mod tests {
    use super::*;
    use ember_core::Corner;

    /// The old meaning of the tests below: a reading from a "custom" corner is one you drew.
    fn by_corner(date: &str, best: &Reading, engine: &EngineOptions, print_long: f32, enhanced: bool) -> Option<(String, &'static str)> {
        label(date, best, engine, print_long, enhanced, matches!(best.corner, Corner::Custom))
    }

    fn mark(drawn: (u32, u32, u32, u32), found: Option<(u32, u32, u32, u32)>) -> Mark {
        let r = |t: (u32, u32, u32, u32)| Rect::new(t.0, t.1, t.2, t.3);
        Mark { drawn: r(drawn), found: found.map(r), turn: 0 }
    }

    fn reading_box(text: &str, date: Option<&str>, order: Option<&str>, corner: &str, w: u32, h: u32, rot: u16) -> Reading {
        serde_json::from_value(serde_json::json!({
            "text": text, "date": date, "order": order, "alternatives": [], "confidence": 0.9, "strength": 1.0,
            "corner": corner, "stamp": { "x": 0, "y": 0, "w": w, "h": h }, "rotation": rot
        }))
        .expect("a Reading")
    }

    fn reading(text: &str, date: Option<&str>, order: Option<&str>, corner: &str) -> Reading {
        reading_box(text, date, order, corner, 60, 10, 0)
    }

    fn engine() -> EngineOptions {
        let mut e = EngineOptions::default();
        e.digit_height = 0.02;
        e
    }

    #[test]
    fn a_reading_that_matches_is_the_label() {
        let r = reading("7 15 \u{2019}98", Some("1998-07-15"), Some("MDY"), "bottom-right");
        assert_eq!(by_corner("1998-07-15", &r, &engine(), 0.0, false), Some(("7 15 '98".into(), "read")));
    }

    #[test]
    fn a_box_you_drew_is_labelled_marked() {
        let r = reading("7 15 '98", Some("1998-07-15"), Some("MDY"), "custom");
        assert_eq!(by_corner("1998-07-15", &r, &engine(), 0.0, false), Some(("7 15 '98".into(), "marked")));
        // ...and when you drew it and confirmed a different date, the picture is still the stamp: your date is right, in the
        // layout the stamp prints (the reader's own text has the shape of a stamp)
        assert_eq!(by_corner("1998-07-16", &r, &engine(), 0.0, false), Some(("7 16 '98".into(), "marked")));
    }

    #[test]
    fn a_typed_date_follows_the_stamp_order_and_needs_a_look() {
        let r = reading("'98 7 1", Some("1998-07-01"), Some("YMD"), "bottom-right");
        assert_eq!(by_corner("1998-07-15", &r, &engine(), 0.0, false), Some(("? '98 7 15".into(), "check")));
        let z = reading("'98 07 01", None, Some("YMD"), "bottom-right");
        assert_eq!(by_corner("1998-07-15", &z, &engine(), 0.0, false), Some(("? '98 07 15".into(), "check")));
    }

    #[test]
    fn a_loose_box_is_held_back_but_a_row_a_sideways_row_and_your_own_box_are_not() {
        // 1800 px long edge x 2% = a digit row about 36 px high.
        let m = |w, h, rot, corner| reading_box("7 15 '98", Some("1998-07-15"), Some("MDY"), corner, w, h, rot);
        assert_eq!(by_corner("1998-07-15", &m(400, 36, 0, "bottom-right"), &engine(), 1800.0, false), Some(("7 15 '98".into(), "read")));
        assert_eq!(by_corner("1998-07-15", &m(400, 100, 0, "bottom-right"), &engine(), 1800.0, false), Some(("? 7 15 '98".into(), "loose")));
        assert_eq!(by_corner("1998-07-15", &m(400, 8, 0, "bottom-right"), &engine(), 1800.0, false), Some(("? 7 15 '98".into(), "loose")));
        // Turned a quarter: the row's height is the box's width.
        assert_eq!(by_corner("1998-07-15", &m(36, 400, 90, "right-top"), &engine(), 1800.0, false), Some(("7 15 '98".into(), "read")));
        assert_eq!(by_corner("1998-07-15", &m(100, 400, 270, "right-top"), &engine(), 1800.0, false), Some(("? 7 15 '98".into(), "loose")));
        // A box you drew yourself is taken as it is.
        assert_eq!(by_corner("1998-07-15", &m(400, 100, 0, "custom"), &engine(), 1800.0, false), Some(("7 15 '98".into(), "marked")));
        // Unknown print size: nothing to compare with.
        assert_eq!(by_corner("1998-07-15", &m(400, 100, 0, "bottom-right"), &engine(), 0.0, false), Some(("7 15 '98".into(), "read")));
    }

    #[test]
    fn a_date_read_from_a_brightened_copy_is_labelled_enhanced_and_a_different_one_needs_a_look() {
        let r = reading("7 15 '98", Some("1998-07-15"), Some("MDY"), "custom");
        assert_eq!(by_corner("1998-07-15", &r, &engine(), 1800.0, true), Some(("7 15 '98".into(), "enhanced")));
        // The same reading, normally read, in a box you drew: how=marked.
        assert_eq!(by_corner("1998-07-15", &r, &engine(), 1800.0, false), Some(("7 15 '98".into(), "marked")));
        // You confirmed a different date than the brightened copy read: a reading from a brightened copy is not trusted for
        // the layout, so it waits for a look (and it is still a box you drew)
        assert_eq!(by_corner("1998-07-16", &r, &engine(), 1800.0, true), Some(("? 7 16 '98".into(), "marked")));
    }

    #[test]
    fn rows_are_replaced_removed_and_others_kept() {
        let dir = std::env::temp_dir().join(format!("emberstamp-training-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join(CSV), "file,typed\nold.png,1 2 '03\n").unwrap();
        let row = |t: &str| Some(vec!["crops/a.png".to_string(), t.to_string(), "C:\\x, y.jpg".to_string()]);
        assert!(!upsert_row(&dir, "crops/a.png", row("7 15 '98")).unwrap());
        assert!(upsert_row(&dir, "crops/a.png", row("7 16 '98")).unwrap());
        let rows = parse_csv(&std::fs::read_to_string(dir.join(CSV)).unwrap());
        assert_eq!(rows.len(), 3);
        assert_eq!(rows[1], vec!["old.png", "1 2 '03"]);
        assert_eq!(rows[2], vec!["crops/a.png", "7 16 '98", "C:\\x, y.jpg"]);
        assert!(upsert_row(&dir, "crops/a.png", None).unwrap());
        assert_eq!(parse_csv(&std::fs::read_to_string(dir.join(CSV)).unwrap()).len(), 2);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The picture of a stamp row reaches out the way the app's own picture for the reader does: 1.5 digit heights at each
    /// end and 0.3 above and below (the digit height being at least 4), so the reader is taught from the kind of picture it
    /// reads. The one difference is a row of exactly 5, whose picture is kept at 9 high instead of falling to 7.
    #[test]
    fn a_training_picture_reaches_out_the_way_the_apps_own_picture_for_the_reader_does() {
        // a few rows worked out by hand: (reach along the text, reach across it)
        assert_eq!(reach(8), (12, 2));
        assert_eq!(reach(12), (18, 3));
        assert_eq!(reach(40), (60, 12));
        assert_eq!(reach(6), (9, 1));
        // the app never takes a row as shorter than 4
        assert_eq!(reach(4), (6, 1));
        assert_eq!(reach(1), (6, 1));
        assert_eq!(reach(0), (6, 1));
        // a row of 5 would give a picture 7 high, under the 8 that is saved: it gets 2 above and below (9 high)
        assert_eq!(reach(5), (7, 2));
        for d in 1u32..=2000 {
            let h = d.max(4);
            let (along, across) = reach(d);
            assert_eq!(along, 3 * h / 2, "row {d}: 1.5 heights at each end");
            if d != 5 {
                assert_eq!(across, 3 * h / 10, "row {d}: 0.3 of a height above and below");
            }
            // a row of MIN_ROW or more makes a picture that is saved; a row under it still does not
            assert_eq!(d + 2 * across >= MIN_CROP_H, d >= MIN_ROW, "row {d}");
        }
    }

    #[test]
    fn the_cut_reaches_out_on_every_side_with_the_long_reach_along_the_text_and_stays_on_the_scan() {
        // a flat row, 8 high, in the middle of a scan: 12 at each end, 2 above and below
        assert_eq!(cut_rect(Rect::new(500, 500, 150, 8), 0, 2000, 1500), Rect::new(488, 498, 174, 12));
        // upside down is the same box
        assert_eq!(cut_rect(Rect::new(500, 500, 150, 8), 180, 2000, 1500), Rect::new(488, 498, 174, 12));
        // the same row turned a quarter either way: its height is the box's width, and the long reach is up and down
        assert_eq!(cut_rect(Rect::new(500, 500, 8, 150), 90, 2000, 1500), Rect::new(498, 488, 12, 174));
        assert_eq!(cut_rect(Rect::new(500, 500, 8, 150), 270, 2000, 1500), Rect::new(498, 488, 12, 174));
        // a big row: 60 at each end and 12 above and below
        assert_eq!(cut_rect(Rect::new(1000, 1000, 400, 40), 0, 2000, 1500), Rect::new(940, 988, 520, 64));
        // at the top-left corner it reaches only as far as the scan does on that side, and as far as ever on the other
        assert_eq!(cut_rect(Rect::new(3, 2, 150, 12), 0, 200, 100), Rect::new(0, 0, 171, 17));
        // at the bottom-right corner it is kept on the scan
        assert_eq!(cut_rect(Rect::new(190, 90, 8, 8), 0, 200, 100), Rect::new(178, 88, 22, 12));
    }

    #[test]
    fn a_stamp_row_is_cut_to_the_size_of_the_apps_own_picture_and_comes_out_upright() {
        let img = RgbImage::from_pixel(400, 300, image::Rgb([90, 60, 30]));
        // flat: 8 high with 12 at each end and 2 above and below makes a picture 84 x 12
        assert_eq!(cut(&img, Rect::new(100, 100, 60, 8), 0).dimensions(), (84, 12));
        // turned a quarter to read it upright: the picture comes out the same size, the right way up
        assert_eq!(cut(&img, Rect::new(100, 100, 8, 60), 90).dimensions(), (84, 12));
        assert_eq!(cut(&img, Rect::new(100, 100, 8, 60), 270).dimensions(), (84, 12));
        // a big row
        assert_eq!(cut(&img, Rect::new(100, 100, 200, 40), 0).dimensions(), (320, 64));
        // a row of 5 is saved (9 high); a row of 4 is still too small to be (6 high, under the 8 that is refused)
        assert_eq!(cut(&img, Rect::new(100, 100, 60, 5), 0).dimensions(), (74, 9));
        let tiny = cut(&img, Rect::new(100, 100, 60, 4), 0);
        assert_eq!(tiny.dimensions(), (72, 6));
        assert!(tiny.height() < MIN_CROP_H);
    }

    #[test]
    fn a_stamp_the_finder_found_is_not_called_marked_even_though_its_corner_is_custom() {
        // the engine gives the finder's boxes the same corner as a box you drew
        let r = reading("7 15 '98", Some("1998-07-15"), Some("MDY"), "custom");
        assert_eq!(label("1998-07-15", &r, &engine(), 0.0, false, false), Some(("7 15 '98".into(), "read")));
        assert_eq!(label("1998-07-15", &r, &engine(), 0.0, false, true), Some(("7 15 '98".into(), "marked")));
        // and it is held to the same "loose" test as any box the app found; a box you drew is not
        let tall = reading_box("7 15 '98", Some("1998-07-15"), Some("MDY"), "custom", 400, 100, 0);
        assert_eq!(label("1998-07-15", &tall, &engine(), 1800.0, false, false), Some(("? 7 15 '98".into(), "loose")));
        assert_eq!(label("1998-07-15", &tall, &engine(), 1800.0, false, true), Some(("7 15 '98".into(), "marked")));
    }

    #[test]
    fn the_finder_learns_from_your_box_even_when_the_date_had_to_be_typed() {
        let best = reading("7 15 '98", Some("1998-07-15"), Some("MDY"), "custom");
        let m = mark((900, 1000, 300, 90), Some((0, 0, 60, 10)));
        // the date matched and the row came from your box: the tight row, and it is yours
        assert_eq!(choose_box(Some(&best), "marked", true, Some(&m)), Some((best.stamp, 0, "marked".to_string())));
        // the date had to be typed: the row may be the wrong thing, your box is the truth
        let (rect, _, how) = choose_box(Some(&best), "check", true, Some(&m)).unwrap();
        assert_eq!((rect, how.as_str()), (m.drawn, "marked"));
        // the app found nothing at all, but you drew a box
        assert_eq!(choose_box(None, "", false, Some(&m)).map(|c| (c.0, c.2)), Some((m.drawn, "marked".to_string())));
        // no box of yours: what the app found keeps its own kind, and an untrusted one stays untrusted
        assert_eq!(choose_box(Some(&best), "read", false, None).map(|c| c.2), Some("read".to_string()));
        assert_eq!(choose_box(Some(&best), "check", false, None).map(|c| c.2), Some("check".to_string()));
        assert_eq!(choose_box(None, "", false, None), None);
        // a box the finder found, read to your date, is not yours even though you also drew one elsewhere
        let elsewhere = mark((5, 5, 50, 20), Some((7, 7, 10, 10)));
        assert_eq!(choose_box(Some(&best), "read", false, Some(&elsewhere)).map(|c| c.2), Some("read".to_string()));
    }

    #[test]
    fn the_latest_box_you_drew_on_each_photo_is_found_in_the_marks_file() {
        let dir = std::env::temp_dir().join(format!("emberstamp-marks-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let text = concat!(
            "{\"at\":1,\"box\":{\"h\":50,\"w\":200,\"x\":10,\"y\":20},\"name\":\"a.jpg\",\"path\":\"C:\\\\scans\\\\a.jpg\",\"read\":null,\"t\":\"mark\",\"turn\":90}\n",
            "{\"at\":2,\"date\":\"1998-07-15\",\"name\":\"a.jpg\",\"path\":\"C:\\\\scans\\\\a.jpg\",\"t\":\"date\"}\n",
            "{\"at\":3,\"box\":{\"h\":40,\"w\":220,\"x\":11,\"y\":21},\"name\":\"a.jpg\",\"path\":\"c:/scans/A.jpg\",\"read\":{\"stamp\":{\"h\":10,\"w\":60,\"x\":12,\"y\":22},\"text\":\"7 15 '98\"},\"t\":\"mark\",\"turn\":0}\n",
            "this is not json but it mentions \"t\":\"mark\"\n",
        );
        std::fs::write(marks::path(&dir), text).unwrap();
        let m = read_marks(&dir);
        assert_eq!(m.len(), 1, "both lines are the same photo, written two ways");
        let a = m.get(&path_key("C:\\scans\\a.jpg")).expect("the photo");
        assert_eq!(a.drawn, Rect::new(11, 21, 220, 40), "the later box wins");
        assert_eq!(a.found, Some(Rect::new(12, 22, 60, 10)));
        assert_eq!(a.turn, 0);
        assert!(read_marks(&dir.join("nowhere")).is_empty(), "no file means no boxes");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_box_you_drew_is_trusted_with_your_date_only_when_the_reading_has_the_shape_of_a_stamp() {
        let drawn = |text: &str, order: &str| reading(text, Some("1998-07-15"), Some(order), "custom");
        // the shape fits: three groups, the year's apostrophe last for month-day-year
        assert_eq!(label("1998-07-16", &drawn("7 15 '98", "MDY"), &engine(), 0.0, false, true), Some(("7 16 '98".into(), "marked")));
        // year first, and the zero-padding of this stamp is kept
        assert_eq!(label("1998-07-16", &drawn("'98 07 15", "YMD"), &engine(), 0.0, false, true), Some(("'98 07 16".into(), "marked")));
        // the order says the year is first but the text has it last: the layout is only a guess, so it waits
        assert_eq!(label("1998-07-16", &drawn("7 15 '98", "YMD"), &engine(), 0.0, false, true), Some(("? '98 7 16".into(), "marked")));
        // no apostrophe, or not three groups: the same
        assert_eq!(label("1998-07-16", &drawn("7 15 98", "MDY"), &engine(), 0.0, false, true), Some(("? 7 16 '98".into(), "marked")));
        assert_eq!(label("1998-07-16", &drawn("", "MDY"), &engine(), 0.0, false, true), Some(("? 7 16 '98".into(), "marked")));
        // a box the app found itself is never trusted that way
        assert_eq!(label("1998-07-16", &drawn("7 15 '98", "MDY"), &engine(), 0.0, false, false), Some(("? 7 16 '98".into(), "check")));
        assert!(year_position_ok("'98 7 15", "YMD") && year_position_ok("15 7 '98", "DMY") && !year_position_ok("15 7 '98", "YMD"));
    }

    #[test]
    fn a_typed_label_is_tidied_and_only_three_groups_of_digits_are_taken() {
        assert_eq!(tidy_label("7 16'98"), "7 16 '98");
        assert_eq!(tidy_label("  7   16 \u{2019}98 "), "7 16 '98");
        assert_eq!(tidy_label("'98 7 16"), "'98 7 16");
        assert!(usable(&tidy_label("7 16'98")));
        assert!(!usable(&tidy_label("hello")) && !usable(&tidy_label("7 16")) && !usable(&tidy_label("")));
    }

    #[test]
    fn only_the_apps_own_crops_can_be_named() {
        assert_eq!(safe_crop("crops/a_1.png").as_deref(), Some("crops/a_1.png"));
        assert_eq!(safe_crop("crops\\a_1.png").as_deref(), Some("crops/a_1.png"));
        for bad in ["", "a.png", "../labels.csv", "crops/../labels.csv", "crops/sub/a.png", "crops/", "C:/x/crops/a.png", "crops/c:evil.png"] {
            assert!(safe_crop(bad).is_none(), "{bad}");
        }
    }

    fn waiting(tag: &str) -> std::path::PathBuf {
        let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0);
        let dir = std::env::temp_dir().join(format!("emberstamp-waiting-{tag}-{}-{nanos}", std::process::id()));
        std::fs::create_dir_all(dir.join("crops")).unwrap();
        for n in ["a", "b", "c", "d"] {
            RgbImage::from_pixel(60, 12, image::Rgb([200, 100, 40])).save(dir.join("crops").join(format!("{n}.png"))).unwrap();
        }
        let csv = "image,text,photo,date,how\n\
crops/a.png,? 7 16 '98,C:\\scans\\a.jpg,1998-07-16,check\n\
crops/b.png,? 7 17 '98,C:\\scans\\b.jpg,1998-07-17,loose\n\
crops/c.png,7 18 '98,C:\\scans\\c.jpg,1998-07-18,read\n\
old.png,? 1 2 '03,,,\n\
crops/d.png,? 7 19 '98,C:\\scans\\d.jpg,1998-07-19,marked\n";
        std::fs::write(dir.join(CSV), csv).unwrap();
        let bx = |photo: &str, how: &str| boxes::BoxRow {
            photo: photo.to_string(),
            width: 1800,
            height: 1200,
            rect: Rect::new(10, 10, 60, 12),
            rotation: 0,
            how: how.to_string(),
            date: "1998-07-16".to_string(),
        };
        boxes::upsert(&dir, "C:\\scans\\a.jpg", Some(bx("C:\\scans\\a.jpg", "check"))).unwrap();
        boxes::upsert(&dir, "C:\\scans\\b.jpg", Some(bx("C:\\scans\\b.jpg", "loose"))).unwrap();
        boxes::upsert(&dir, "C:\\scans\\d.jpg", Some(bx("C:\\scans\\d.jpg", "marked"))).unwrap();
        dir
    }

    #[test]
    fn crops_waiting_for_a_look_are_listed_and_what_you_accept_goes_into_training() {
        let dir = waiting("accept");
        let list = pending_in(&dir, 10);
        // a, b and d wait; c is already fine and old.png is not one of the app's crops
        assert_eq!(list.total, 3);
        assert_eq!(list.items.iter().map(|p| p.image.as_str()).collect::<Vec<_>>(), vec!["crops/a.png", "crops/b.png", "crops/d.png"]);
        assert_eq!(list.items[0].text, "7 16 '98");
        assert_eq!(list.items[0].name, "a.jpg");
        assert!(list.items[0].data_url.starts_with("data:image/png;base64,"));
        assert!(!list.items[0].why.is_empty());
        let few = pending_in(&dir, 2);
        assert_eq!((few.total, few.items.len()), (3, 2));

        // not accepted: a label that is not a date, a name outside the crops folder, a crop that is not waiting
        assert!(resolve_in(&dir, "crops/a.png", true, Some("hello")).is_err());
        assert!(resolve_in(&dir, "../labels.csv", false, None).is_err());
        assert!(resolve_in(&dir, "old.png", true, None).is_err());
        assert!(resolve_in(&dir, "crops/c.png", true, None).is_err());
        assert_eq!(pending_in(&dir, 10).total, 3, "nothing changed");

        resolve_in(&dir, "crops/a.png", true, Some("7 16'98")).unwrap(); // edited, tidied
        resolve_in(&dir, "crops/b.png", true, None).unwrap(); // as the app wrote it
        resolve_in(&dir, "crops/d.png", true, None).unwrap();
        assert_eq!(pending_in(&dir, 10).total, 0);

        let rows = ember_core::learn::data::read_rows(&dir).unwrap();
        let get = |n: &str| rows.iter().find(|r| r.image.ends_with(n)).unwrap();
        assert_eq!((get("a.png").text.as_str(), get("a.png").how.as_str()), ("7 16 '98", "checked"));
        assert_eq!((get("b.png").text.as_str(), get("b.png").how.as_str()), ("7 17 '98", "checked"));
        assert_eq!((get("d.png").text.as_str(), get("d.png").how.as_str()), ("7 19 '98", "marked"), "a box you drew keeps its weight");
        // the trainer would now use them: no leading ?, and 'checked' is not left out the way 'loose' is
        assert_eq!(ember_core::learn::data::weight_for("checked"), Some(1.0));
        assert_eq!(ember_core::learn::data::weight_for("loose"), None);
        assert!(rows.iter().all(|r| !r.text.starts_with('?') || r.image.ends_with("old.png")));
        assert_eq!(info_unsure(&dir), 1, "only the older hand-made row is still marked");

        // the finder's boxes: the ones you looked at are now trusted; the one you drew is as it was
        let bs = boxes::read(&dir).unwrap();
        let how = |n: &str| bs.iter().find(|b| b.photo.ends_with(n)).unwrap().how.clone();
        assert_eq!((how("a.jpg"), how("b.jpg"), how("d.jpg")), ("read".to_string(), "read".to_string(), "marked".to_string()));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// What the Settings page's number would be for this folder.
    fn info_unsure(dir: &Path) -> usize {
        std::fs::read_to_string(dir.join(CSV)).map(|t| t.lines().filter(|l| l.split(',').nth(1).map_or(false, |x| x.starts_with('?'))).count()).unwrap_or(0)
    }

    #[test]
    fn deleting_a_crop_removes_its_row_its_picture_and_a_box_the_app_was_unsure_about() {
        let dir = waiting("delete");
        resolve_in(&dir, "crops/a.png", false, None).unwrap(); // wrong spot; its box was unsure
        resolve_in(&dir, "crops/d.png", false, None).unwrap(); // the crop was off, but the box you drew stays
        assert!(!dir.join("crops").join("a.png").exists() && !dir.join("crops").join("d.png").exists());
        assert!(dir.join("crops").join("b.png").exists() && dir.join("crops").join("c.png").exists(), "others untouched");
        let left: Vec<String> = pending_in(&dir, 10).items.into_iter().map(|p| p.image).collect();
        assert_eq!(left, vec!["crops/b.png".to_string()]);
        let rows = ember_core::learn::data::read_rows(&dir).unwrap();
        assert!(rows.iter().all(|r| !r.image.ends_with("a.png") && !r.image.ends_with("d.png")));
        assert!(rows.iter().any(|r| r.image.ends_with("c.png")) && rows.iter().any(|r| r.image.ends_with("old.png")));
        let bs = boxes::read(&dir).unwrap();
        assert!(bs.iter().all(|b| !b.photo.ends_with("a.jpg")), "the unsure box is gone");
        assert!(bs.iter().any(|b| b.photo.ends_with("d.jpg") && b.how == "marked"), "the box you drew stays");
        // a picture that is already gone does not stop a row being deleted
        std::fs::remove_file(dir.join("crops").join("b.png")).unwrap();
        assert_eq!(pending_in(&dir, 10).items[0].data_url, "");
        resolve_in(&dir, "crops/b.png", false, None).unwrap();
        assert_eq!(pending_in(&dir, 10).total, 0);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
