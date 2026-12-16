//! The readers the app has taught itself: where they are kept, which one is in use, and how to go back.
//!
//! Plain files, no database and no extra libraries (so it can be tested here, and a damaged file can be fixed
//! with Notepad):
//!
//! ```text
//! <root>/reader/<id>/model.bin     the reader (an ESN1 file)
//!                    check.bin     the stampnet_check.bin that goes with it
//!                    mistakes.txt  what it still reads differently from your labels
//!                    meta.txt      the numbers about the run - written LAST, so a half-saved reader never shows up
//! <root>/active.txt                the id in use, or "builtin" (or no file) for the reader built into the program
//! <root>/last-run.txt              how many usable stamps there were at the last run (to say how many are new)
//! ```
//!
//! Nothing here switches the engine to a reader; that is the app's job (`stampnet::install_override`). This module
//! only keeps the files, and refuses anything that could escape the folder: an id is digits and dashes, nothing
//! else, so `../x` can never name a path.

use std::fs;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

/// What `active.txt` holds when the reader built into the program is the one in use.
pub const BUILT_IN: &str = "builtin";

/// The numbers about one run.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Meta {
    pub id: String,
    /// Seconds since 1970.
    pub created: u64,
    /// The reader it started from (an id), or empty for the one built into the program.
    pub parent: String,
    /// The fingerprint of the built-in reader this one descends from. When a newer program brings a different
    /// built-in reader, this no longer matches, and the app says so.
    pub base: String,
    pub stamps_trained: usize,
    pub stamps_held: usize,
    /// The share of the kept-aside stamps read exactly right: by the reader it started from, and by this one.
    pub held_before: f32,
    pub held_after: f32,
    pub fixed: usize,
    pub broken: usize,
    pub steps: usize,
    pub minutes: f32,
    /// True when it was clearly better and was switched on.
    pub passed: bool,
    pub reason: String,
    pub bytes: usize,
    pub fingerprint: String,
}

/// An id is digits and dashes only (it is a time in seconds, with `-2`, `-3` ... if two are saved in the same
/// second). Anything else could name a path outside the folder.
pub fn valid_id(id: &str) -> bool {
    !id.is_empty() && id.len() <= 40 && id.chars().all(|c| c.is_ascii_digit() || c == '-')
}

/// A short fingerprint of a file (FNV-1a), to notice a file that was changed or cut short.
pub fn fingerprint(b: &[u8]) -> String {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for x in b {
        h ^= *x as u64;
        h = h.wrapping_mul(0x0000_0100_0000_01b3);
    }
    format!("{h:016x}")
}

pub fn now_secs() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

/// Write a file so that it is never half written: to a temporary name first, then renamed over the real one.
/// The temporary name is the WHOLE file name plus `.emberstamp-tmp`. (Replacing the extension instead gave `a.json` and
/// `a.txt` the same temporary file, and a failed write left it behind.)
pub fn atomic_write(path: &Path, data: &[u8]) -> Result<(), String> {
    if let Some(p) = path.parent() {
        fs::create_dir_all(p).map_err(|e| format!("could not create {}: {e}", p.display()))?;
    }
    let mut name = path.file_name().map(|n| n.to_os_string()).unwrap_or_default();
    name.push(".emberstamp-tmp");
    let tmp = path.with_file_name(name);
    if let Err(e) = fs::write(&tmp, data) {
        let _ = fs::remove_file(&tmp);
        return Err(format!("could not write {}: {e}", tmp.display()));
    }
    fs::rename(&tmp, path).map_err(|e| {
        let _ = fs::remove_file(&tmp);
        format!("could not write {}: {e}", path.display())
    })
}

fn dir_of(root: &Path, id: &str) -> PathBuf {
    root.join("reader").join(id)
}

fn clean(s: &str) -> String {
    s.replace(&['\r', '\n'][..], " ")
}

pub fn meta_to_text(m: &Meta) -> String {
    format!(
        "id={}\ncreated={}\nparent={}\nbase={}\nstamps_trained={}\nstamps_held={}\nheld_before={}\nheld_after={}\nfixed={}\nbroken={}\nsteps={}\nminutes={}\npassed={}\nreason={}\nbytes={}\nfingerprint={}\n",
        m.id,
        m.created,
        m.parent,
        m.base,
        m.stamps_trained,
        m.stamps_held,
        m.held_before,
        m.held_after,
        m.fixed,
        m.broken,
        m.steps,
        m.minutes,
        m.passed,
        clean(&m.reason),
        m.bytes,
        m.fingerprint
    )
}

/// Read a `meta.txt`. Lines it does not know are ignored; `None` when there is no valid id.
pub fn meta_from_text(t: &str) -> Option<Meta> {
    let mut m = Meta::default();
    for line in t.lines() {
        let Some((k, v)) = line.split_once('=') else { continue };
        let v = v.trim();
        match k.trim() {
            "id" => m.id = v.to_string(),
            "created" => m.created = v.parse().unwrap_or(0),
            "parent" => m.parent = v.to_string(),
            "base" => m.base = v.to_string(),
            "stamps_trained" => m.stamps_trained = v.parse().unwrap_or(0),
            "stamps_held" => m.stamps_held = v.parse().unwrap_or(0),
            "held_before" => m.held_before = v.parse().unwrap_or(0.0),
            "held_after" => m.held_after = v.parse().unwrap_or(0.0),
            "fixed" => m.fixed = v.parse().unwrap_or(0),
            "broken" => m.broken = v.parse().unwrap_or(0),
            "steps" => m.steps = v.parse().unwrap_or(0),
            "minutes" => m.minutes = v.parse().unwrap_or(0.0),
            "passed" => m.passed = v == "true",
            "reason" => m.reason = v.to_string(),
            "bytes" => m.bytes = v.parse().unwrap_or(0),
            "fingerprint" => m.fingerprint = v.to_string(),
            _ => {}
        }
    }
    if valid_id(&m.id) {
        Some(m)
    } else {
        None
    }
}

/// A new id: the time in seconds, with `-2`, `-3` ... when that second is taken.
pub fn new_id(root: &Path) -> String {
    let base = now_secs().to_string();
    if !dir_of(root, &base).exists() {
        return base;
    }
    let mut n = 2u32;
    loop {
        let id = format!("{base}-{n}");
        if !dir_of(root, &id).exists() {
            return id;
        }
        n += 1;
    }
}

/// Save a reader and the numbers about its run. Returns the saved `Meta` (with its id, time, size and fingerprint
/// filled in). Nothing is left behind if any part cannot be written.
pub fn save(root: &Path, mut meta: Meta, model: &[u8], check: &[u8], mistakes: &str) -> Result<Meta, String> {
    if model.is_empty() {
        return Err("there is no reader to save".to_string());
    }
    let id = new_id(root);
    let parent = std::mem::take(&mut meta.parent);
    meta.parent = if valid_id(&parent) { parent } else { String::new() };
    meta.id = id.clone();
    meta.created = now_secs();
    meta.bytes = model.len();
    meta.fingerprint = fingerprint(model);
    meta.reason = clean(&meta.reason);
    let d = dir_of(root, &id);
    let written = (|| -> Result<(), String> {
        atomic_write(&d.join("model.bin"), model)?;
        atomic_write(&d.join("check.bin"), check)?;
        atomic_write(&d.join("mistakes.txt"), mistakes.as_bytes())?;
        atomic_write(&d.join("meta.txt"), meta_to_text(&meta).as_bytes())
    })();
    match written {
        Ok(()) => Ok(meta),
        Err(e) => {
            let _ = fs::remove_dir_all(&d);
            Err(e)
        }
    }
}

pub fn read_meta(root: &Path, id: &str) -> Option<Meta> {
    if !valid_id(id) {
        return None;
    }
    let text = fs::read_to_string(dir_of(root, id).join("meta.txt")).ok()?;
    let m = meta_from_text(&text)?;
    if m.id == id {
        Some(m)
    } else {
        None
    }
}

/// Every saved reader, newest first.
pub fn list(root: &Path) -> Vec<Meta> {
    let mut out: Vec<Meta> = Vec::new();
    let Ok(rd) = fs::read_dir(root.join("reader")) else { return out };
    for e in rd.flatten() {
        let Some(name) = e.file_name().to_str().map(|s| s.to_string()) else { continue };
        if let Some(m) = read_meta(root, &name) {
            out.push(m);
        }
    }
    out.sort_by(|a, b| b.created.cmp(&a.created).then_with(|| b.id.cmp(&a.id)));
    out
}

/// The reader's file. Refuses a file that no longer matches its fingerprint (changed, or cut short).
pub fn read_model(root: &Path, id: &str) -> Result<Vec<u8>, String> {
    if !valid_id(id) {
        return Err("that is not a saved reader".to_string());
    }
    let bytes = fs::read(dir_of(root, id).join("model.bin")).map_err(|e| format!("could not read the saved reader: {e}"))?;
    if let Some(m) = read_meta(root, id) {
        if !m.fingerprint.is_empty() && m.fingerprint != fingerprint(&bytes) {
            return Err("the saved reader file is damaged".to_string());
        }
    }
    Ok(bytes)
}

pub fn read_check(root: &Path, id: &str) -> Result<Vec<u8>, String> {
    if !valid_id(id) {
        return Err("that is not a saved reader".to_string());
    }
    fs::read(dir_of(root, id).join("check.bin")).map_err(|e| format!("could not read the saved reader's check file: {e}"))
}

/// What the reader still reads differently from your labels (empty when there is no such file).
pub fn read_mistakes(root: &Path, id: &str) -> String {
    if !valid_id(id) {
        return String::new();
    }
    fs::read_to_string(dir_of(root, id).join("mistakes.txt")).unwrap_or_default()
}

/// The reader in use: `None` for the one built into the program (also when the file is missing, or the reader it
/// names has been removed).
pub fn active(root: &Path) -> Option<String> {
    let t = fs::read_to_string(root.join("active.txt")).ok()?;
    let id = t.trim();
    if id == BUILT_IN || !valid_id(id) {
        return None;
    }
    read_meta(root, id)?;
    Some(id.to_string())
}

/// Remember which reader is in use (`None` = the one built into the program).
pub fn set_active(root: &Path, id: Option<&str>) -> Result<(), String> {
    let text = match id {
        Some(i) => {
            if !valid_id(i) || read_meta(root, i).is_none() {
                return Err("that reader is not saved".to_string());
            }
            i
        }
        None => BUILT_IN,
    };
    atomic_write(&root.join("active.txt"), text.as_bytes())
}

/// Remove a saved reader. The one in use cannot be removed.
pub fn delete(root: &Path, id: &str) -> Result<(), String> {
    if !valid_id(id) {
        return Err("that is not a saved reader".to_string());
    }
    if active(root).as_deref() == Some(id) {
        return Err("that reader is in use; switch to another one first".to_string());
    }
    fs::remove_dir_all(dir_of(root, id)).map_err(|e| format!("could not remove it: {e}"))
}

/// Keep the `keep` newest readers (and the one in use, whatever its age); remove the rest. Returns how many.
pub fn prune(root: &Path, keep: usize) -> usize {
    let act = active(root);
    let mut kept = 0usize;
    let mut removed = 0usize;
    for m in list(root) {
        if act.as_deref() == Some(m.id.as_str()) {
            continue;
        }
        if kept < keep {
            kept += 1;
            continue;
        }
        if fs::remove_dir_all(dir_of(root, &m.id)).is_ok() {
            removed += 1;
        }
    }
    removed
}

/// How many usable stamps there were when the reader was last taught (0 if never).
pub fn last_total(root: &Path) -> usize {
    fs::read_to_string(root.join("last-run.txt")).ok().and_then(|t| t.trim().parse().ok()).unwrap_or(0)
}

pub fn set_last_total(root: &Path, n: usize) -> Result<(), String> {
    atomic_write(&root.join("last-run.txt"), n.to_string().as_bytes())
}

/// The `stampnet.txt` that goes with a reader when its files are saved for the repository.
pub fn describe(m: &Meta) -> String {
    let from = if m.parent.is_empty() { "the reader built into the program".to_string() } else { format!("the reader saved as {}", m.parent) };
    format!(
        "Emberstamp reader, taught inside the app\n\
         taught on {} of your stamps; {} more were kept aside and never trained on\n\
         started from {}\n\
         of the kept-aside stamps, it read {:.1}% exactly right before and {:.1}% after ({} fixed, {} broken)\n\
         {} steps in {:.1} minutes\n\
         fingerprint {}\n",
        m.stamps_trained,
        m.stamps_held,
        from,
        m.held_before * 100.0,
        m.held_after * 100.0,
        m.fixed,
        m.broken,
        m.steps,
        m.minutes,
        m.fingerprint
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(tag: &str) -> PathBuf {
        let nanos = SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0);
        let d = std::env::temp_dir().join(format!("ember-registry-{tag}-{}-{nanos}", std::process::id()));
        fs::create_dir_all(&d).expect("a temp folder");
        d
    }

    fn meta(before: f32, after: f32) -> Meta {
        Meta {
            stamps_trained: 100,
            stamps_held: 30,
            held_before: before,
            held_after: after,
            fixed: 5,
            broken: 1,
            steps: 600,
            minutes: 7.5,
            passed: true,
            reason: "It fixed 5 and broke 1.".to_string(),
            ..Default::default()
        }
    }

    #[test]
    fn a_write_leaves_no_temporary_file_and_files_with_one_stem_do_not_share_one() {
        let root = temp_dir("atomic");
        atomic_write(&root.join("a.json"), b"one").unwrap();
        atomic_write(&root.join("a.txt"), b"two").unwrap();
        assert_eq!(fs::read(root.join("a.json")).unwrap(), b"one");
        assert_eq!(fs::read(root.join("a.txt")).unwrap(), b"two");
        let names: Vec<String> = fs::read_dir(&root).unwrap().flatten().map(|e| e.file_name().to_string_lossy().to_string()).collect();
        assert!(names.iter().all(|n| !n.contains("tmp")), "{names:?}");
        // writing again replaces what was there
        atomic_write(&root.join("a.json"), b"three").unwrap();
        assert_eq!(fs::read(root.join("a.json")).unwrap(), b"three");
        // a write that cannot be finished (the target is a folder) leaves nothing behind
        fs::create_dir_all(root.join("dir")).unwrap();
        assert!(atomic_write(&root.join("dir"), b"x").is_err());
        assert!(!root.join("dir.emberstamp-tmp").exists());
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn a_saved_reader_comes_back_with_its_numbers_and_files() {
        let root = temp_dir("save");
        let m = save(&root, meta(0.8, 0.9), b"ESN1-pretend", b"check", "mistakes").expect("saves");
        assert!(valid_id(&m.id));
        assert_eq!(m.bytes, 12);
        let all = list(&root);
        assert_eq!(all.len(), 1);
        assert_eq!(all[0], m);
        assert_eq!(all[0].stamps_trained, 100);
        assert!((all[0].held_after - 0.9).abs() < 1e-6 && all[0].passed);
        assert_eq!(read_model(&root, &m.id).unwrap(), b"ESN1-pretend");
        assert_eq!(read_check(&root, &m.id).unwrap(), b"check");
        assert_eq!(read_mistakes(&root, &m.id), "mistakes");
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn nothing_is_saved_for_an_empty_reader() {
        let root = temp_dir("empty");
        assert!(save(&root, meta(0.8, 0.9), b"", b"c", "m").is_err());
        assert!(list(&root).is_empty());
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn two_readers_saved_in_the_same_second_get_different_ids() {
        let root = temp_dir("ids");
        let a = save(&root, meta(0.1, 0.2), b"a", b"c", "").unwrap();
        let b = save(&root, meta(0.2, 0.3), b"b", b"c", "").unwrap();
        assert_ne!(a.id, b.id);
        assert_eq!(list(&root).len(), 2);
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn the_built_in_reader_is_in_use_until_one_is_chosen_and_a_vanished_one_means_the_built_in_again() {
        let root = temp_dir("active");
        assert_eq!(active(&root), None);
        let m = save(&root, meta(0.8, 0.9), b"x", b"c", "").unwrap();
        set_active(&root, Some(&m.id)).unwrap();
        assert_eq!(active(&root).as_deref(), Some(m.id.as_str()));
        // the files are removed by hand: the app must fall back, not stay pointed at nothing
        fs::remove_dir_all(dir_of(&root, &m.id)).unwrap();
        assert_eq!(active(&root), None);
        // back to the built-in one on purpose
        let n = save(&root, meta(0.8, 0.9), b"y", b"c", "").unwrap();
        set_active(&root, Some(&n.id)).unwrap();
        set_active(&root, None).unwrap();
        assert_eq!(active(&root), None);
        // a reader that is not saved cannot be made the one in use
        assert!(set_active(&root, Some("123456")).is_err());
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn the_reader_in_use_cannot_be_deleted_but_the_others_can() {
        let root = temp_dir("delete");
        let a = save(&root, meta(0.1, 0.2), b"a", b"c", "").unwrap();
        let b = save(&root, meta(0.2, 0.3), b"b", b"c", "").unwrap();
        set_active(&root, Some(&b.id)).unwrap();
        assert!(delete(&root, &b.id).is_err());
        delete(&root, &a.id).unwrap();
        assert_eq!(list(&root).len(), 1);
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn ids_that_are_not_ids_are_refused_so_a_path_cannot_escape() {
        let root = temp_dir("bad");
        for bad in ["", "..", "../x", "a/b", "1 2", "x", "1/../2", "C:\\x"] {
            assert!(!valid_id(bad), "{bad:?}");
            assert!(read_model(&root, bad).is_err());
            assert!(read_check(&root, bad).is_err());
            assert!(set_active(&root, Some(bad)).is_err());
            assert!(delete(&root, bad).is_err());
            assert!(read_meta(&root, bad).is_none());
            assert_eq!(read_mistakes(&root, bad), "");
        }
        assert!(valid_id("1765000000") && valid_id("1765000000-2"));
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn a_reader_file_that_was_changed_or_cut_short_is_refused() {
        let root = temp_dir("tamper");
        let m = save(&root, meta(0.8, 0.9), b"the real reader", b"c", "").unwrap();
        fs::write(dir_of(&root, &m.id).join("model.bin"), b"the real").unwrap();
        assert!(read_model(&root, &m.id).is_err());
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn pruning_keeps_the_newest_and_the_one_in_use() {
        let root = temp_dir("prune");
        let ids: Vec<String> = (0..5).map(|i| save(&root, meta(0.1, 0.2), &[i as u8 + 1], b"c", "").unwrap().id).collect();
        set_active(&root, Some(&ids[0])).unwrap();
        assert_eq!(prune(&root, 2), 2);
        let left: Vec<String> = list(&root).into_iter().map(|m| m.id).collect();
        assert_eq!(left.len(), 3);
        for want in [&ids[0], &ids[3], &ids[4]] {
            assert!(left.contains(want), "{want} should be kept; kept {left:?}");
        }
        // nothing more to remove
        assert_eq!(prune(&root, 2), 0);
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn the_meta_file_reads_back_and_ignores_what_it_does_not_know() {
        let mut m = meta(0.8125, 0.9);
        m.id = "1765000000-2".to_string();
        m.created = 1_765_000_000;
        m.parent = "1764000000".to_string();
        m.base = fingerprint(b"the built-in reader");
        m.fingerprint = fingerprint(b"abc");
        m.bytes = 3;
        let t = meta_to_text(&m);
        assert_eq!(meta_from_text(&t), Some(m.clone()));
        // windows line ends, a line it does not know
        let messy = format!("{}something=new\r\n", t.replace('\n', "\r\n"));
        assert_eq!(meta_from_text(&messy), Some(m.clone()));
        // a reason with a line break is kept on one line
        let mut r = m.clone();
        r.reason = "two\nlines".to_string();
        assert_eq!(meta_from_text(&meta_to_text(&r)).unwrap().reason, "two lines");
        // no id, or a bad one: not a reader
        assert_eq!(meta_from_text("fixed=3\n"), None);
        assert_eq!(meta_from_text("id=../x\n"), None);
        // a file saved before `base` existed still reads (the base is just empty)
        let old = t.lines().filter(|l| !l.starts_with("base=")).collect::<Vec<_>>().join("\n");
        assert_eq!(meta_from_text(&old).map(|x| x.base), Some(String::new()));
    }

    #[test]
    fn the_last_total_and_the_file_description() {
        let root = temp_dir("last");
        assert_eq!(last_total(&root), 0);
        set_last_total(&root, 625).unwrap();
        assert_eq!(last_total(&root), 625);
        let mut m = meta(0.857, 0.9);
        m.fingerprint = "abc".to_string();
        let d = describe(&m);
        assert!(d.contains("taught on 100 of your stamps; 30 more"), "{d}");
        assert!(d.contains("85.7% exactly right before and 90.0% after (5 fixed, 1 broken)"), "{d}");
        assert!(d.contains("started from the reader built into the program"), "{d}");
        m.parent = "123".to_string();
        assert!(describe(&m).contains("started from the reader saved as 123"));
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn the_fingerprint_changes_when_one_byte_does() {
        assert_eq!(fingerprint(b"abc"), fingerprint(b"abc"));
        assert_ne!(fingerprint(b"abc"), fingerprint(b"abd"));
        assert_ne!(fingerprint(b"abc"), fingerprint(b"abcd"));
        assert_eq!(fingerprint(b"").len(), 16);
    }
}
