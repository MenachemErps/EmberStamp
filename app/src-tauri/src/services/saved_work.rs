//! Remembering the work you did in Review, so reading a folder again does not throw it away.
//!
//! Until now the list of photos - with the dates you confirmed, the photos you left undated and the turns you gave -
//! lived only in memory: reading a folder again (or closing the program before saving dated copies) lost all of it.
//!
//! What is kept, in `work.jsonl` in the config folder, one line per change, newest line per photo wins:
//! * the photo's path (lower-cased, forward slashes), its size and its modified time - so a file that has changed since is
//!   never restored onto. The time is kept to the nanosecond (`mtime_ns`) as well as in whole seconds (`mtime`): a photo
//!   replaced by another file of the same size within the same second would otherwise still match. Lines written before
//!   `mtime_ns` existed have only the seconds, and are compared by those;
//! * your decision: `confirmed` with its date, or `skipped` (left without a date), and/or the turn you gave it by hand.
//! Nothing else: not what the reader read, not what the AI said. A photo you had not decided about is read fresh, so a
//! better reader or new settings still help it.
//!
//! How it is used (the owner chose "ask each time, with an off option"):
//! * Every change to a photo goes through `AppState::update_record*`; when the photo's *decision* changed there, [`record`]
//!   writes a line. So set-date, confirm, a turn, and a decision undone by a re-read are all remembered, with no command having
//!   to remember to do it. A fresh scan does not change decisions, so it writes nothing.
//! * When a folder has been read, the window asks [`check`]: are there remembered decisions for photos in this list? If so it
//!   offers to bring them back; [`restore`] does it. A photo you have already decided about in this session keeps what you
//!   decided (your decision always wins).
//! * The switch in Settings > Your work turns remembering AND offering off ([`set_off`]). What was kept stays until you
//!   press *Forget* ([`forget_all`]).
//!
//! The file is only ever appended to (a crash can at worst lose the last line), and compacted atomically when it has
//! grown to more than twice what it holds.

use super::{consensus, logger};
use crate::state::{AppState, DateSource, PhotoRecord, ReviewStatus, RotationSource};
use ember_core::learn::registry;
use serde::Serialize;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::io::Write;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;
use std::time::UNIX_EPOCH;
use tauri::{AppHandle, Manager};

pub const FILE: &str = "work.jsonl";
const MODE_FILE: &str = "work_mode.txt";

/// Remembering is switched off (read from `work_mode.txt` at start-up, and when the switch is used).
static OFF: AtomicBool = AtomicBool::new(false);
/// One writer of `work.jsonl` at a time.
static LOCK: Mutex<()> = Mutex::new(());

/// What the window is told: how many photos have remembered work that could be brought back.
#[derive(Debug, Clone, Serialize, PartialEq, Eq, Default)]
#[serde(rename_all = "camelCase")]
pub struct Offer {
    /// Photos with something to bring back.
    pub total: usize,
    pub confirmed: usize,
    pub skipped: usize,
    pub turned: usize,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WorkStatus {
    pub off: bool,
    /// Photos with a remembered decision.
    pub saved: usize,
}

/// The part of a photo that is YOUR decision.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Decision {
    pub status: Option<&'static str>,
    pub date: Option<String>,
    pub rotation: Option<u16>,
}

pub fn decision_of(r: &PhotoRecord) -> Decision {
    let status = match r.status {
        ReviewStatus::Confirmed if r.date.is_some() => Some("confirmed"),
        ReviewStatus::Skipped => Some("skipped"),
        _ => None,
    };
    let date = if status == Some("confirmed") { r.date.clone() } else { None };
    let rotation = if r.rotation_by == RotationSource::Manual { Some(r.rotation) } else { None };
    Decision { status, date, rotation }
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Entry {
    size: u64,
    /// Modified time, whole seconds.
    mtime: u64,
    /// Modified time, nanoseconds (`None` for a line written before it was kept: such a line is compared by `mtime` alone).
    mtime_ns: Option<u64>,
    status: Option<String>,
    date: Option<String>,
    rotation: Option<u16>,
}

impl Entry {
    fn decided(&self) -> bool {
        self.status.is_some() || self.rotation.is_some()
    }

    /// Is the file the one this was remembered for? Same size, same modified time - to the nanosecond when that was kept.
    fn is_for(&self, now: &Stamp) -> bool {
        self.size == now.size && self.mtime == now.secs && self.mtime_ns.map_or(true, |n| n == now.nanos)
    }
}

/// A photo's path in a form that is the same however it was written (slashes, capital letters).
fn key(path: &str) -> String {
    path.trim().replace('\\', "/").to_lowercase()
}

/// What a file looks like now: its size and its modified time.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Stamp {
    size: u64,
    /// Whole seconds since 1970.
    secs: u64,
    /// Nanoseconds since 1970.
    nanos: u64,
}

/// Size and modified time of a file now, or `None` when it cannot be read.
fn stamp(path: &str) -> Option<Stamp> {
    let m = std::fs::metadata(path).ok()?;
    let t = m.modified().ok()?.duration_since(UNIX_EPOCH).ok()?;
    Some(Stamp { size: m.len(), secs: t.as_secs(), nanos: u64::try_from(t.as_nanos()).ok()? })
}

fn read_off(dir: &Path) -> bool {
    std::fs::read_to_string(dir.join(MODE_FILE)).map(|t| t.trim() == "off").unwrap_or(false)
}

/// Read the saved choice at start-up.
pub fn init(dir: &Path) {
    OFF.store(read_off(dir), Ordering::SeqCst);
}

pub fn is_off() -> bool {
    OFF.load(Ordering::SeqCst)
}

/// Switch remembering (and offering) off or on. What was kept stays.
pub fn set_off(dir: &Path, off: bool) -> Result<(), String> {
    std::fs::create_dir_all(dir).map_err(|e| format!("could not save the choice: {e}"))?;
    registry::atomic_write(&dir.join(MODE_FILE), if off { b"off" } else { b"ask" })?;
    OFF.store(off, Ordering::SeqCst);
    Ok(())
}

fn append(dir: &Path, line: &Value) {
    let _guard = LOCK.lock().unwrap_or_else(|e| e.into_inner());
    if std::fs::create_dir_all(dir).is_err() {
        return;
    }
    let mut text = line.to_string();
    text.push('\n');
    let wrote = std::fs::OpenOptions::new().create(true).append(true).open(dir.join(FILE)).and_then(|mut f| f.write_all(text.as_bytes()));
    if let Err(e) = wrote {
        logger::write(1, &format!("saved review work: could not write ({e})"));
    }
}

/// Remember this photo's decision as it is now (called when it changed). Does nothing when remembering is off or the
/// file cannot be read (then there is nothing to tell it apart from later).
pub fn record(dir: &Path, rec: &PhotoRecord) {
    if is_off() {
        return;
    }
    let Some(now) = stamp(&rec.path) else { return };
    let d = decision_of(rec);
    append(
        dir,
        &json!({ "p": key(&rec.path), "size": now.size, "mtime": now.secs, "mtime_ns": now.nanos, "status": d.status, "date": d.date, "rotation": d.rotation }),
    );
}

/// Every line of the file folded into the newest state per photo, and how many lines there were.
fn load(dir: &Path) -> (HashMap<String, Entry>, usize) {
    let Ok(text) = std::fs::read_to_string(dir.join(FILE)) else { return (HashMap::new(), 0) };
    let mut map: HashMap<String, Entry> = HashMap::new();
    let mut lines = 0usize;
    for line in text.lines() {
        let Ok(v) = serde_json::from_str::<Value>(line) else { continue };
        let Some(p) = v.get("p").and_then(|p| p.as_str()) else { continue };
        lines += 1;
        let status = v.get("status").and_then(|x| x.as_str()).filter(|s| *s == "confirmed" || *s == "skipped").map(|s| s.to_string());
        let date = v.get("date").and_then(|x| x.as_str()).map(|s| s.to_string());
        // a confirmed photo without a date is not a decision anyone made
        let status = if status.as_deref() == Some("confirmed") && date.is_none() { None } else { status };
        let rotation = v.get("rotation").and_then(|x| x.as_u64()).filter(|r| *r < 360 && *r % 90 == 0).map(|r| r as u16);
        map.insert(
            p.to_string(),
            Entry {
                size: v.get("size").and_then(|x| x.as_u64()).unwrap_or(0),
                mtime: v.get("mtime").and_then(|x| x.as_u64()).unwrap_or(0),
                mtime_ns: v.get("mtime_ns").and_then(|x| x.as_u64()),
                status,
                date,
                rotation,
            },
        );
    }
    (map, lines)
}

/// Rewrite the file with one line per photo that still has a decision, when it has grown past twice that. Done under
/// the writer's lock, from a fresh read, so a line added meanwhile is not lost.
fn compact(dir: &Path) {
    let _guard = LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let (map, lines) = load(dir);
    if lines <= map.len() * 2 + 200 {
        return;
    }
    let mut out = String::new();
    for (p, e) in map.iter().filter(|(_, e)| e.decided()) {
        out.push_str(
            &json!({ "p": p, "size": e.size, "mtime": e.mtime, "mtime_ns": e.mtime_ns, "status": e.status, "date": e.date, "rotation": e.rotation }).to_string(),
        );
        out.push('\n');
    }
    if let Err(e) = registry::atomic_write(&dir.join(FILE), out.as_bytes()) {
        logger::write(1, &format!("saved review work: could not tidy the file ({e})"));
    }
}

/// What would change on this photo: (its date decision, its turn). A decision made this session is never overwritten.
fn plan(e: &Entry, r: &PhotoRecord) -> (bool, bool) {
    let status = e.status.is_some() && !matches!(r.status, ReviewStatus::Confirmed | ReviewStatus::Skipped);
    let turn = e.rotation.is_some() && r.rotation_by != RotationSource::Manual;
    (status, turn)
}

struct Cand {
    id: usize,
    path: String,
    entry: Entry,
    status: bool,
    turn: bool,
}

/// The photos in the list that have something remembered that would change them. The file is not touched here (that
/// can be slow, and the list is locked meanwhile).
fn candidates(state: &AppState, map: &HashMap<String, Entry>) -> Vec<Cand> {
    let Ok(recs) = state.records.lock() else { return Vec::new() };
    recs.iter()
        .filter_map(|r| {
            let e = map.get(&key(&r.path))?;
            if !e.decided() {
                return None;
            }
            let (status, turn) = plan(e, r);
            if !status && !turn {
                return None;
            }
            Some(Cand { id: r.id, path: r.path.clone(), entry: e.clone(), status, turn })
        })
        .collect()
}

impl Offer {
    fn add(&mut self, c: &Cand) {
        self.total += 1;
        if c.status {
            match c.entry.status.as_deref() {
                Some("confirmed") => self.confirmed += 1,
                Some("skipped") => self.skipped += 1,
                _ => {}
            }
        }
        if c.turn {
            self.turned += 1;
        }
    }
}

/// Is there remembered work that could be brought back onto the photos in the list now? `None` when not (or when it is
/// switched off).
pub fn check(state: &AppState) -> Option<Offer> {
    if is_off() {
        return None;
    }
    compact(&state.config_dir);
    let (map, _) = load(&state.config_dir);
    if map.is_empty() {
        return None;
    }
    let mut offer = Offer::default();
    for c in candidates(state, &map) {
        // a file that has changed since is left alone
        if !stamp(&c.path).map_or(false, |now| c.entry.is_for(&now)) {
            continue;
        }
        offer.add(&c);
    }
    (offer.total > 0).then_some(offer)
}

/// Put the remembered decisions back on the photos in the list. A photo you have already decided about in this session
/// keeps your newer decision; a photo whose file has changed is left alone.
fn restore_into(state: &AppState) -> Result<Offer, String> {
    let (map, _) = load(&state.config_dir);
    let mut done = Offer::default();
    for c in candidates(state, &map) {
        if !stamp(&c.path).map_or(false, |now| c.entry.is_for(&now)) {
            continue;
        }
        let e = c.entry.clone();
        let mut applied = (false, false);
        let res = state.update_record_if(c.id, &c.path, |r| {
            // looked at again here: it may have been decided since the list was read
            let (status, turn) = plan(&e, r);
            if status {
                match e.status.as_deref() {
                    Some("confirmed") => {
                        // Where the date came from is only "you typed it" when it is not the date the photo already has. Confirming
                        // does the same (`set_date`): pressing Enter on the reader's own date leaves its source as the reader.
                        // Without this, a photo brought back would be left out of "Learn from my confirmed photos", which only
                        // counts dates the reader read.
                        if r.date != e.date {
                            r.source = DateSource::Manual;
                        }
                        r.date = e.date.clone();
                        r.status = ReviewStatus::Confirmed;
                    }
                    Some("skipped") => {
                        r.date = None;
                        r.source = DateSource::None;
                        r.status = ReviewStatus::Skipped;
                    }
                    _ => {}
                }
                r.suggested = None;
                r.swapped = false;
                r.note = None;
            }
            if turn {
                if let Some(rot) = e.rotation {
                    r.rotation = ember_core::norm_rotation(rot as i32);
                    r.rotation_by = RotationSource::Manual;
                }
            }
            applied = (status, turn);
        });
        if res.is_ok() && (applied.0 || applied.1) {
            done.add(&Cand { id: c.id, path: c.path.clone(), entry: c.entry.clone(), status: applied.0, turn: applied.1 });
        }
    }
    Ok(done)
}

/// Bring the remembered work back (after you said yes). The neighbours' notes are refreshed, since dates changed.
pub fn restore(app: &AppHandle) -> Result<Offer, String> {
    let state = app.state::<AppState>();
    if is_off() {
        return Err("Remembering review work is switched off in Settings.".to_string());
    }
    if state.scanning.load(Ordering::SeqCst) {
        return Err("Wait for the folder to finish reading first.".to_string());
    }
    let done = restore_into(&state)?;
    logger::write(1, &format!("saved review work: brought back {} photos ({} dates, {} left undated, {} turns)", done.total, done.confirmed, done.skipped, done.turned));
    consensus::refresh(app);
    Ok(done)
}

/// How many photos have a remembered decision, and whether remembering is off.
pub fn status(dir: &Path) -> WorkStatus {
    let (map, _) = load(dir);
    WorkStatus { off: is_off(), saved: map.values().filter(|e| e.decided()).count() }
}

/// Forget everything that was kept.
pub fn forget_all(dir: &Path) -> Result<(), String> {
    let _guard = LOCK.lock().unwrap_or_else(|e| e.into_inner());
    std::fs::create_dir_all(dir).map_err(|e| format!("could not forget: {e}"))?;
    registry::atomic_write(&dir.join(FILE), b"")
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn temp(tag: &str) -> PathBuf {
        let nanos = std::time::SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0);
        let d = std::env::temp_dir().join(format!("ember-work-{tag}-{}-{nanos}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    fn photo(dir: &Path, name: &str, body: &[u8]) -> String {
        let p = dir.join(name);
        std::fs::write(&p, body).unwrap();
        p.to_string_lossy().to_string()
    }

    fn lines(dir: &Path) -> usize {
        std::fs::read_to_string(dir.join(FILE)).unwrap_or_default().lines().count()
    }

    fn state_with(dir: &Path, paths: &[String]) -> AppState {
        let st = AppState::load(dir.to_path_buf());
        *st.records.lock().unwrap() = paths.iter().enumerate().map(|(i, p)| PhotoRecord::new(i, PathBuf::from(p))).collect();
        st
    }

    #[test]
    fn your_decision_is_the_part_of_a_photo_that_is_kept() {
        let mut r = PhotoRecord::new(0, PathBuf::from("a.jpg"));
        assert_eq!(decision_of(&r), Decision { status: None, date: None, rotation: None });
        r.status = ReviewStatus::Confirmed;
        r.date = Some("1998-07-15".into());
        assert_eq!(decision_of(&r).status, Some("confirmed"));
        assert_eq!(decision_of(&r).date.as_deref(), Some("1998-07-15"));
        // the reader's own reading of the photo is not a decision
        r.status = ReviewStatus::Ok;
        assert_eq!(decision_of(&r).status, None);
        r.status = ReviewStatus::Skipped;
        r.date = None;
        assert_eq!(decision_of(&r).status, Some("skipped"));
        // a turn the program made is not yours; one you made is
        r.rotation = 90;
        r.rotation_by = RotationSource::Stamp;
        assert_eq!(decision_of(&r).rotation, None);
        r.rotation_by = RotationSource::Manual;
        assert_eq!(decision_of(&r).rotation, Some(90));
    }

    #[test]
    fn a_line_is_written_only_when_a_decision_changes() {
        let dir = temp("lines");
        let a = photo(&dir, "a.jpg", b"aaaa");
        let st = state_with(&dir, &[a]);
        st.update_record(0, |r| {
            r.status = ReviewStatus::Confirmed;
            r.date = Some("1998-07-15".into());
        })
        .unwrap();
        assert_eq!(lines(&dir), 1);
        // something that is not a decision
        st.update_record(0, |r| r.exported_to = Some("x".into())).unwrap();
        assert_eq!(lines(&dir), 1);
        // a turn you made
        st.update_record(0, |r| {
            r.rotation = 90;
            r.rotation_by = RotationSource::Manual;
        })
        .unwrap();
        assert_eq!(lines(&dir), 2);
        // a re-read took the confirmation away: that is remembered too (as a turn only)
        st.update_record(0, |r| r.status = ReviewStatus::Check).unwrap();
        assert_eq!(lines(&dir), 3);
        let (map, _) = load(&dir);
        let e = map.get(&key(&st.record(0).unwrap().path)).unwrap();
        assert_eq!((e.status.clone(), e.rotation), (None, Some(90)));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_new_folder_read_does_not_touch_what_was_kept() {
        let dir = temp("fresh");
        let a = photo(&dir, "a.jpg", b"aaaa");
        let st = state_with(&dir, &[a.clone()]);
        st.update_record(0, |r| {
            r.status = ReviewStatus::Confirmed;
            r.date = Some("1998-07-15".into());
        })
        .unwrap();
        // the folder is read again: a fresh list, and the scanner replaces each record with its own reading
        *st.records.lock().unwrap() = vec![PhotoRecord::new(0, PathBuf::from(&a))];
        st.update_record(0, |r| {
            r.analysis = None;
            r.status = ReviewStatus::Check;
        })
        .unwrap();
        assert_eq!(lines(&dir), 1, "nothing was written by the fresh read");
        let (map, _) = load(&dir);
        assert_eq!(map.values().filter(|e| e.decided()).count(), 1);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_work_is_offered_and_brought_back_and_your_newer_decision_wins() {
        let dir = temp("restore");
        let a = photo(&dir, "a.jpg", b"aaaa");
        let b = photo(&dir, "b.jpg", b"bbbb");
        let c = photo(&dir, "c.jpg", b"cccc");
        let d = photo(&dir, "d.jpg", b"dddd");
        let st = state_with(&dir, &[a.clone(), b.clone(), c.clone(), d.clone()]);
        st.update_record(0, |r| {
            r.status = ReviewStatus::Confirmed;
            r.date = Some("1998-07-15".into());
        })
        .unwrap();
        st.update_record(1, |r| {
            r.status = ReviewStatus::Skipped;
            r.date = None;
        })
        .unwrap();
        st.update_record(2, |r| {
            r.rotation = 270;
            r.rotation_by = RotationSource::Manual;
        })
        .unwrap();
        // photo d was never decided about: nothing kept for it
        assert_eq!(status(&dir).saved, 3);

        // the folder is read again
        *st.records.lock().unwrap() = [&a, &b, &c, &d].iter().enumerate().map(|(i, p)| PhotoRecord::new(i, PathBuf::from(p.as_str()))).collect();
        // ...and you already decided about photo a in this session, differently
        st.update_record(0, |r| {
            r.status = ReviewStatus::Confirmed;
            r.date = Some("2001-01-02".into());
        })
        .unwrap();
        // ...and photo b's file has changed on disk since
        std::fs::write(&b, b"bbbb-changed").unwrap();

        let offer = check(&st).expect("something to bring back");
        assert_eq!(offer, Offer { total: 1, confirmed: 0, skipped: 0, turned: 1 }, "only photo c: a was decided now, b changed");

        let done = restore_into(&st).unwrap();
        assert_eq!(done, offer);
        assert_eq!(st.record(0).unwrap().date.as_deref(), Some("2001-01-02"), "your newer decision won");
        assert_eq!(st.record(1).unwrap().status, ReviewStatus::Pending, "a changed file is left alone");
        let rc = st.record(2).unwrap();
        assert_eq!((rc.rotation, rc.rotation_by), (270, RotationSource::Manual));
        assert_eq!(st.record(3).unwrap().status, ReviewStatus::Pending);
        // nothing left to offer
        assert!(check(&st).is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A photo replaced by another file of the SAME size within the same second looks the same to a size-and-seconds check.
    /// The modified time is kept to the nanosecond, so it is told apart.
    #[test]
    fn a_photo_replaced_within_the_same_second_is_not_restored_onto() {
        let dir = temp("subsecond");
        let a = photo(&dir, "a.jpg", b"aaaa");
        let st = state_with(&dir, &[a.clone()]);
        st.update_record(0, |r| {
            r.status = ReviewStatus::Confirmed;
            r.date = Some("1998-07-15".into());
        })
        .unwrap();
        // the folder is read again; the file has not changed, so the work is offered
        *st.records.lock().unwrap() = vec![PhotoRecord::new(0, PathBuf::from(&a))];
        assert!(check(&st).is_some(), "an unchanged file is offered");

        // the file is replaced by another of the same size a millisecond later
        let before = std::fs::metadata(&a).unwrap().modified().unwrap();
        let f = std::fs::OpenOptions::new().write(true).open(&a).unwrap();
        f.set_modified(before + std::time::Duration::from_millis(1)).unwrap();
        drop(f);
        assert_eq!(std::fs::metadata(&a).unwrap().len(), 4, "the same size");
        assert!(check(&st).is_none(), "a file changed within the same second is not offered");
        let done = restore_into(&st).unwrap();
        assert_eq!(done.total, 0, "and nothing is put back on it");
        assert_eq!(st.record(0).unwrap().status, ReviewStatus::Pending);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Lines written before the nanoseconds were kept have only the seconds: they must still match their unchanged file.
    #[test]
    fn a_line_from_before_the_nanoseconds_were_kept_is_compared_by_the_seconds() {
        let dir = temp("legacy");
        let a = photo(&dir, "a.jpg", b"aaaa");
        let now = stamp(&a).unwrap();
        let line = json!({ "p": key(&a), "size": now.size, "mtime": now.secs, "status": "confirmed", "date": "1998-07-15", "rotation": null });
        std::fs::write(dir.join(FILE), format!("{line}\n")).unwrap();
        let (map, _) = load(&dir);
        assert_eq!(map.get(&key(&a)).unwrap().mtime_ns, None, "an old line has no nanoseconds");
        let st = state_with(&dir, &[a.clone()]);
        assert!(check(&st).is_some(), "an old line still matches its unchanged file");
        // a different size does not match, as before
        std::fs::write(&a, b"aaaa-changed").unwrap();
        assert!(check(&st).is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn confirmed_and_skipped_photos_come_back_as_they_were() {
        let dir = temp("back");
        let a = photo(&dir, "a.jpg", b"aaaa");
        let b = photo(&dir, "b.jpg", b"bbbb");
        let st = state_with(&dir, &[a.clone(), b.clone()]);
        st.update_record(0, |r| {
            r.status = ReviewStatus::Confirmed;
            r.date = Some("1998-07-15".into());
            r.source = DateSource::Manual;
        })
        .unwrap();
        st.update_record(1, |r| {
            r.status = ReviewStatus::Skipped;
            r.date = None;
        })
        .unwrap();
        *st.records.lock().unwrap() = vec![PhotoRecord::new(0, PathBuf::from(&a)), PhotoRecord::new(1, PathBuf::from(&b))];
        let done = restore_into(&st).unwrap();
        assert_eq!((done.total, done.confirmed, done.skipped), (2, 1, 1));
        let ra = st.record(0).unwrap();
        assert_eq!((ra.status, ra.date.as_deref(), ra.source), (ReviewStatus::Confirmed, Some("1998-07-15"), DateSource::Manual));
        let rb = st.record(1).unwrap();
        assert_eq!((rb.status, rb.date.clone()), (ReviewStatus::Skipped, None));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Pressing Enter on the date the reader read leaves its source as the reader, and "Learn from my confirmed photos" only counts
    /// those. A photo brought back must be the same: it was left out before, because every restored date was marked as typed.
    #[test]
    fn a_restored_date_the_reader_also_read_keeps_its_source_and_a_different_one_is_yours() {
        let dir = temp("source");
        let a = photo(&dir, "a.jpg", b"aaaa");
        let b = photo(&dir, "b.jpg", b"bbbb");
        let st = state_with(&dir, &[a.clone(), b.clone()]);
        for (i, d) in [(0usize, "1998-07-15"), (1, "1999-01-02")] {
            st.update_record(i, |r| {
                r.status = ReviewStatus::Confirmed;
                r.date = Some(d.into());
            })
            .unwrap();
        }
        // read again: photo a is read as the date you confirmed, photo b is read as something else
        *st.records.lock().unwrap() = vec![PhotoRecord::new(0, PathBuf::from(&a)), PhotoRecord::new(1, PathBuf::from(&b))];
        st.update_record(0, |r| {
            r.date = Some("1998-07-15".into());
            r.source = DateSource::Stamp;
            r.status = ReviewStatus::Check;
        })
        .unwrap();
        st.update_record(1, |r| {
            r.date = Some("1998-07-16".into());
            r.source = DateSource::Stamp;
            r.status = ReviewStatus::Check;
        })
        .unwrap();
        restore_into(&st).unwrap();
        let ra = st.record(0).unwrap();
        assert_eq!((ra.status, ra.date.as_deref(), ra.source), (ReviewStatus::Confirmed, Some("1998-07-15"), DateSource::Stamp));
        let rb = st.record(1).unwrap();
        assert_eq!((rb.status, rb.date.as_deref(), rb.source), (ReviewStatus::Confirmed, Some("1999-01-02"), DateSource::Manual));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_damaged_line_is_skipped_and_a_long_file_is_tidied() {
        let dir = temp("tidy");
        // Two lines that count for nothing (not JSON; JSON with no photo in it), then 300 lines for one photo, then one line
        // each for three more: 303 lines that name a photo.
        let mut text = String::from("this is not json\n{\"x\":1}\n");
        for i in 0..300 {
            text.push_str(&format!("{{\"p\":\"c:/p/a.jpg\",\"size\":4,\"mtime\":{i},\"status\":\"confirmed\",\"date\":\"1998-07-15\",\"rotation\":null}}\n"));
        }
        text.push_str("{\"p\":\"c:/p/b.jpg\",\"size\":4,\"mtime\":1,\"status\":\"confirmed\",\"date\":null,\"rotation\":null}\n");
        text.push_str("{\"p\":\"c:/p/c.jpg\",\"size\":4,\"mtime\":1,\"status\":null,\"date\":null,\"rotation\":90}\n");
        text.push_str("{\"p\":\"c:/p/d.jpg\",\"size\":4,\"mtime\":1,\"status\":null,\"date\":null,\"rotation\":45}\n");
        std::fs::write(dir.join(FILE), text).unwrap();
        let (map, n) = load(&dir);
        assert_eq!(n, 303, "300 + b + c + d; the two lines that name no photo are not counted");
        assert_eq!(map.len(), 4);
        assert_eq!(map["c:/p/a.jpg"].mtime, 299, "the newest line wins");
        assert!(!map["c:/p/b.jpg"].decided(), "a confirmed photo with no date is not a decision");
        assert_eq!(map["c:/p/c.jpg"].rotation, Some(90));
        assert!(!map["c:/p/d.jpg"].decided(), "45 degrees is not a turn");
        compact(&dir);
        assert_eq!(lines(&dir), 2, "only the two photos that still have a decision are kept");
        let (after, _) = load(&dir);
        assert_eq!(after.len(), 2);
        assert_eq!(after["c:/p/a.jpg"].mtime, 299);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn forgetting_empties_it_and_the_choice_is_read_from_its_file() {
        let dir = temp("forget");
        let a = photo(&dir, "a.jpg", b"aaaa");
        let st = state_with(&dir, &[a]);
        st.update_record(0, |r| {
            r.status = ReviewStatus::Confirmed;
            r.date = Some("1998-07-15".into());
        })
        .unwrap();
        assert_eq!(status(&dir).saved, 1);
        forget_all(&dir).unwrap();
        assert_eq!(status(&dir).saved, 0);
        assert!(!read_off(&dir));
        std::fs::write(dir.join(MODE_FILE), "off").unwrap();
        assert!(read_off(&dir));
        std::fs::write(dir.join(MODE_FILE), "ask").unwrap();
        assert!(!read_off(&dir));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
