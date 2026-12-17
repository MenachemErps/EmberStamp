//! Teaching the reader from inside the app.
//!
//! The engine side (`ember_core::learn`) does the learning; this is everything around it: where the stamps
//! come from, running it in the background with progress and a Stop button, what is done with the result, switching
//! readers (and going back), saving the weights for the repository, and reading unsure photos again afterwards.
//!
//! Rules that hold throughout:
//! * nothing starts without a click, and one run at a time (never while a folder is being read or saved);
//! * your photos and your crops are only ever read;
//! * a run that fails, is stopped, or is not clearly better changes nothing about the reader in use;
//! * a new reader only replaces the old one if it passed the test on stamps it never trained on - and the old
//!   one is kept, so "Undo" is one click;
//! * if a saved reader cannot be loaded when the app starts, the app uses the built-in one and carries on.

use super::settings_store::Settings;
use super::{consensus, decide, logger};
use crate::commands::export::EXPORTING;
use crate::state::{AppState, ReviewStatus};
use ember_core::learn::reader::Params;
use ember_core::learn::{bundled, data, library, registry, train};
use ember_core::stampnet;
use rayon::prelude::*;
use serde::Serialize;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use tauri::{AppHandle, Emitter, Manager};

/// Saved readers kept besides the one in use.
const KEEP_READERS: usize = 8;

static RUNNING: AtomicBool = AtomicBool::new(false);
static CANCEL: AtomicBool = AtomicBool::new(false);

/// True while a teaching run is going.
pub fn running() -> bool {
    RUNNING.load(Ordering::SeqCst)
}

/// Ask the run to stop (it checks after every step; nothing is changed).
pub fn stop() {
    CANCEL.store(true, Ordering::SeqCst);
}

/// Clears `RUNNING` when dropped - also if the run panics.
struct Busy;

impl Drop for Busy {
    fn drop(&mut self) {
        RUNNING.store(false, Ordering::SeqCst);
    }
}

// ------------------------------------------------------------------------------------------ places

fn learn_root(state: &AppState) -> PathBuf {
    state.config_dir.join("learn")
}

fn default_folder(state: &AppState) -> PathBuf {
    state.config_dir.join("teaching")
}

fn folders_file(state: &AppState) -> PathBuf {
    learn_root(state).join("folders.txt")
}

fn same_path(a: &str, b: &str) -> bool {
    let n = |s: &str| s.trim().replace('\\', "/").trim_end_matches('/').to_lowercase();
    n(a) == n(b)
}

/// The extra folders of labelled stamps you added (one per line in `folders.txt`).
pub fn extra_folders(state: &AppState) -> Vec<String> {
    std::fs::read_to_string(folders_file(state))
        .map(|t| t.lines().map(|l| l.trim().to_string()).filter(|l| !l.is_empty()).collect())
        .unwrap_or_default()
}

fn write_extra(state: &AppState, list: &[String]) -> Result<(), String> {
    registry::atomic_write(&folders_file(state), list.join("\n").as_bytes())
}

/// Every folder to learn from that exists and has a `labels.csv`: the one "Teach the reader" keeps, then the
/// ones you added.
pub fn folders(state: &AppState) -> Vec<PathBuf> {
    let s = state.settings();
    let mut names: Vec<String> = Vec::new();
    if let Some(f) = s.training.folder.as_ref() {
        if !f.trim().is_empty() {
            names.push(f.clone());
        }
    }
    names.extend(extra_folders(state));
    let mut out: Vec<PathBuf> = Vec::new();
    let mut kept: Vec<String> = Vec::new();
    for n in names {
        if kept.iter().any(|k| same_path(k, &n)) {
            continue;
        }
        let p = PathBuf::from(n.trim());
        if p.join("labels.csv").is_file() {
            kept.push(n);
            out.push(p);
        }
    }
    out
}

pub fn add_folder(state: &AppState, folder: &str) -> Result<(), String> {
    let p = PathBuf::from(folder.trim());
    if !p.is_dir() {
        return Err("That is not a folder.".to_string());
    }
    if !p.join("labels.csv").is_file() {
        return Err("That folder has no labels.csv in it, so there is nothing to learn from.".to_string());
    }
    let mut list = extra_folders(state);
    if !list.iter().any(|f| same_path(f, folder)) {
        list.push(p.to_string_lossy().to_string());
    }
    write_extra(state, &list)
}

pub fn remove_folder(state: &AppState, folder: &str) -> Result<(), String> {
    let list: Vec<String> = extra_folders(state).into_iter().filter(|f| !same_path(f, folder)).collect();
    write_extra(state, &list)
}

/// Turn "keep a picture of every stamp I confirm" on or off. Turning it on with no folder chosen uses the app's
/// own folder, so it is one click. (This is the same setting as Settings > Teach the reader.)
pub fn keep_pictures(app: &AppHandle, on: bool) -> Result<Settings, String> {
    let state = app.state::<AppState>();
    let mut s = state.settings();
    s.engine.spots.clear();
    s.training.enabled = on;
    if on && s.training.folder.as_deref().map_or(true, |f| f.trim().is_empty()) {
        let d = default_folder(&state);
        std::fs::create_dir_all(&d).map_err(|e| format!("could not create {}: {e}", d.display()))?;
        s.training.folder = Some(d.to_string_lossy().to_string());
    }
    s.save(&state.config_dir)?;
    if let Ok(mut cur) = state.settings.lock() {
        *cur = s;
    }
    Ok(state.settings())
}

// ------------------------------------------------------------------------------------------ what the window shows

#[derive(Clone, Serialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct TeachCounts {
    pub usable: usize,
    pub train: usize,
    pub held: usize,
    pub unchecked: usize,
    pub left_out: usize,
    pub folders: usize,
    pub problems: Vec<String>,
}

impl TeachCounts {
    fn from_library(c: &library::Counts) -> TeachCounts {
        TeachCounts {
            usable: c.usable,
            train: c.train,
            held: c.held,
            unchecked: c.unchecked,
            left_out: c.left_out,
            folders: c.folders,
            problems: c.problems.clone(),
        }
    }
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ReaderInfo {
    pub id: String,
    pub created: u64,
    pub parent: String,
    pub stamps_trained: usize,
    pub stamps_held: usize,
    pub held_before: f32,
    pub held_after: f32,
    pub fixed: usize,
    pub broken: usize,
    pub steps: usize,
    pub minutes: f32,
    pub passed: bool,
    pub reason: String,
    pub active: bool,
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Status {
    /// "Keep a picture of every stamp I confirm" is on.
    pub enabled: bool,
    pub folder: Option<String>,
    pub default_folder: String,
    pub extra_folders: Vec<String>,
    pub counts: TeachCounts,
    /// How many usable stamps there were when the reader was last taught.
    pub last_total: usize,
    pub new_since_last: usize,
    /// Why a run cannot start yet (`None` = it can).
    pub ready: Option<String>,
    pub running: bool,
    /// The saved reader in use; `None` = the one built into the program.
    pub active: Option<String>,
    /// A newer program brought a different built-in reader than the one the reader in use was taught from.
    pub built_in_changed: bool,
    pub has_built_in: bool,
    pub readers: Vec<ReaderInfo>,
}

#[derive(Clone, Serialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct Progress {
    /// "prepare", "baseline", "train" or "final".
    pub stage: String,
    pub step: usize,
    pub steps: usize,
    pub attempt: usize,
    pub attempts: usize,
    pub loss: f32,
    pub held_start: f32,
    pub held_now: f32,
    pub held_best: f32,
    pub held_n: usize,
    pub eta_sec: u32,
    pub history: Vec<(usize, f32)>,
    pub message: String,
    /// This run was started to go on to its last step even when the test stamps stop improving. It is the choice the run
    /// was STARTED with, sent with every update, so a window that was closed and opened again still says the right thing.
    pub no_early_stop: bool,
}

fn from_train(p: &train::Progress) -> Progress {
    Progress {
        stage: p.phase.clone(),
        step: p.step,
        steps: p.steps,
        attempt: p.attempt,
        attempts: p.attempts,
        loss: p.loss,
        held_start: p.held_start,
        held_now: p.held_now,
        held_best: p.held_best,
        held_n: p.held_n,
        eta_sec: p.eta_sec,
        history: p.history.clone(),
        message: p.message.clone(),
        // filled in by the run, which knows the choice it was started with
        no_early_stop: false,
    }
}

#[derive(Clone, Serialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct Finished {
    pub ok: bool,
    pub cancelled: bool,
    pub error: Option<String>,
    /// A reader that read more of the test stamps right than the one before was found (and saved).
    pub improved: bool,
    /// ...and it passed the test for being clearly better, so it is now in use.
    pub switched: bool,
    pub reason: String,
    pub reader_id: Option<String>,
    /// The reader that was in use before this run (`None` = the built-in one), for Undo.
    pub previous: Option<String>,
    pub held_n: usize,
    pub before: f32,
    pub after: f32,
    pub fixed: usize,
    pub broken: usize,
    pub stamps_trained: usize,
    pub stamps_held: usize,
    pub minutes: f32,
    pub steps: usize,
    pub left_out: usize,
}

fn fail(msg: impl Into<String>) -> Finished {
    let m: String = msg.into();
    Finished { error: Some(m.clone()), reason: m, ..Default::default() }
}

pub fn status(app: &AppHandle) -> Status {
    let state = app.state::<AppState>();
    let s = state.settings();
    let root = learn_root(&state);
    let c = library::count(&folders(&state));
    let last_total = registry::last_total(&root);
    let active = registry::active(&root);
    let built_in_now = registry::fingerprint(bundled::reader_bytes());
    let built_in_changed = active
        .as_deref()
        .and_then(|id| registry::read_meta(&root, id))
        .map_or(false, |m| !m.base.is_empty() && m.base != built_in_now);
    let readers: Vec<ReaderInfo> = registry::list(&root)
        .into_iter()
        .map(|m| {
            let is_active = active.as_deref() == Some(m.id.as_str());
            ReaderInfo {
                id: m.id,
                created: m.created,
                parent: m.parent,
                stamps_trained: m.stamps_trained,
                stamps_held: m.stamps_held,
                held_before: m.held_before,
                held_after: m.held_after,
                fixed: m.fixed,
                broken: m.broken,
                steps: m.steps,
                minutes: m.minutes,
                passed: m.passed,
                reason: m.reason,
                active: is_active,
            }
        })
        .collect();
    Status {
        enabled: s.training.enabled,
        folder: s.training.folder.clone().filter(|f| !f.trim().is_empty()),
        default_folder: default_folder(&state).to_string_lossy().to_string(),
        extra_folders: extra_folders(&state),
        ready: library::readiness(&c),
        new_since_last: c.usable.saturating_sub(last_total),
        counts: TeachCounts::from_library(&c),
        last_total,
        running: running(),
        active,
        built_in_changed,
        has_built_in: !bundled::reader_bytes().is_empty(),
        readers,
    }
}

// ------------------------------------------------------------------------------------------ readers in use

/// Make `id` the reader in use (`None` = the built-in one): saved first, then switched, and put back if the
/// switch fails, so what is on disk and what the engine uses never disagree for long.
fn activate(root: &Path, id: Option<&str>, prev: Option<&str>) -> Result<(), String> {
    match id {
        Some(i) => {
            let bytes = registry::read_model(root, i)?;
            registry::set_active(root, Some(i))?;
            if let Err(e) = stampnet::install_override(&bytes) {
                let _ = registry::set_active(root, prev);
                return Err(e);
            }
            Ok(())
        }
        None => {
            registry::set_active(root, None)?;
            stampnet::clear_override();
            Ok(())
        }
    }
}

/// At start-up: switch to the saved reader that was in use. If it cannot be loaded, the built-in one is used
/// and the app starts as normal.
pub fn apply_active(config_dir: &Path) {
    let root = config_dir.join("learn");
    let Some(id) = registry::active(&root) else {
        stampnet::clear_override();
        return;
    };
    match registry::read_model(&root, &id).and_then(|b| stampnet::install_override(&b)) {
        Ok(()) => logger::write(1, &format!("teaching: using the reader you taught the app (saved as {id})")),
        Err(e) => {
            logger::write(1, &format!("teaching: the reader saved as {id} could not be loaded ({e}); using the built-in reader"));
            let _ = registry::set_active(&root, None);
            stampnet::clear_override();
        }
    }
}

/// Switch to a saved reader (`None` = back to the built-in one).
pub fn use_reader(app: &AppHandle, id: Option<String>) -> Result<(), String> {
    if running() {
        return Err("Stop the teaching run first.".to_string());
    }
    let state = app.state::<AppState>();
    let root = learn_root(&state);
    let prev = registry::active(&root);
    activate(&root, id.as_deref(), prev.as_deref())?;
    logger::write(1, &format!("teaching: now using {}", id.as_deref().unwrap_or("the built-in reader")));
    Ok(())
}

pub fn delete_reader(app: &AppHandle, id: &str) -> Result<(), String> {
    if running() {
        return Err("Stop the teaching run first.".to_string());
    }
    let state = app.state::<AppState>();
    registry::delete(&learn_root(&state), id)
}

/// Write a saved reader's files to `folder`, in the form the repository wants: `stampnet.bin`,
/// `stampnet_check.bin`, `stampnet.txt`, and `mistakes.txt`. `id` = `None` means the reader in use.
pub fn export_reader(app: &AppHandle, id: Option<String>, folder: &str) -> Result<String, String> {
    let state = app.state::<AppState>();
    let root = learn_root(&state);
    let id = match id.or_else(|| registry::active(&root)) {
        Some(i) => i,
        None => {
            return Err("The reader in use is the one built into the program, so there is nothing new to save. Teach it first.".to_string());
        }
    };
    let meta = registry::read_meta(&root, &id).ok_or_else(|| "that reader is not saved".to_string())?;
    let model = registry::read_model(&root, &id)?;
    let check = registry::read_check(&root, &id)?;
    let mistakes = registry::read_mistakes(&root, &id);
    if folder.trim().is_empty() {
        return Err("Choose a folder to save the files in.".to_string());
    }
    let dir = PathBuf::from(folder.trim());
    std::fs::create_dir_all(&dir).map_err(|e| format!("could not create {}: {e}", dir.display()))?;
    registry::atomic_write(&dir.join("stampnet.bin"), &model)?;
    registry::atomic_write(&dir.join("stampnet_check.bin"), &check)?;
    registry::atomic_write(&dir.join("stampnet.txt"), registry::describe(&meta).as_bytes())?;
    registry::atomic_write(&dir.join("mistakes.txt"), mistakes.as_bytes())?;
    logger::write(1, &format!("teaching: saved the reader {id} to {}", dir.display()));
    Ok(format!(
        "Saved stampnet.bin, stampnet_check.bin, stampnet.txt and mistakes.txt in {}. To build this reader into the next version of the program, upload the first three to crates/ember-core/assets in the repository (the same three files your PC trainer writes).",
        dir.display()
    ))
}

// ------------------------------------------------------------------------------------------ the run

/// Start a teaching run in the background. Progress arrives as `teach-progress` events, the end as
/// `teach-finished`. `thorough` = the longer run; `finish` = do not stop early when the test stamps stop improving
/// (the best reader found at any test is still the one kept).
pub fn start(app: &AppHandle, thorough: bool, finish: bool) -> Result<(), String> {
    let state = app.state::<AppState>();
    if RUNNING.swap(true, Ordering::SeqCst) {
        return Err("A teaching run is already going.".to_string());
    }
    // from here on, `busy` clears the flag again however this ends
    let busy = Busy;
    if state.scanning.load(Ordering::SeqCst) {
        return Err("Wait for the folder to finish reading first.".to_string());
    }
    if EXPORTING.load(Ordering::SeqCst) {
        return Err("Wait for the dated copies to finish saving first.".to_string());
    }
    let dirs = folders(&state);
    let counts = library::count(&dirs);
    if let Some(msg) = library::readiness(&counts) {
        return Err(msg);
    }
    // the same count the card shows, so "new since last time" compares like with like
    let total_now = counts.usable;
    CANCEL.store(false, Ordering::SeqCst);
    let app2 = app.clone();
    std::thread::spawn(move || {
        let res = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| run_job(&app2, dirs, thorough, finish, total_now)));
        let fin = match res {
            Ok(f) => f,
            Err(_) => fail("Teaching stopped unexpectedly. Nothing was changed."),
        };
        // free for the next run before the window hears that this one is over
        drop(busy);
        let _ = app2.emit("teach-finished", &fin);
    });
    Ok(())
}

/// The settings of a run. `finish` only turns off stopping early (no limit on tests in a row without progress); the
/// length, the learning rates and the rest stay what `thorough` says.
fn config_for(thorough: bool, finish: bool, threads: usize) -> train::Config {
    let mut cfg = if thorough { train::Config::thorough(threads) } else { train::Config::quick(threads) };
    if finish {
        cfg.patience = usize::MAX;
    }
    cfg
}

fn run_job(app: &AppHandle, dirs: Vec<PathBuf>, thorough: bool, finish: bool, total_now: usize) -> Finished {
    let state = app.state::<AppState>();
    let root = learn_root(&state);
    // Every update says which kind of run this is, so the window never has to remember it.
    let say = |mut p: Progress| {
        p.no_early_stop = finish;
        let _ = app.emit("teach-progress", &p);
    };
    say(Progress { stage: "prepare".to_string(), message: "Getting your stamps ready".to_string(), ..Default::default() });
    let ds = match data::load(&dirs, &mut |done, total| {
        say(Progress { stage: "prepare".to_string(), step: done, steps: total, message: format!("Opening your stamps ({done} of {total})"), ..Default::default() });
    }) {
        Ok(d) => d,
        Err(e) => return fail(e),
    };
    let held_n = ds.held.len();
    if ds.train.len() < train::MIN_TRAIN || held_n < train::MIN_HELD {
        return fail(format!(
            "After opening the pictures there are {} stamps to practise on (at least {} are needed) and {} to test with (at least {}). {} were left out; the list of reasons is in the log.",
            ds.train.len(),
            train::MIN_TRAIN,
            held_n,
            train::MIN_HELD,
            ds.skipped.len()
        ));
    }
    let active = registry::active(&root);
    let base: Vec<u8> = match active.as_deref() {
        Some(id) => match registry::read_model(&root, id) {
            Ok(b) => b,
            Err(e) => return fail(e),
        },
        None => bundled::reader_bytes().to_vec(),
    };
    if base.is_empty() {
        return fail("This copy of the program has no reader to start from.");
    }
    let settings = state.settings();
    let opts = settings.engine.clone();
    let threads = train::default_threads();
    let cfg = config_for(thorough, finish, threads);
    logger::write(
        1,
        &format!(
            "teaching: {} stamps to practise on, {} kept aside to test with, {} left out; starting from {}; {} threads{}",
            ds.train.len(),
            held_n,
            ds.skipped.len(),
            active.as_deref().unwrap_or("the built-in reader"),
            threads,
            if finish { "; not stopping early" } else { "" }
        ),
    );
    if logger::enabled(1) && !ds.skipped.is_empty() {
        logger::write(1, &format!("teaching: left out:\n{}", ds.skipped.join("\n")));
    }
    let outcome = match train::run(&base, &ds, &opts, &cfg, &CANCEL, &mut |p: &train::Progress| {
        say(from_train(p));
    }) {
        Ok(o) => o,
        Err(e) => return fail(e),
    };
    if outcome.cancelled {
        logger::write(1, "teaching: stopped by you; nothing was changed");
        return Finished { cancelled: true, reason: "Stopped. Nothing was changed.".to_string(), ..Default::default() };
    }
    let share = |v: &[bool]| if held_n == 0 { 0.0 } else { v.iter().filter(|b| **b).count() as f32 / held_n as f32 };
    let before = share(&outcome.baseline_ok);
    let after = share(&outcome.best_ok);
    let gate = train::gate(&outcome.baseline_ok, &outcome.best_ok, outcome.fp_before, outcome.fp_after);
    let mut fin = Finished {
        ok: true,
        held_n,
        before,
        after,
        fixed: gate.fixed,
        broken: gate.broken,
        stamps_trained: ds.train.len(),
        stamps_held: held_n,
        minutes: outcome.seconds / 60.0,
        steps: outcome.steps,
        left_out: ds.skipped.len(),
        previous: active.clone(),
        ..Default::default()
    };
    // the run finished, so the next offer counts only what is new from here
    let _ = registry::set_last_total(&root, total_now);
    if !outcome.improved {
        fin.reason = "None of the readers it tried got more of the test stamps right than the one you have, so your reader stays as it is. More confirmed stamps, or fixing wrong labels, usually helps.".to_string();
        logger::write(1, &format!("teaching: no improvement ({:.1}% on {held_n} test stamps)", before * 100.0));
        return fin;
    }
    let params = match Params::from_esn1(&outcome.best) {
        Ok(p) => p,
        Err(e) => return fail(e),
    };
    let check = train::check_file(&params);
    let mut eo = opts.clone();
    eo.min_year = 1900;
    eo.max_year = 2099;
    eo.date_hints = Vec::new();
    let mistakes = match stampnet::parse(&outcome.best) {
        Some(net) => train::mistakes_text(&net, &ds.train, &ds.held, &eo, threads),
        None => String::new(),
    };
    let meta = registry::Meta {
        parent: active.clone().unwrap_or_default(),
        base: registry::fingerprint(bundled::reader_bytes()),
        stamps_trained: ds.train.len(),
        stamps_held: held_n,
        held_before: before,
        held_after: after,
        fixed: gate.fixed,
        broken: gate.broken,
        steps: outcome.steps,
        minutes: outcome.seconds / 60.0,
        passed: gate.passed,
        reason: gate.reason.clone(),
        ..Default::default()
    };
    let saved = match registry::save(&root, meta, &outcome.best, &check, &mistakes) {
        Ok(m) => m,
        Err(e) => return fail(e),
    };
    fin.improved = true;
    fin.reader_id = Some(saved.id.clone());
    fin.reason = gate.reason.clone();
    if gate.passed {
        match activate(&root, Some(&saved.id), active.as_deref()) {
            Ok(()) => fin.switched = true,
            Err(e) => fin.error = Some(format!("The new reader was saved but could not be switched on: {e}")),
        }
    }
    let removed = registry::prune(&root, KEEP_READERS);
    logger::write(
        1,
        &format!(
            "teaching: saved {} ({:.1}% -> {:.1}% on {held_n} test stamps, fixed {}, broken {}); {}; {removed} old readers removed",
            saved.id,
            before * 100.0,
            after * 100.0,
            gate.fixed,
            gate.broken,
            if fin.switched { "switched on" } else { "not switched on" }
        ),
    );
    fin
}

// ------------------------------------------------------------------------------------------ after a new reader

/// Read the photos that are still "check" or "no stamp" again with the reader now in use. Photos you confirmed or
/// left undated are never touched, and what is found stays "check". Returns how many photos changed.
pub fn reread_unsure(app: &AppHandle) -> Result<usize, String> {
    let state = app.state::<AppState>();
    if running() {
        return Err("Wait for the teaching run to finish first.".to_string());
    }
    if state.scanning.load(Ordering::SeqCst) {
        return Err("Wait for the folder to finish reading first.".to_string());
    }
    let settings = state.settings();
    let jobs: Vec<(usize, String)> = {
        let recs = state.records.lock().map_err(|_| "busy".to_string())?;
        recs.iter()
            .filter(|r| matches!(r.status, ReviewStatus::Check | ReviewStatus::NoStamp) && r.error.is_none())
            .map(|r| (r.id, r.path.clone()))
            .collect()
    };
    if jobs.is_empty() {
        return Ok(0);
    }
    let changed = AtomicUsize::new(0);
    let work = |job: &(usize, String)| {
        let (id, path) = (job.0, &job.1);
        let Ok(img) = ember_core::load_rgb(Path::new(path)) else { return };
        let (analysis, enhanced) = ember_core::analyze_image_ex(&img, &settings.engine);
        let _ = ember_core::diag::take();
        let updated = state.update_record(id, |r| {
            if r.path != *path || matches!(r.status, ReviewStatus::Confirmed | ReviewStatus::Skipped) {
                return;
            }
            let (old_date, old_status) = (r.date.clone(), r.status);
            r.analysis = Some(analysis);
            r.enhanced = enhanced;
            r.hinted = false;
            r.swapped = false;
            r.suggested = None;
            r.note = None;
            r.status = ReviewStatus::Pending;
            decide::apply(r, &settings);
            if r.date != old_date || r.status != old_status {
                changed.fetch_add(1, Ordering::SeqCst);
            }
        });
        if let Ok(rec) = updated {
            let _ = app.emit("scan-item", &rec);
        }
    };
    // one photo that makes the engine panic must not take the rest with it
    let guarded = |job: &(usize, String)| {
        if std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| work(job))).is_err() {
            logger::write(1, &format!("teaching: reading photo #{} again failed unexpectedly; skipped", job.0));
        }
    };
    let threads = std::thread::available_parallelism().map(|n| n.get().saturating_sub(1).clamp(1, 4)).unwrap_or(2);
    match rayon::ThreadPoolBuilder::new().num_threads(threads).build() {
        Ok(p) => p.install(|| jobs.par_iter().for_each(|j| guarded(j))),
        Err(_) => jobs.iter().for_each(|j| guarded(j)),
    }
    // neighbouring photos may help the ones that are still unsure, and the notes need refreshing
    consensus::after_scan(app);
    Ok(changed.load(Ordering::SeqCst))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finishing_the_training_turns_off_stopping_early_and_nothing_else() {
        let usual = config_for(true, false, 3);
        let finish = config_for(true, true, 3);
        assert_eq!(usual.patience, 8);
        assert_eq!(finish.patience, usize::MAX);
        assert_eq!(finish.max_steps, usual.max_steps);
        assert_eq!(finish.eval_every, usual.eval_every);
        assert_eq!(finish.frozen, usual.frozen);
        assert_eq!(finish.threads, usual.threads);
        assert_eq!(finish.lrs, usual.lrs);
        // the same holds for the short run
        assert_eq!(config_for(false, false, 1).patience, 4);
        assert_eq!(config_for(false, true, 1).patience, usize::MAX);
        assert_eq!(config_for(false, true, 1).max_steps, 1200);
    }

    /// Every update says which kind of run it belongs to, as a plain true/false the window can read.
    #[test]
    fn every_progress_update_says_whether_this_run_stops_early() {
        let on = serde_json::to_value(Progress { no_early_stop: true, ..Default::default() }).unwrap();
        assert_eq!(on["noEarlyStop"], serde_json::json!(true));
        let off = serde_json::to_value(Progress::default()).unwrap();
        assert_eq!(off["noEarlyStop"], serde_json::json!(false));
    }
}
