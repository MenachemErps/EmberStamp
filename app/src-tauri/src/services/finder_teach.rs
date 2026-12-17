//! Teaching the stamp finder from inside the app.
//!
//! The finder is the model that says where on a whole photo the date stamp is. The one built into the program is
//! Will Pike's, and it is always the default. This lets you teach a copy of it on your own confirmed photos, keeps
//! what comes out, and switches between it and the built-in one.
//!
//! The reader is trained in Rust (`services/teach.rs`); the finder cannot be, because it is a YOLO network and the
//! program has no machine-learning library. So the work is done by `tools/finder/teach_finder.py` (built into this
//! program and written next to your settings when a run starts), run with the Python on this PC. This file starts it,
//! shows its progress, stops it on request, and decides what to do with the result.
//!
//! Rules that hold throughout (the same as for the reader):
//! * nothing starts without a click, and one run at a time (never while a folder is being read or saved);
//! * your photos and the teaching folders are only ever read;
//! * a run that fails or is stopped changes nothing - the finder in use stays;
//! * a new finder only replaces the one in use BY ITSELF if the script found it clearly better on photos it never trained
//!   on, and this program can load and run it; the old one is kept, so going back is one click;
//! * a finder that was NOT clearly better is not thrown away: the script still exports it, and when this program can run
//!   it the window offers "Use it anyway" ([`keep_anyway`]). Nothing is switched on until that is pressed, and it works
//!   only until the next run starts (the file lives in the run's working folder);
//! * if a saved finder cannot be loaded when the app starts, the built-in one is used and the app carries on;
//! * the built-in finder is the default, and the one answering whenever your own finder fails on a photo.
//!
//! Files, in `<settings folder>/finder/`: `<id>.onnx` (what the program runs), `<id>.pt` (the weights the next run
//! can carry on from, when there are any), `<id>.json` (how it was made), `active.txt` (which one is in use; empty =
//! the built-in one), `teach_finder.py` and `run/` (the script and its working files).

use super::{logger, teach};
use crate::commands::export::EXPORTING;
use crate::state::AppState;
use ember_core::finder;
use ember_core::learn::{boxes, registry};
use serde::{Deserialize, Serialize};
use std::io::{BufRead, BufReader, Read};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use tauri::{AppHandle, Emitter, Manager};

/// The script, built into the program so it always matches this version.
const SCRIPT: &str = include_str!("../../../../tools/finder/teach_finder.py");

/// What the built-in finder is called in the window.
const BUILT_IN: &str = "Will Pike's finder (built into the program)";

/// Saved finders kept besides the one in use.
const KEEP_FINDERS: usize = 5;
/// The least photos with a stamp box that a run needs (the same numbers the script checks).
pub const MIN_TRAIN: usize = 60;
pub const MIN_HELD: usize = 20;
/// A finder file bigger than this is not one.
const MAX_FILE: u64 = 300 * 1024 * 1024;

static RUNNING: AtomicBool = AtomicBool::new(false);
static CANCEL: AtomicBool = AtomicBool::new(false);
/// Where the run is, and how the last one ended. The window only hears the events while the Settings page is on
/// screen, and a run takes long enough that you will go and review photos meanwhile; these are what it asks for
/// when it comes back.
static LAST_PROGRESS: Mutex<Option<Progress>> = Mutex::new(None);
static LAST_FINISHED: Mutex<Option<Finished>> = Mutex::new(None);

/// True while a finder run is going.
pub fn running() -> bool {
    RUNNING.load(Ordering::SeqCst)
}

/// Ask the run to stop (the Python program is ended; nothing is changed).
pub fn stop() {
    CANCEL.store(true, Ordering::SeqCst);
}

/// The window has shown how the last run ended; forget it.
pub fn dismiss() {
    if let Ok(mut g) = LAST_FINISHED.lock() {
        *g = None;
    }
}

/// Clears `RUNNING` when dropped - also if the run panics.
struct Busy;

impl Drop for Busy {
    fn drop(&mut self) {
        RUNNING.store(false, Ordering::SeqCst);
    }
}

// ------------------------------------------------------------------------------------------ files

fn root_of(config_dir: &Path) -> PathBuf {
    config_dir.join("finder")
}

fn onnx_path(root: &Path, id: &str) -> PathBuf {
    root.join(format!("{id}.onnx"))
}

fn pt_path(root: &Path, id: &str) -> PathBuf {
    root.join(format!("{id}.pt"))
}

fn meta_path(root: &Path, id: &str) -> PathBuf {
    root.join(format!("{id}.json"))
}

fn active_file(root: &Path) -> PathBuf {
    root.join("active.txt")
}

/// Ids are made here and nothing else is ever used in a path, whatever the window sends.
fn valid_id(id: &str) -> bool {
    !id.is_empty() && id.len() <= 64 && id.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
}

fn now_secs() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
struct Meta {
    id: String,
    /// Seconds since 1970.
    created: u64,
    /// The finder this one was taught from (empty = Will Pike's).
    parent: String,
    photos_trained: usize,
    photos_held: usize,
    map50_before: f32,
    map50_after: f32,
    recall_before: f32,
    recall_after: f32,
    /// Taught from Will Pike's finder again instead of carrying on from the one in use.
    from_original: bool,
    note: String,
}

/// The saved finder in use (`None` = the built-in one).
fn active(root: &Path) -> Option<String> {
    let text = std::fs::read_to_string(active_file(root)).ok()?;
    let id = text.trim();
    if valid_id(id) && onnx_path(root, id).is_file() {
        Some(id.to_string())
    } else {
        None
    }
}

fn set_active(root: &Path, id: Option<&str>) -> Result<(), String> {
    std::fs::create_dir_all(root).map_err(|e| format!("could not create {}: {e}", root.display()))?;
    registry::atomic_write(&active_file(root), id.unwrap_or("").as_bytes())
}

/// Every saved finder, newest first.
fn list(root: &Path) -> Vec<Meta> {
    let mut out: Vec<Meta> = Vec::new();
    if let Ok(rd) = std::fs::read_dir(root) {
        for e in rd.flatten() {
            let p = e.path();
            if p.extension().and_then(|x| x.to_str()) != Some("json") {
                continue;
            }
            let Ok(text) = std::fs::read_to_string(&p) else { continue };
            let Ok(m) = serde_json::from_str::<Meta>(&text) else { continue };
            if valid_id(&m.id) && onnx_path(root, &m.id).is_file() {
                out.push(m);
            }
        }
    }
    out.sort_by(|a, b| b.created.cmp(&a.created));
    out
}

/// Save a finder under a new id. The description is written last, so a half-saved one is never listed.
fn save(root: &Path, mut meta: Meta, onnx: &[u8], pt: Option<&Path>) -> Result<Meta, String> {
    std::fs::create_dir_all(root).map_err(|e| format!("could not create {}: {e}", root.display()))?;
    let created = now_secs();
    let mut id = format!("finder-{created}");
    let mut n = 1;
    while onnx_path(root, &id).exists() || meta_path(root, &id).exists() {
        n += 1;
        id = format!("finder-{created}-{n}");
    }
    meta.id = id.clone();
    meta.created = created;
    registry::atomic_write(&onnx_path(root, &id), onnx)?;
    if let Some(p) = pt {
        if let Err(e) = std::fs::copy(p, pt_path(root, &id)) {
            // not fatal: this finder just cannot be carried on from later
            logger::write(1, &format!("finder: the weights of {id} could not be kept ({e}); it can be used but not carried on from"));
        }
    }
    let json = serde_json::to_string_pretty(&meta).map_err(|e| e.to_string())?;
    registry::atomic_write(&meta_path(root, &id), json.as_bytes())?;
    Ok(meta)
}

fn remove_files(root: &Path, id: &str) {
    let _ = std::fs::remove_file(onnx_path(root, id));
    let _ = std::fs::remove_file(pt_path(root, id));
    let _ = std::fs::remove_file(meta_path(root, id));
}

/// Keep the newest `keep` finders (and the one in use, always); returns how many were removed.
fn prune(root: &Path, keep: usize) -> usize {
    let act = active(root);
    let mut removed = 0;
    for (i, m) in list(root).iter().enumerate() {
        if i >= keep && act.as_deref() != Some(m.id.as_str()) {
            remove_files(root, &m.id);
            removed += 1;
        }
    }
    removed
}

// ------------------------------------------------------------------------------------------ the finder in use

/// Put the finder that was in use before back (or the built-in one).
fn restore(root: &Path, prev: Option<&str>) {
    match prev.and_then(|p| std::fs::read(onnx_path(root, p)).ok()) {
        Some(bytes) => {
            if finder::install_override(&bytes).is_err() {
                finder::clear_override();
            }
        }
        None => finder::clear_override(),
    }
}

/// Make `id` the finder in use (`None` = the built-in one): loaded and tried first, then remembered, and put back
/// if remembering fails, so what is on disk and what the engine uses never disagree for long.
fn activate(root: &Path, id: Option<&str>, prev: Option<&str>) -> Result<(), String> {
    match id {
        Some(i) => {
            if !valid_id(i) {
                return Err("that is not a saved finder".to_string());
            }
            let bytes = std::fs::read(onnx_path(root, i)).map_err(|e| format!("could not read that finder: {e}"))?;
            finder::install_override(&bytes)?;
            if let Err(e) = set_active(root, Some(i)) {
                restore(root, prev);
                return Err(e);
            }
            Ok(())
        }
        None => {
            set_active(root, None)?;
            finder::clear_override();
            Ok(())
        }
    }
}

/// At start-up: switch to the saved finder that was in use. If it cannot be loaded, the built-in one is used and the
/// app starts as normal.
pub fn apply_active(config_dir: &Path) {
    let root = root_of(config_dir);
    let Some(id) = active(&root) else {
        finder::clear_override();
        return;
    };
    match std::fs::read(onnx_path(&root, &id)).map_err(|e| e.to_string()).and_then(|b| finder::install_override(&b)) {
        Ok(()) => logger::write(1, &format!("finder: using the finder you taught the app (saved as {id})")),
        Err(e) => {
            logger::write(1, &format!("finder: the finder saved as {id} could not be loaded ({e}); using the built-in finder"));
            let _ = set_active(&root, None);
            finder::clear_override();
        }
    }
}

/// Switch to a saved finder, or (`None`) back to the one built into the program.
pub fn use_finder(app: &AppHandle, id: Option<String>) -> Result<(), String> {
    if running() {
        return Err("Stop the finder run first.".to_string());
    }
    let state = app.state::<AppState>();
    if state.scanning.load(Ordering::SeqCst) {
        return Err("Wait for the folder to finish reading first.".to_string());
    }
    let root = root_of(&state.config_dir);
    let prev = active(&root);
    activate(&root, id.as_deref(), prev.as_deref())?;
    logger::write(1, &format!("finder: now using {}", id.as_deref().unwrap_or("the built-in finder")));
    Ok(())
}

pub fn delete_finder(app: &AppHandle, id: &str) -> Result<(), String> {
    if running() {
        return Err("Stop the finder run first.".to_string());
    }
    if !valid_id(id) {
        return Err("that is not a saved finder".to_string());
    }
    let state = app.state::<AppState>();
    let root = root_of(&state.config_dir);
    if active(&root).as_deref() == Some(id) {
        return Err("That finder is in use. Switch to another one first.".to_string());
    }
    remove_files(&root, id);
    Ok(())
}

/// Use a finder file you already have (an `.onnx` from `teach_finder.py`, say). It is tried first and only kept if
/// this program can run it.
pub fn import_file(app: &AppHandle, path: &str) -> Result<String, String> {
    if running() {
        return Err("Stop the finder run first.".to_string());
    }
    if app.state::<AppState>().scanning.load(Ordering::SeqCst) {
        return Err("Wait for the folder to finish reading first.".to_string());
    }
    let p = PathBuf::from(path.trim());
    let meta = std::fs::metadata(&p).map_err(|e| format!("could not open {}: {e}", p.display()))?;
    if !meta.is_file() {
        return Err("That is not a file.".to_string());
    }
    if meta.len() > MAX_FILE {
        return Err("That file is too big to be a stamp finder.".to_string());
    }
    let bytes = std::fs::read(&p).map_err(|e| format!("could not read {}: {e}", p.display()))?;
    finder::check(&bytes).map_err(|e| format!("That file cannot be used as a stamp finder: {e}"))?;
    let state = app.state::<AppState>();
    let root = root_of(&state.config_dir);
    let prev = active(&root);
    let name = p.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
    let saved = save(
        &root,
        Meta { parent: prev.clone().unwrap_or_default(), note: format!("loaded from the file {name}"), ..Default::default() },
        &bytes,
        None,
    )?;
    activate(&root, Some(&saved.id), prev.as_deref())?;
    prune(&root, KEEP_FINDERS);
    logger::write(1, &format!("finder: loaded {name} and switched to it (saved as {})", saved.id));
    Ok(saved.id)
}

/// Write a saved finder to `folder` as `finder.onnx`, the file the build uses when it is committed to the
/// repository as `models/finder.onnx` - which makes it the built-in finder of every future build.
pub fn export_finder(app: &AppHandle, id: Option<String>, folder: &str) -> Result<String, String> {
    let state = app.state::<AppState>();
    let root = root_of(&state.config_dir);
    let id = match id.or_else(|| active(&root)) {
        Some(i) if valid_id(&i) => i,
        Some(_) => return Err("that is not a saved finder".to_string()),
        None => {
            return Err("The finder in use is the one built into the program, so there is nothing new to save. Teach it first.".to_string());
        }
    };
    let onnx = std::fs::read(onnx_path(&root, &id)).map_err(|e| format!("could not read that finder: {e}"))?;
    if folder.trim().is_empty() {
        return Err("Choose a folder to save the file in.".to_string());
    }
    let dir = PathBuf::from(folder.trim());
    std::fs::create_dir_all(&dir).map_err(|e| format!("could not create {}: {e}", dir.display()))?;
    registry::atomic_write(&dir.join("finder.onnx"), &onnx)?;
    logger::write(1, &format!("finder: saved {id} to {}", dir.display()));
    Ok(format!(
        "Saved finder.onnx in {}. To make it the built-in finder of every future build, upload it to the repository as models/finder.onnx; the build uses that file instead of downloading Will Pike's.",
        dir.display()
    ))
}

/// What a run's report says about the finder it made, as the description a saved finder keeps. Read leniently: a report
/// with numbers missing just gives zeros.
fn meta_from_result(v: &serde_json::Value, parent: Option<&str>) -> Meta {
    Meta {
        parent: parent.unwrap_or_default().to_string(),
        photos_trained: count_of(v, "trainPhotos"),
        photos_held: count_of(v, "testPhotos"),
        map50_before: num(v, "before", "map50"),
        map50_after: num(v, "after", "map50"),
        recall_before: num(v, "before", "recall"),
        recall_after: num(v, "after", "recall"),
        from_original: false,
        note: "kept at your request although it was not clearly better".to_string(),
        ..Default::default()
    }
}

/// The finder the last run made (`run/finder.onnx`) and its report, when this program can run it.
fn take_candidate(root: &Path) -> Result<(Vec<u8>, serde_json::Value), String> {
    let run_dir = root.join("run");
    let onnx = run_dir.join("finder.onnx");
    if !onnx.is_file() {
        return Err("There is no finder from the last run to use. Teach the finder again.".to_string());
    }
    let bytes = std::fs::read(&onnx).map_err(|e| format!("could not read the new finder: {e}"))?;
    finder::check(&bytes).map_err(|e| format!("This program cannot run the new finder: {e}"))?;
    let result = std::fs::read_to_string(run_dir.join("result.json"))
        .ok()
        .and_then(|t| serde_json::from_str(&t).ok())
        .unwrap_or(serde_json::Value::Null);
    Ok((bytes, result))
}

/// "Use it anyway": take the finder the last run made although the run did not find it clearly better. It is checked (this
/// program has to be able to run it), saved like any other finder and switched on. The finder that was in use stays saved,
/// so going back is one click. Returns the id it was saved under. It can be done once per run: the file is removed after
/// it is saved.
pub fn keep_anyway(app: &AppHandle) -> Result<String, String> {
    if running() {
        return Err("Stop the finder run first.".to_string());
    }
    let state = app.state::<AppState>();
    if state.scanning.load(Ordering::SeqCst) {
        return Err("Wait for the folder to finish reading first.".to_string());
    }
    let root = root_of(&state.config_dir);
    let (bytes, result) = take_candidate(&root)?;
    let run_dir = root.join("run");
    let prev = active(&root);
    let best_pt = run_dir.join("train").join("weights").join("best.pt");
    let saved = save(&root, meta_from_result(&result, prev.as_deref()), &bytes, if best_pt.is_file() { Some(best_pt.as_path()) } else { None })?;
    if let Err(e) = activate(&root, Some(&saved.id), prev.as_deref()) {
        // saved but could not be switched on: do not leave a finder in the list that nothing asked for
        remove_files(&root, &saved.id);
        return Err(format!("The new finder could not be switched on: {e}"));
    }
    // once only
    let _ = std::fs::remove_file(run_dir.join("finder.onnx"));
    dismiss();
    let removed = prune(&root, KEEP_FINDERS);
    logger::write(
        1,
        &format!(
            "finder: you chose to use {} although it was not clearly better (mAP50 {:.3} -> {:.3}); switched on; {removed} old finders removed",
            saved.id, saved.map50_before, saved.map50_after
        ),
    );
    Ok(saved.id)
}

// ------------------------------------------------------------------------------------------ what the window shows

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FinderInfo {
    pub id: String,
    pub created: u64,
    pub parent: String,
    pub photos_trained: usize,
    pub photos_held: usize,
    pub map50_before: f32,
    pub map50_after: f32,
    pub recall_before: f32,
    pub recall_after: f32,
    pub note: String,
    pub active: bool,
    /// The next run can carry on from this finder (its weights were kept).
    pub can_continue: bool,
}

#[derive(Clone, Serialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct BoxCounts {
    pub rows: usize,
    pub trusted: usize,
    pub marked: usize,
    pub train: usize,
    pub held: usize,
    pub folders: usize,
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Status {
    /// The finder built into the program, and what it is called.
    pub built_in_name: String,
    pub has_built_in: bool,
    /// The saved finder in use (`None` = the built-in one).
    pub active: Option<String>,
    /// The next run would carry on from the finder in use (rather than start from the built-in one).
    pub can_continue: bool,
    pub counts: BoxCounts,
    /// Why a run cannot start yet (`None` = it can).
    pub ready: Option<String>,
    pub running: bool,
    /// Where a run in progress is (for a window that came back to Settings part-way through).
    pub progress: Option<Progress>,
    /// How the last run ended, until the window dismisses it.
    pub last_finished: Option<Finished>,
    pub finders: Vec<FinderInfo>,
}

#[derive(Clone, Serialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct Progress {
    /// "check", "prepare", "baseline", "train", "final" or "export".
    pub stage: String,
    pub step: usize,
    pub steps: usize,
    /// How well the finder finds the test stamps now (mAP at 0.5), and the best so far.
    pub map50: f32,
    pub best: f32,
    pub eta_sec: u32,
    pub message: String,
    /// How well the finder you have scores on the TUNING photos (mAP at 0.5, between 0 and 1) before any teaching - the
    /// dashed line of the chart. `None` = the script has not said (yet, or it could not): a score of 0 is a real score and
    /// is not the same as not knowing, so it is `Some(0.0)`.
    pub base_map50: Option<f32>,
    /// How many tuning photos there are (0 until the script has said).
    pub held_n: usize,
    /// (round, score on the tuning photos after it, between 0 and 1), for the chart.
    pub history: Vec<(usize, f32)>,
    /// This run was started to go on to its last round even when the score stops improving. It is the choice the run was
    /// STARTED with, sent with every update (and kept in `LAST_PROGRESS`), so a window that was closed and opened again
    /// still says the right thing.
    pub no_early_stop: bool,
}

#[derive(Clone, Serialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct Finished {
    pub ok: bool,
    pub cancelled: bool,
    pub error: Option<String>,
    /// A finder clearly better than the one before was found (and saved).
    pub improved: bool,
    /// ...and it is now in use.
    pub switched: bool,
    pub reason: String,
    pub finder_id: Option<String>,
    /// The finder that was in use before this run (`None` = the built-in one), for Undo.
    pub previous: Option<String>,
    pub photos_trained: usize,
    pub photos_held: usize,
    pub map50_before: f32,
    pub map50_after: f32,
    pub recall_before: f32,
    pub recall_after: f32,
    /// Boxes per photo that are not on a stamp, at the program's own settings (0 when the script could not count them).
    pub extra_before: f32,
    pub extra_after: f32,
    /// The new finder was NOT clearly better, but it was exported and this program can run it, so the window offers
    /// "Use it anyway" ([`keep_anyway`]). Nothing has been changed.
    pub can_keep_anyway: bool,
    pub minutes: f32,
}

fn fail(msg: impl Into<String>) -> Finished {
    let m: String = msg.into();
    Finished { error: Some(m.clone()), reason: m, ..Default::default() }
}

fn counts_of(c: &boxes::Counts) -> BoxCounts {
    BoxCounts { rows: c.rows, trusted: c.trusted, marked: c.marked, train: c.train, held: c.held, folders: c.folders }
}

/// Why a run cannot start (`None` = it can).
fn readiness(c: &boxes::Counts) -> Option<String> {
    if c.folders == 0 {
        return Some(
            "No stamp boxes have been saved yet. In Settings > Teaching, turn on \"Keep a picture of every stamp I confirm\" (step 1) and confirm some photos, or press \"Add the dates I already confirmed\" for the photos that are open. Boxes are only saved from then on: photos confirmed before this version have none.".to_string(),
        );
    }
    if c.train < MIN_TRAIN || c.held < MIN_HELD {
        return Some(format!(
            "Not enough yet: at least {MIN_TRAIN} photos to practise on and {MIN_HELD} to test with are needed (fewer test photos cannot tell a real improvement from luck), and there are {} and {}. Only boxes you drew, and boxes the app found and read to the date you confirmed, are used.",
            c.train, c.held
        ));
    }
    None
}

pub fn status(app: &AppHandle) -> Status {
    let state = app.state::<AppState>();
    let root = root_of(&state.config_dir);
    let dirs = teach::folders(&state);
    let c = boxes::count(&dirs);
    let act = active(&root);
    let finders: Vec<FinderInfo> = list(&root)
        .into_iter()
        .map(|m| {
            let can_continue = pt_path(&root, &m.id).is_file();
            let is_active = act.as_deref() == Some(m.id.as_str());
            FinderInfo {
                active: is_active,
                can_continue,
                id: m.id,
                created: m.created,
                parent: m.parent,
                photos_trained: m.photos_trained,
                photos_held: m.photos_held,
                map50_before: m.map50_before,
                map50_after: m.map50_after,
                recall_before: m.recall_before,
                recall_after: m.recall_after,
                note: m.note,
            }
        })
        .collect();
    let can_continue = finders.iter().any(|f| f.active && f.can_continue);
    Status {
        built_in_name: BUILT_IN.to_string(),
        has_built_in: finder::bundled_present(),
        active: act,
        can_continue,
        ready: readiness(&c),
        counts: counts_of(&c),
        running: running(),
        progress: LAST_PROGRESS.lock().ok().and_then(|g| g.clone()),
        last_finished: LAST_FINISHED.lock().ok().and_then(|g| g.clone()),
        finders,
    }
}

// ------------------------------------------------------------------------------------------ the run

/// Start a run in the background. Progress arrives as `finder-progress` events, the end as `finder-finished`.
/// `from_original` starts again from the built-in finder even when one of yours is in use. `no_early_stop` goes on to
/// the last round even when the score stops improving (the best round is still the one kept).
pub fn start(app: &AppHandle, from_original: bool, no_early_stop: bool) -> Result<(), String> {
    let state = app.state::<AppState>();
    if RUNNING.swap(true, Ordering::SeqCst) {
        return Err("A finder run is already going.".to_string());
    }
    // from here on, `busy` clears the flag again however this ends
    let busy = Busy;
    if teach::running() {
        return Err("Wait for the reader teaching run to finish first.".to_string());
    }
    if state.scanning.load(Ordering::SeqCst) {
        return Err("Wait for the folder to finish reading first.".to_string());
    }
    if EXPORTING.load(Ordering::SeqCst) {
        return Err("Wait for the dated copies to finish saving first.".to_string());
    }
    let dirs = teach::folders(&state);
    let counts = boxes::count(&dirs);
    if let Some(msg) = readiness(&counts) {
        return Err(msg);
    }
    CANCEL.store(false, Ordering::SeqCst);
    if let Ok(mut g) = LAST_FINISHED.lock() {
        *g = None;
    }
    if let Ok(mut g) = LAST_PROGRESS.lock() {
        *g = None;
    }
    let app2 = app.clone();
    std::thread::spawn(move || {
        let res = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| run_job(&app2, dirs, from_original, no_early_stop)));
        let fin = match res {
            Ok(f) => f,
            Err(_) => fail("The finder run stopped unexpectedly. Nothing was changed."),
        };
        // kept for a window that was not looking, and set before the run counts as over so nobody sees one without
        // the other
        if let Ok(mut g) = LAST_PROGRESS.lock() {
            *g = None;
        }
        if let Ok(mut g) = LAST_FINISHED.lock() {
            *g = Some(fin.clone());
        }
        // free for the next run before the window hears that this one is over
        drop(busy);
        let _ = app2.emit("finder-finished", &fin);
    });
    Ok(())
}

/// How to start Python on this PC: the program, and the arguments that go before the script.
type Interpreter = (String, Vec<String>);

fn hide_window(cmd: &mut Command) {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        // CREATE_NO_WINDOW: no console flashes up for the Python program
        cmd.creation_flags(0x0800_0000);
    }
    #[cfg(not(windows))]
    {
        let _ = cmd;
    }
}

/// Run `prog args... -c code`; its output when it ended well.
fn python_says(prog: &str, args: &[String], code: &str) -> Option<String> {
    let mut cmd = Command::new(prog);
    cmd.args(args).arg("-c").arg(code).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null());
    hide_window(&mut cmd);
    let out = cmd.output().ok()?;
    if out.status.success() {
        Some(String::from_utf8_lossy(&out.stdout).trim().to_string())
    } else {
        None
    }
}

/// Python 3 with everything the script needs, or a message saying what is missing and how to get it.
fn find_python() -> Result<Interpreter, String> {
    // `py` exists only when Python was really installed; Windows' own `python` can be a stub that opens the Store.
    let candidates: [(&str, Vec<String>); 3] =
        [("py", vec!["-3".to_string()]), ("python", vec![]), ("python3", vec![])];
    let mut found: Option<Interpreter> = None;
    for (prog, args) in candidates.iter() {
        if python_says(prog, args, "import sys; print(sys.version_info[0])").as_deref() == Some("3") {
            found = Some((prog.to_string(), args.clone()));
            break;
        }
    }
    let Some(mut py) = found else {
        return Err("Python was not found on this PC. Teaching the finder runs a Python program: install Python 3 (from python.org, with \"Add Python to PATH\" ticked), then run  pip install ultralytics huggingface_hub onnx onnxslim  in a command prompt.".to_string());
    };
    // Run the real interpreter, not the `py` launcher: the launcher starts Python as a second process, which Stop
    // would leave running.
    if let Some(exe) = python_says(&py.0, &py.1, "import sys; print(sys.executable)") {
        if !exe.is_empty() && Path::new(&exe).is_file() {
            py = (exe, Vec::new());
        }
    }
    let libs = "import ultralytics, PIL, huggingface_hub, onnx";
    if python_says(&py.0, &py.1, libs).is_none() {
        return Err("Python was found, but the libraries the finder needs are not installed. In a command prompt run:  pip install ultralytics huggingface_hub onnx onnxslim  - then try again.".to_string());
    }
    Ok(py)
}

/// End a process and everything it started (Windows keeps children running when only the parent is killed).
fn kill_tree(pid: u32) {
    #[cfg(windows)]
    {
        let mut cmd = Command::new("taskkill");
        cmd.args(["/PID", &pid.to_string(), "/T", "/F"]).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
        hide_window(&mut cmd);
        let _ = cmd.status();
    }
    #[cfg(not(windows))]
    {
        let _ = pid;
    }
}

/// The `@@KIND text` message in a line of Python output, even when text from a progress bar came before it on the
/// same line (Ultralytics redraws its bar with carriage returns).
fn marker(line: &str) -> Option<(&str, &str)> {
    let at = line.rfind("@@")?;
    let rest = line[at + 2..].split('\r').next().unwrap_or("");
    Some(rest.split_once(' ').unwrap_or((rest, "")))
}

/// Call `f` with every line of `r` (a bad byte in a line never stops the reading).
fn for_each_line<R: Read>(r: R, mut f: impl FnMut(&str)) {
    let mut rd = BufReader::new(r);
    let mut buf: Vec<u8> = Vec::new();
    loop {
        buf.clear();
        match rd.read_until(b'\n', &mut buf) {
            Ok(0) | Err(_) => break,
            Ok(_) => {
                let text = String::from_utf8_lossy(&buf);
                f(text.trim_end_matches(|c| c == '\r' || c == '\n'));
            }
        }
    }
}

/// The text after `@@BASE`: the score of the finder you have on the tuning photos, and how many tuning photos there are.
fn parse_base(text: &str) -> Option<(f32, usize)> {
    let mut it = text.split_whitespace();
    let score: f32 = it.next()?.parse().ok()?;
    let n: usize = it.next()?.parse().ok()?;
    if !score.is_finite() || !(0.0..=1.0).contains(&score) {
        return None;
    }
    Some((score, n))
}

/// A score from the script as a number the window can draw on its 0-1 scale: one that is not a number (or is infinite)
/// counts as 0, and one outside 0-1 is brought to the nearest end.
fn unit_score(v: f32) -> f32 {
    if v.is_finite() {
        v.clamp(0.0, 1.0)
    } else {
        0.0
    }
}

fn num(v: &serde_json::Value, group: &str, key: &str) -> f32 {
    v.get(group).and_then(|g| g.get(key)).and_then(|x| x.as_f64()).unwrap_or(0.0) as f32
}

fn count_of(v: &serde_json::Value, key: &str) -> usize {
    v.get(key).and_then(|x| x.as_u64()).unwrap_or(0) as usize
}

fn run_job(app: &AppHandle, dirs: Vec<PathBuf>, from_original: bool, no_early_stop: bool) -> Finished {
    let state = app.state::<AppState>();
    let root = root_of(&state.config_dir);
    let started = Instant::now();
    // Every update says which kind of run this is (and it is what the window gets back if it asks later), so the window
    // never has to remember it.
    let say = |mut p: Progress| {
        p.no_early_stop = no_early_stop;
        if let Ok(mut g) = LAST_PROGRESS.lock() {
            *g = Some(p.clone());
        }
        let _ = app.emit("finder-progress", &p);
    };
    say(Progress { stage: "check".to_string(), message: "Checking Python and the libraries it needs".to_string(), ..Default::default() });
    let py = match find_python() {
        Ok(p) => p,
        Err(e) => return fail(e),
    };
    if CANCEL.load(Ordering::SeqCst) {
        return Finished { cancelled: true, reason: "Stopped. Nothing was changed.".to_string(), ..Default::default() };
    }
    if let Err(e) = std::fs::create_dir_all(&root) {
        return fail(format!("could not create {}: {e}", root.display()));
    }
    let script = root.join("teach_finder.py");
    if let Err(e) = registry::atomic_write(&script, SCRIPT.as_bytes()) {
        return fail(e);
    }
    let run_dir = root.join("run");
    if let Err(e) = std::fs::create_dir_all(&run_dir) {
        return fail(format!("could not create {}: {e}", run_dir.display()));
    }
    // nothing left from an earlier run may be mistaken for this run's result
    for f in ["finder.onnx", "result.json", "report.txt"] {
        let _ = std::fs::remove_file(run_dir.join(f));
    }
    let _ = std::fs::remove_dir_all(run_dir.join("train"));

    let prev = active(&root);
    let base_pt: Option<PathBuf> = if from_original {
        None
    } else {
        prev.as_deref().map(|id| pt_path(&root, id)).filter(|p| p.is_file())
    };
    logger::write(
        1,
        &format!(
            "finder: teaching from {} boxes folder(s); starting from {}{}",
            dirs.len(),
            if base_pt.is_some() { prev.as_deref().unwrap_or("your finder") } else { "the built-in finder" },
            if no_early_stop { "; not stopping early" } else { "" }
        ),
    );

    let mut cmd = Command::new(&py.0);
    cmd.args(&py.1).arg(&script);
    for d in &dirs {
        cmd.arg(d);
    }
    cmd.arg("--out").arg(&run_dir).arg("--machine");
    // Ultralytics writes a runs/ folder in the working directory; that must be ours, not wherever the app was started.
    cmd.current_dir(&run_dir);
    if let Some(p) = &base_pt {
        cmd.arg("--base").arg(p);
    }
    if no_early_stop {
        cmd.arg("--no-early-stop");
    }
    cmd.env("PYTHONIOENCODING", "utf-8").env("PYTHONUNBUFFERED", "1");
    cmd.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped());
    hide_window(&mut cmd);
    let mut child = match cmd.spawn() {
        Ok(c) => c,
        Err(e) => return fail(format!("could not start Python: {e}")),
    };
    let stdout = child.stdout.take();
    let stderr = child.stderr.take();
    let child = Arc::new(Mutex::new(child));

    // the last things Python complained about, for the message if it fails
    let tail: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
    let tail2 = tail.clone();
    let err_thread = std::thread::spawn(move || {
        if let Some(e) = stderr {
            for_each_line(e, |line| {
                let line = line.trim();
                if line.is_empty() {
                    return;
                }
                if let Ok(mut t) = tail2.lock() {
                    t.push(line.chars().take(300).collect());
                    if t.len() > 40 {
                        t.remove(0);
                    }
                }
            });
        }
    });

    // Stop button: end the Python program from here, since reading its output may be silent for a long time.
    let done = Arc::new(AtomicBool::new(false));
    let (child_w, done_w) = (child.clone(), done.clone());
    let watcher = std::thread::spawn(move || {
        while !done_w.load(Ordering::SeqCst) {
            if CANCEL.load(Ordering::SeqCst) {
                if let Ok(mut c) = child_w.lock() {
                    kill_tree(c.id());
                    let _ = c.kill();
                }
                break;
            }
            std::thread::sleep(Duration::from_millis(300));
        }
    });

    // what Python tells us, line by line
    let mut stage = "prepare".to_string();
    let mut best = 0.0f32;
    let mut base_map50: Option<f32> = None;
    let mut held_n = 0usize;
    let mut history: Vec<(usize, f32)> = Vec::new();
    let mut first_epoch: Option<Instant> = None;
    let mut error_line: Option<String> = None;
    if let Some(out) = stdout {
        for_each_line(out, |line| {
            let Some((kind, text)) = marker(line) else {
                // a progress bar is redrawn many times on one line: keep only its last state, and not too much of it
                let last = line.rsplit('\r').next().unwrap_or(line);
                if !last.trim().is_empty() {
                    logger::write(2, &format!("finder: {}", last.chars().take(300).collect::<String>()));
                }
                return;
            };
            match kind {
                "STAGE" => {
                    let (name, msg) = text.split_once('|').unwrap_or((text, ""));
                    stage = name.to_string();
                    say(Progress {
                        stage: stage.clone(),
                        message: msg.to_string(),
                        best,
                        base_map50,
                        held_n,
                        history: history.clone(),
                        ..Default::default()
                    });
                }
                "PREP" => {
                    let nums: Vec<usize> = text.split_whitespace().filter_map(|t| t.parse().ok()).collect();
                    if nums.len() == 2 {
                        let (done_n, total) = (nums[0], nums[1]);
                        say(Progress {
                            stage: "prepare".to_string(),
                            step: done_n,
                            steps: total,
                            message: format!("Getting your photos ready ({done_n} of {total})"),
                            ..Default::default()
                        });
                    }
                }
                "EPOCH" => {
                    let parts: Vec<&str> = text.split_whitespace().collect();
                    if parts.len() == 3 {
                        let step: usize = parts[0].parse().unwrap_or(0);
                        let steps: usize = parts[1].parse().unwrap_or(0);
                        let map50: f32 = unit_score(parts[2].parse().unwrap_or(0.0));
                        best = best.max(map50);
                        history.retain(|h| h.0 < step);
                        history.push((step, map50));
                        let t0 = *first_epoch.get_or_insert_with(Instant::now);
                        let eta = if step > 1 && steps >= step {
                            let per = t0.elapsed().as_secs_f32() / (step - 1) as f32;
                            (per * (steps - step) as f32) as u32
                        } else {
                            0
                        };
                        say(Progress {
                            stage: "train".to_string(),
                            step,
                            steps,
                            map50,
                            best,
                            eta_sec: eta,
                            message: format!("Teaching the finder: round {step} of up to {steps}"),
                            base_map50,
                            held_n,
                            history: history.clone(),
                            ..Default::default()
                        });
                    }
                }
                "BASE" => {
                    if let Some((s, n)) = parse_base(text) {
                        base_map50 = Some(s);
                        held_n = n;
                    }
                }
                "ERROR" => error_line = Some(text.to_string()),
                _ => {}
            }
        });
    }
    // Python has closed its output: wait for it to end (looking for Stop while we wait)
    let code: Option<i32> = loop {
        let state_now = match child.lock() {
            Ok(mut c) => c.try_wait(),
            Err(_) => break None,
        };
        match state_now {
            Ok(Some(st)) => break st.code(),
            Ok(None) => std::thread::sleep(Duration::from_millis(200)),
            Err(_) => break None,
        }
    };
    done.store(true, Ordering::SeqCst);
    let _ = watcher.join();
    let _ = err_thread.join();
    let _ = stage;

    if CANCEL.load(Ordering::SeqCst) {
        logger::write(1, "finder: stopped by you; nothing was changed");
        return Finished { cancelled: true, reason: "Stopped. Nothing was changed.".to_string(), ..Default::default() };
    }
    if code != Some(0) {
        let tail_text = tail
            .lock()
            .map(|t| t.iter().rev().take(4).rev().cloned().collect::<Vec<_>>().join(" | "))
            .unwrap_or_default();
        let msg = error_line.filter(|m| !m.trim().is_empty()).unwrap_or(if tail_text.is_empty() {
            "The finder run ended without saying why. Open the log (Settings > Troubleshooting) for what Python printed.".to_string()
        } else {
            format!("The finder run failed: {tail_text}")
        });
        logger::write(1, &format!("finder: {msg}"));
        return fail(msg);
    }

    let result: serde_json::Value = match std::fs::read_to_string(run_dir.join("result.json"))
        .map_err(|e| e.to_string())
        .and_then(|t| serde_json::from_str(&t).map_err(|e| e.to_string()))
    {
        Ok(v) => v,
        Err(e) => return fail(format!("The run finished but its report could not be read: {e}")),
    };
    let mut fin = Finished {
        ok: true,
        photos_trained: count_of(&result, "trainPhotos"),
        photos_held: count_of(&result, "testPhotos"),
        map50_before: num(&result, "before", "map50"),
        map50_after: num(&result, "after", "map50"),
        recall_before: num(&result, "before", "recall"),
        recall_after: num(&result, "after", "recall"),
        extra_before: num(&result, "before", "extra"),
        extra_after: num(&result, "after", "extra"),
        minutes: started.elapsed().as_secs_f32() / 60.0,
        previous: prev.clone(),
        reason: result.get("message").and_then(|m| m.as_str()).unwrap_or("").to_string(),
        ..Default::default()
    };
    let better = result.get("better").and_then(|b| b.as_bool()).unwrap_or(false);
    let onnx = run_dir.join("finder.onnx");
    if better && !onnx.is_file() {
        let why = result.get("exportError").and_then(|e| e.as_str()).filter(|e| !e.trim().is_empty()).unwrap_or("it was not written");
        fin.error = Some(format!(
            "The finder was taught and scored better, but saving it as an ONNX file failed ({why}), so it was not kept. The taught weights are in {}.",
            run_dir.join("train").join("weights").join("best.pt").display()
        ));
        logger::write(1, &format!("finder: better but not exported: {why}"));
        return fin;
    }
    if !better {
        logger::write(
            1,
            &format!(
                "finder: not clearly better (mAP50 {:.3} -> {:.3}, boxes with no stamp per photo {:.2} -> {:.2}): {}; your finder is unchanged",
                fin.map50_before, fin.map50_after, fin.extra_before, fin.extra_after, fin.reason
            ),
        );
        // The script exports the new finder even then. When this program can run it, the window offers "Use it anyway";
        // nothing is switched on here.
        if onnx.is_file() {
            fin.can_keep_anyway = std::fs::read(&onnx).map(|b| finder::check(&b).is_ok()).unwrap_or(false);
        }
        return fin;
    }
    let bytes = match std::fs::read(&onnx) {
        Ok(b) => b,
        Err(e) => return fail(format!("The new finder could not be read: {e}")),
    };
    if let Err(e) = finder::check(&bytes) {
        fin.error = Some(format!("The new finder was taught, but this program cannot run it, so it was not kept: {e}"));
        return fin;
    }
    let best_pt = run_dir.join("train").join("weights").join("best.pt");
    let meta = Meta {
        parent: prev.clone().unwrap_or_default(),
        photos_trained: fin.photos_trained,
        photos_held: fin.photos_held,
        map50_before: fin.map50_before,
        map50_after: fin.map50_after,
        recall_before: fin.recall_before,
        recall_after: fin.recall_after,
        from_original: from_original || base_pt.is_none(),
        note: String::new(),
        ..Default::default()
    };
    let saved = match save(&root, meta, &bytes, if best_pt.is_file() { Some(best_pt.as_path()) } else { None }) {
        Ok(m) => m,
        Err(e) => return fail(e),
    };
    fin.improved = true;
    fin.finder_id = Some(saved.id.clone());
    match activate(&root, Some(&saved.id), prev.as_deref()) {
        Ok(()) => fin.switched = true,
        Err(e) => fin.error = Some(format!("The new finder was saved but could not be switched on: {e}")),
    }
    let removed = prune(&root, KEEP_FINDERS);
    logger::write(
        1,
        &format!(
            "finder: saved {} (mAP50 {:.3} -> {:.3}, recall {:.3} -> {:.3}); {}; {removed} old finders removed",
            saved.id,
            fin.map50_before,
            fin.map50_after,
            fin.recall_before,
            fin.recall_after,
            if fin.switched { "switched on" } else { "not switched on" }
        ),
    );
    fin
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(tag: &str) -> PathBuf {
        let nanos = SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0);
        let d = std::env::temp_dir().join(format!("ember-finder-{tag}-{}-{nanos}", std::process::id()));
        std::fs::create_dir_all(&d).expect("a temp folder");
        d
    }

    #[test]
    fn only_made_up_ids_are_accepted() {
        assert!(valid_id("finder-1765000000"));
        assert!(valid_id("finder-1765000000-2"));
        assert!(!valid_id(""));
        assert!(!valid_id("../settings"));
        assert!(!valid_id("a/b"));
        assert!(!valid_id("a\\b"));
        assert!(!valid_id("a b"));
    }

    #[test]
    fn saved_finders_are_listed_newest_first_and_pruned_but_never_the_one_in_use() {
        let root = temp_dir("list");
        let mut ids = Vec::new();
        for i in 0..4u64 {
            let id = format!("finder-{}", 1000 + i);
            std::fs::write(onnx_path(&root, &id), b"x").unwrap();
            let m = Meta { id: id.clone(), created: 1000 + i, ..Default::default() };
            std::fs::write(meta_path(&root, &id), serde_json::to_string(&m).unwrap()).unwrap();
            ids.push(id);
        }
        // a description with no model file next to it is not a finder
        std::fs::write(meta_path(&root, "finder-9"), r#"{"id":"finder-9","created":9}"#).unwrap();
        let l = list(&root);
        assert_eq!(l.iter().map(|m| m.id.as_str()).collect::<Vec<_>>(), vec!["finder-1003", "finder-1002", "finder-1001", "finder-1000"]);
        // the oldest is in use: pruning to 2 keeps it, and removes only the one between
        set_active(&root, Some("finder-1000")).unwrap();
        assert_eq!(active(&root).as_deref(), Some("finder-1000"));
        let removed = prune(&root, 2);
        assert_eq!(removed, 1);
        let left: Vec<String> = list(&root).into_iter().map(|m| m.id).collect();
        assert_eq!(left, vec!["finder-1003", "finder-1002", "finder-1000"]);
        // nothing in use again once the file it names is gone
        remove_files(&root, "finder-1000");
        assert_eq!(active(&root), None);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn saving_gives_new_ids_and_writes_the_description_last() {
        let root = temp_dir("save");
        let a = save(&root, Meta { note: "first".into(), ..Default::default() }, b"model-a", None).unwrap();
        let b = save(&root, Meta { note: "second".into(), ..Default::default() }, b"model-b", None).unwrap();
        assert_ne!(a.id, b.id, "two saves in the same second must not collide");
        assert_eq!(std::fs::read(onnx_path(&root, &a.id)).unwrap(), b"model-a");
        assert_eq!(list(&root).len(), 2);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_run_needs_boxes_and_enough_of_them() {
        let mut c = boxes::Counts::default();
        assert!(readiness(&c).unwrap().contains("No stamp boxes"));
        c.folders = 1;
        c.train = MIN_TRAIN - 1;
        c.held = MIN_HELD;
        assert!(readiness(&c).unwrap().contains("Not enough"));
        c.train = MIN_TRAIN;
        c.held = MIN_HELD - 1;
        assert!(readiness(&c).is_some());
        c.held = MIN_HELD;
        assert!(readiness(&c).is_none());
    }

    #[test]
    fn lines_are_read_even_when_one_has_a_bad_byte() {
        let data: Vec<u8> = b"@@STAGE train|go\r\nbad \xff byte\n@@EPOCH 1 5 0.5000".to_vec();
        let mut got: Vec<String> = Vec::new();
        for_each_line(&data[..], |l| got.push(l.to_string()));
        assert_eq!(got.len(), 3);
        assert_eq!(got[0], "@@STAGE train|go");
        assert!(got[1].starts_with("bad "));
        assert_eq!(got[2], "@@EPOCH 1 5 0.5000");
    }

    #[test]
    fn progress_messages_are_found_even_after_a_progress_bar() {
        assert_eq!(marker("@@STAGE train|Teaching"), Some(("STAGE", "train|Teaching")));
        assert_eq!(marker("  5%|## | 3/60 00:12\r 6%|## | 4/60\r@@EPOCH 3 60 0.5000"), Some(("EPOCH", "3 60 0.5000")));
        assert_eq!(marker("@@ERROR Not enough yet"), Some(("ERROR", "Not enough yet")));
        assert_eq!(marker("just some output"), None);
    }

    #[test]
    fn the_score_of_the_finder_you_have_is_read_from_the_script_line() {
        assert_eq!(marker("@@BASE 0.5000 23"), Some(("BASE", "0.5000 23")));
        assert_eq!(parse_base("0.5000 23"), Some((0.5, 23)));
        // a starting score of exactly 0 is a real score
        assert_eq!(parse_base("0.0000 23"), Some((0.0, 23)));
        assert_eq!(parse_base("0.5"), None, "the number of photos is missing");
        assert_eq!(parse_base("nan 3"), None);
        assert_eq!(parse_base("1.5 3"), None, "a score is between 0 and 1");
        assert_eq!(parse_base("-0.1 3"), None, "a score is between 0 and 1");
        assert_eq!(parse_base("x y"), None);
    }

    #[test]
    fn the_chart_numbers_go_to_the_window_as_pairs() {
        let p = Progress { history: vec![(1, 0.5), (2, 0.75)], base_map50: Some(0.25), held_n: 7, ..Default::default() };
        let v = serde_json::to_value(&p).unwrap();
        assert_eq!(v["history"], serde_json::json!([[1, 0.5], [2, 0.75]]));
        assert_eq!(v["baseMap50"], serde_json::json!(0.25));
        assert_eq!(v["heldN"], serde_json::json!(7));
    }

    /// A starting score the script has not given is `null`, and a starting score of 0 is the number 0: the window tells
    /// them apart, so a real 0 is not hidden as if it were unknown.
    #[test]
    fn a_starting_score_of_zero_is_sent_as_zero_and_an_unknown_one_as_null() {
        let unknown = serde_json::to_value(Progress::default()).unwrap();
        assert_eq!(unknown["baseMap50"], serde_json::Value::Null);
        let zero = serde_json::to_value(Progress { base_map50: Some(0.0), ..Default::default() }).unwrap();
        assert!(zero["baseMap50"].is_number(), "{}", zero["baseMap50"]);
        assert_eq!(zero["baseMap50"].as_f64(), Some(0.0));
    }

    /// Every update says which kind of run it belongs to, as a plain true/false the window can read.
    #[test]
    fn every_progress_update_says_whether_this_run_stops_early() {
        let on = serde_json::to_value(Progress { no_early_stop: true, ..Default::default() }).unwrap();
        assert_eq!(on["noEarlyStop"], serde_json::json!(true));
        let off = serde_json::to_value(Progress::default()).unwrap();
        assert_eq!(off["noEarlyStop"], serde_json::json!(false));
    }

    /// A round's score is drawn on a 0-1 scale, so one outside it (a damaged line from the script) is brought to the
    /// nearest end and one that is not a number counts as 0.
    #[test]
    fn a_round_score_is_kept_between_zero_and_one() {
        assert_eq!(unit_score(0.5), 0.5);
        assert_eq!(unit_score(0.0), 0.0);
        assert_eq!(unit_score(1.0), 1.0);
        assert_eq!(unit_score(-0.2), 0.0);
        assert_eq!(unit_score(1.7), 1.0);
        assert_eq!(unit_score(f32::NAN), 0.0);
        assert_eq!(unit_score(f32::INFINITY), 0.0);
        assert_eq!(unit_score(f32::NEG_INFINITY), 0.0);
        // Rust's parser accepts the text "nan" and "inf", which is how one could arrive here from the script's output
        assert!("nan".parse::<f32>().is_ok());
        assert!("inf".parse::<f32>().is_ok());
        assert_eq!(unit_score("250".parse::<f32>().unwrap()), 1.0);
    }

    #[test]
    fn what_the_window_missed_is_kept_until_it_is_dismissed() {
        let fin = Finished { ok: true, improved: true, ..Default::default() };
        *LAST_FINISHED.lock().unwrap() = Some(fin);
        assert!(LAST_FINISHED.lock().unwrap().as_ref().map_or(false, |f| f.improved));
        dismiss();
        assert!(LAST_FINISHED.lock().unwrap().is_none());
    }

    #[test]
    fn the_report_numbers_are_read_leniently() {
        let v: serde_json::Value = serde_json::from_str(r#"{"trainPhotos":49,"before":{"map50":0.5},"after":{"map50":0.75,"recall":0.9}}"#).unwrap();
        assert_eq!(count_of(&v, "trainPhotos"), 49);
        assert_eq!(count_of(&v, "testPhotos"), 0);
        assert_eq!(num(&v, "before", "map50"), 0.5);
        assert_eq!(num(&v, "before", "recall"), 0.0);
        assert_eq!(num(&v, "after", "recall"), 0.9f32);
    }

    /// A finder kept anyway remembers the numbers of the run that made it, so the list of finders says how it did.
    #[test]
    fn a_finder_kept_anyway_remembers_the_numbers_of_its_run() {
        let v: serde_json::Value = serde_json::from_str(
            r#"{"trainPhotos":119,"testPhotos":30,"before":{"map50":0.04,"recall":0.03,"extra":0.02},"after":{"map50":0.65,"recall":0.63,"extra":0.4}}"#,
        )
        .unwrap();
        let m = meta_from_result(&v, Some("finder-5"));
        assert_eq!((m.photos_trained, m.photos_held, m.parent.as_str()), (119, 30, "finder-5"));
        assert!((m.map50_before - 0.04).abs() < 1e-6 && (m.map50_after - 0.65).abs() < 1e-6);
        assert!((m.recall_before - 0.03).abs() < 1e-6 && (m.recall_after - 0.63).abs() < 1e-6);
        assert!(m.note.contains("not clearly better"));
        assert!((num(&v, "after", "extra") - 0.4).abs() < 1e-6, "the boxes with no stamp are read too");
        // a report with nothing in it gives zeros, never a panic
        let none = meta_from_result(&serde_json::Value::Null, None);
        assert_eq!((none.photos_trained, none.photos_held, none.parent.as_str()), (0, 0, ""));
    }

    /// "Use it anyway" needs a finder from the last run; with none it says so plainly and changes nothing.
    #[test]
    fn using_a_finder_anyway_needs_one_from_the_last_run() {
        let root = temp_dir("anyway");
        std::fs::create_dir_all(root.join("run")).unwrap();
        let e = take_candidate(&root).unwrap_err();
        assert!(e.contains("no finder from the last run"), "{e}");
        assert!(list(&root).is_empty(), "nothing was saved");
        assert_eq!(active(&root), None, "nothing was switched on");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn the_script_that_is_built_in_is_the_real_one() {
        assert!(SCRIPT.contains("def main()"));
        assert!(SCRIPT.contains("--machine"));
        // the run says WHICH rule a finder failed, and exports the finder whether or not it was clearly better
        assert!(SCRIPT.contains("def judge("));
        assert!(SCRIPT.contains("\"reasons\": reasons"));
        // the window can ask the script to go on to the last round, also when it carries on a stopped run
        assert!(SCRIPT.contains("--no-early-stop"));
        assert!(SCRIPT.contains("def no_early_stop_callback("));
        // built from parts: the push tooling rewrites literal web addresses
        let slashes = format!(":{}", "//");
        assert!(!SCRIPT.contains(&slashes), "no literal web addresses in the script");
    }
}
