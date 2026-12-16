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
//! * otherwise (you typed a different date) the reader may have cut the wrong place, so the label is
//!   the date in the stamp's order with a `?` in front (`how=check`).
//!   `train_stamps.py` leaves `?` rows out until you delete the `?` after a look.
//!
//! The box in `boxes.csv` carries the same `how`, and the finder's trainer uses only `marked`, `read` and
//! `enhanced` boxes.

use crate::services::logger;
use crate::state::{AppState, PhotoRecord, ReviewStatus};
use chrono::Datelike;
use ember_core::learn::boxes;
use ember_core::{upright_crop, Corner, EngineOptions, Reading, Rect};
use image::{ImageFormat, RgbImage};
use serde::Serialize;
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
            load(&state, &rec).and_then(|img| save_one(Path::new(&folder), &rec, &img, &engine).map(|_| ()))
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
    let mut res = SaveAllResult::default();
    for rec in &recs {
        if rec.analysis.as_ref().and_then(|a| a.best.as_ref()).is_none() {
            res.without_stamp += 1;
            continue;
        }
        let outcome = ember_core::load_rgb(Path::new(&rec.path))
            .map_err(|e| e.to_string())
            .and_then(|img| save_one(Path::new(&folder), rec, &img, &engine));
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
        if res.unsure > 0 { format!(" ({} marked ? to look at)", res.unsure) } else { String::new() },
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
                if r.get(1).map(|t| t.contains('?')).unwrap_or(false) {
                    unsure += 1;
                }
            }
        }
    }
    TrainingInfo { enabled: s.training.enabled, folder, rows, unsure }
}

/// The row for `boxes.csv`: where on the whole photo the stamp is, in the photo's own pixels.
/// `None` when the box is too small or not on the photo (nothing sensible to learn from).
fn box_row(rec: &PhotoRecord, img: &RgbImage, best: &Reading, how: &str, date: &str) -> Option<boxes::BoxRow> {
    let row = boxes::BoxRow {
        photo: rec.path.clone(),
        width: img.width(),
        height: img.height(),
        rect: best.stamp.clamp_to(img.width(), img.height()),
        rotation: best.rotation,
        how: how.to_string(),
        date: date.to_string(),
    };
    row.valid().then_some(row)
}

fn save_one(folder: &Path, rec: &PhotoRecord, img: &RgbImage, engine: &EngineOptions) -> Result<Saved, String> {
    let Some(date) = rec.date.as_deref() else { return Ok(Saved::NoStamp) };
    let Some(best) = rec.analysis.as_ref().and_then(|a| a.best.as_ref()) else {
        // Nowhere to cut: drop an older crop of this photo, if there is one.
        remove_one(folder, rec)?;
        return Ok(Saved::NoStamp);
    };
    let print_long = rec.analysis.as_ref().map(|a| a.print_rect.w.max(a.print_rect.h) as f32).unwrap_or(0.0);
    let (text, how) = label(date, best, engine, print_long, rec.enhanced.is_some())
        .ok_or_else(|| format!("{date} is not a date"))?;
    let crop = cut(img, best.stamp, best.rotation);
    if crop.width() < 8 || crop.height() < 8 {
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
    boxes::upsert(folder, &rec.path, box_row(rec, img, best, how, date))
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

/// The stamp row with a small margin, turned upright - the same kind of cut the reader is given.
fn cut(img: &RgbImage, stamp: Rect, rotation: u16) -> RgbImage {
    let digit = stamp.w.min(stamp.h).max(1);
    let pad = ((digit as f32) * 0.35).round() as u32;
    let rect = Rect::new(stamp.x.saturating_sub(pad), stamp.y.saturating_sub(pad), stamp.w + 2 * pad, stamp.h + 2 * pad)
        .clamp_to(img.width(), img.height());
    upright_crop(img, rect, rotation)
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
/// it is held back for a look. A box you drew yourself is always taken as it is.
fn is_loose(best: &Reading, engine: &EngineOptions, print_long: f32) -> bool {
    if print_long <= 0.0 || matches!(best.corner, Corner::Custom) {
        return false;
    }
    let expected = print_long * engine.digit_height.clamp(0.005, 0.1);
    // The row's height is the box's width when the photo had to be turned a quarter to read it upright.
    let row_h = (if best.rotation == 90 || best.rotation == 270 { best.stamp.w } else { best.stamp.h }) as f32;
    row_h > 2.5 * expected || row_h < 0.35 * expected
}

/// The label for a confirmed `date` (`YYYY-MM-DD`) and the stamp the app found, and how sure it is.
/// `print_long` is the long side of the print in pixels (0 when unknown); `enhanced` is true when the reading
/// came from a brightened copy rather than the normal reader.
fn label(date: &str, best: &Reading, engine: &EngineOptions, print_long: f32, enhanced: bool) -> Option<(String, &'static str)> {
    let d = chrono::NaiveDate::parse_from_str(date, "%Y-%m-%d").ok()?;
    let read = clean(&best.text);
    // The text a stamp prints is the same whichever way its numbers are understood, so a reading that
    // can mean the confirmed date (as read, or with day and month swapped) is the exact label.
    let same = best.date.as_deref() == Some(date) || best.alternatives.iter().any(|a| a == date);
    if same && usable(&read) {
        return Some(if is_loose(best, engine, print_long) {
            (format!("? {read}"), "loose")
        } else if enhanced {
            (read, "enhanced")
        } else if matches!(best.corner, Corner::Custom) {
            // you drew this box round the stamp yourself
            (read, "marked")
        } else {
            (read, "read")
        });
    }
    Some((format!("? {}", build(d, best, engine, &read)), "check"))
}

/// Write the date the way this stamp prints it: its order, and leading zeros only if it uses them.
fn build(d: chrono::NaiveDate, best: &Reading, engine: &EngineOptions, read: &str) -> String {
    let from_reading = best.order.as_deref().map(|o| o.to_ascii_uppercase()).filter(|o| matches!(o.as_str(), "YMD" | "MDY" | "DMY"));
    // The date order setting ("auto" means the US order first).
    let order = from_reading.unwrap_or_else(|| match format!("{:?}", engine.date_order).to_ascii_lowercase().as_str() {
        "dmy" => "DMY".to_string(),
        "ymd" => "YMD".to_string(),
        _ => "MDY".to_string(),
    });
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
        assert_eq!(label("1998-07-15", &r, &engine(), 0.0, false), Some(("7 15 '98".into(), "read")));
    }

    #[test]
    fn a_box_you_drew_is_labelled_marked() {
        let r = reading("7 15 '98", Some("1998-07-15"), Some("MDY"), "custom");
        assert_eq!(label("1998-07-15", &r, &engine(), 0.0, false), Some(("7 15 '98".into(), "marked")));
        // ...but a different date than you confirmed still needs a look
        assert_eq!(label("1998-07-16", &r, &engine(), 0.0, false), Some(("? 7 16 '98".into(), "check")));
    }

    #[test]
    fn a_typed_date_follows_the_stamp_order_and_needs_a_look() {
        let r = reading("'98 7 1", Some("1998-07-01"), Some("YMD"), "bottom-right");
        assert_eq!(label("1998-07-15", &r, &engine(), 0.0, false), Some(("? '98 7 15".into(), "check")));
        let z = reading("'98 07 01", None, Some("YMD"), "bottom-right");
        assert_eq!(label("1998-07-15", &z, &engine(), 0.0, false), Some(("? '98 07 15".into(), "check")));
    }

    #[test]
    fn a_loose_box_is_held_back_but_a_row_a_sideways_row_and_your_own_box_are_not() {
        // 1800 px long edge x 2% = a digit row about 36 px high.
        let m = |w, h, rot, corner| reading_box("7 15 '98", Some("1998-07-15"), Some("MDY"), corner, w, h, rot);
        assert_eq!(label("1998-07-15", &m(400, 36, 0, "bottom-right"), &engine(), 1800.0, false), Some(("7 15 '98".into(), "read")));
        assert_eq!(label("1998-07-15", &m(400, 100, 0, "bottom-right"), &engine(), 1800.0, false), Some(("? 7 15 '98".into(), "loose")));
        assert_eq!(label("1998-07-15", &m(400, 8, 0, "bottom-right"), &engine(), 1800.0, false), Some(("? 7 15 '98".into(), "loose")));
        // Turned a quarter: the row's height is the box's width.
        assert_eq!(label("1998-07-15", &m(36, 400, 90, "right-top"), &engine(), 1800.0, false), Some(("7 15 '98".into(), "read")));
        assert_eq!(label("1998-07-15", &m(100, 400, 270, "right-top"), &engine(), 1800.0, false), Some(("? 7 15 '98".into(), "loose")));
        // A box you drew yourself is taken as it is.
        assert_eq!(label("1998-07-15", &m(400, 100, 0, "custom"), &engine(), 1800.0, false), Some(("7 15 '98".into(), "marked")));
        // Unknown print size: nothing to compare with.
        assert_eq!(label("1998-07-15", &m(400, 100, 0, "bottom-right"), &engine(), 0.0, false), Some(("7 15 '98".into(), "read")));
    }

    #[test]
    fn a_date_read_from_a_brightened_copy_is_labelled_enhanced_and_a_different_one_needs_a_look() {
        let r = reading("7 15 '98", Some("1998-07-15"), Some("MDY"), "custom");
        assert_eq!(label("1998-07-15", &r, &engine(), 1800.0, true), Some(("7 15 '98".into(), "enhanced")));
        // The same reading, normally read, in a box you drew: how=marked.
        assert_eq!(label("1998-07-15", &r, &engine(), 1800.0, false), Some(("7 15 '98".into(), "marked")));
        // You confirmed a different date than the brightened copy read: the existing "check" path (a ?).
        assert_eq!(label("1998-07-16", &r, &engine(), 1800.0, true), Some(("? 7 16 '98".into(), "check")));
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
}
