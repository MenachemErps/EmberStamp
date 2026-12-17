//! A copy of everything RetroDate keeps, made on request into a folder the user chooses.
//!
//! What RetroDate keeps - the settings, the readers and finders it taught itself, the pictures of confirmed stamps and the
//! remembered review work - all lives in one folder (the "config folder", named after the program's identifier). It is the
//! most valuable thing the program holds and the one thing "delete app data" removes, so this makes a second copy.
//!
//! * It is a COPY: the data folder is only read, never changed.
//! * The copy goes in a new folder, `RetroDate backup <date>_<time>`, inside the folder the user picked; one that already
//!   exists is never written into (a second backup in the same second gets `-2`).
//! * It is built under a temporary name and renamed at the end, so a copy that is interrupted leaves no half-filled folder
//!   that looks like a backup. The temporary folder is made by the backup itself (`create_dir` fails when the name is
//!   already taken), so the only folder it ever deletes is one it made a moment ago: a folder that is already there under
//!   that name - an earlier copy that was cut short, or anything of the user's that happens to be called that - is never
//!   deleted or written into, and the backup takes the next free name instead. A leftover `.copying` folder from a backup
//!   that was cut short stays where it is; it can be deleted by hand.
//! * The log (`logs`) and the finder's training set (`run`, rebuilt every time it teaches, often hundreds of megabytes) are
//!   left out.
//! * A folder INSIDE the data folder is refused (the copy would copy itself for ever).
//!
//! There is no "restore" button on purpose: putting a backup back means replacing the live data, which is only safe with the
//! program closed. To restore, close RetroDate and copy the contents of a backup folder over the data folder.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

/// Folders that are not kept (at any depth).
const SKIP: [&str; 2] = ["logs", "run"];

/// How many names are tried before giving up (one backup per name: this is far more than anyone has).
const MAX_NAMES: u32 = 1000;

/// What was made.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Backup {
    /// The new folder.
    pub folder: PathBuf,
    /// How many files it holds.
    pub files: usize,
}

/// `2000-02-29_12-00-00` from milliseconds since 1970 (UTC): nothing a file name cannot hold.
fn stamp_name(unix_ms: u64) -> String {
    let s = ember_core::diag::utc_stamp(unix_ms);
    // "YYYY-MM-DD HH:MM:SS.mmm" -> the first 19 characters, with the space and the colons replaced
    s.chars().take(19).map(|c| if c == ' ' { '_' } else if c == ':' { '-' } else { c }).collect()
}

fn copy_tree(from: &Path, to: &Path, files: &mut usize) -> io::Result<()> {
    fs::create_dir_all(to)?;
    for entry in fs::read_dir(from)? {
        let entry = entry?;
        let kind = entry.file_type()?;
        let target = to.join(entry.file_name());
        if kind.is_dir() {
            let name = entry.file_name().to_string_lossy().to_string();
            if SKIP.contains(&name.as_str()) {
                continue;
            }
            copy_tree(&entry.path(), &target, files)?;
        } else if kind.is_file() {
            fs::copy(entry.path(), &target)?;
            *files += 1;
        }
        // a link is not followed or copied
    }
    Ok(())
}

/// Copy `config_dir` into a new folder inside `dest_parent`. `unix_ms` is the time (it names the folder).
pub fn back_up(config_dir: &Path, dest_parent: &Path, unix_ms: u64) -> Result<Backup, String> {
    if !config_dir.is_dir() {
        return Err("RetroDate has not saved anything yet, so there is nothing to back up.".to_string());
    }
    if !dest_parent.is_dir() {
        return Err(format!("{} is not a folder.", dest_parent.display()));
    }
    // Never inside the folder being copied: it would copy its own copy, for ever.
    let src = fs::canonicalize(config_dir).map_err(|e| format!("could not look at the data folder: {e}"))?;
    let dst = fs::canonicalize(dest_parent).map_err(|e| format!("could not look at that folder: {e}"))?;
    if dst.starts_with(&src) {
        return Err("Choose a folder outside RetroDate's own data folder.".to_string());
    }
    let base = format!("RetroDate backup {}", stamp_name(unix_ms));
    // Find a name nothing is using, both for the finished folder and for the temporary one it is built in. The temporary
    // folder is CLAIMED with `create_dir`, which fails when it already exists, so nothing that was there before is ever
    // touched: whatever is deleted below is a folder this call has just made.
    let mut n = 1u32;
    let (target, tmp) = loop {
        if n > MAX_NAMES {
            return Err(format!("could not find a free name for the backup in {}", dest_parent.display()));
        }
        let name = if n == 1 { base.clone() } else { format!("{base}-{n}") };
        n += 1;
        let target = dest_parent.join(&name);
        // `symlink_metadata`, so even a link that points nowhere counts as taken
        if target.symlink_metadata().is_ok() {
            continue;
        }
        let tmp = dest_parent.join(format!("{name}.copying"));
        match fs::create_dir(&tmp) {
            Ok(()) => break (target, tmp),
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(format!("could not start the backup in {}: {e}", dest_parent.display())),
        }
    };
    let mut files = 0usize;
    if let Err(e) = copy_tree(config_dir, &tmp, &mut files) {
        let _ = fs::remove_dir_all(&tmp);
        return Err(format!("could not copy the data: {e}"));
    }
    if let Err(e) = fs::rename(&tmp, &target) {
        let _ = fs::remove_dir_all(&tmp);
        return Err(format!("could not finish the backup: {e}"));
    }
    Ok(Backup { folder: target, files })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn temp(tag: &str) -> PathBuf {
        let nanos = SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0);
        let d = std::env::temp_dir().join(format!("retrodate-backup-{tag}-{}-{nanos}", std::process::id()));
        fs::create_dir_all(&d).unwrap();
        d
    }

    /// A data folder like the real one: settings, a taught reader, a finder, remembered work, a log, and the finder's working set.
    fn data(root: &Path) -> PathBuf {
        let cfg = root.join("data");
        fs::create_dir_all(cfg.join("learn/reader/1")).unwrap();
        fs::create_dir_all(cfg.join("logs")).unwrap();
        fs::create_dir_all(cfg.join("finder/run/dataset")).unwrap();
        fs::write(cfg.join("settings.json"), "{}").unwrap();
        fs::write(cfg.join("work.jsonl"), "a line\n").unwrap();
        fs::write(cfg.join("learn/reader/1/model.bin"), b"weights").unwrap();
        fs::write(cfg.join("finder/a.onnx"), b"onnx").unwrap();
        fs::write(cfg.join("logs/retrodate.log"), "a log").unwrap();
        fs::write(cfg.join("finder/run/dataset/big.jpg"), b"jpg").unwrap();
        cfg
    }

    #[test]
    fn the_names_are_file_safe_and_fixed_for_a_known_time() {
        assert_eq!(stamp_name(951_825_600_000), "2000-02-29_12-00-00");
        assert_eq!(stamp_name(0), "1970-01-01_00-00-00");
    }

    #[test]
    fn everything_but_the_log_and_the_working_set_is_copied_and_the_data_is_left_alone() {
        let root = temp("copy");
        let cfg = data(&root);
        let out = root.join("out");
        fs::create_dir_all(&out).unwrap();

        let b = back_up(&cfg, &out, 951_825_600_000).unwrap();
        assert_eq!(b.folder, out.join("RetroDate backup 2000-02-29_12-00-00"));
        assert_eq!(b.files, 4, "settings, work, the reader and the finder");
        assert_eq!(fs::read_to_string(b.folder.join("settings.json")).unwrap(), "{}");
        assert_eq!(fs::read_to_string(b.folder.join("work.jsonl")).unwrap(), "a line\n");
        assert_eq!(fs::read(b.folder.join("learn/reader/1/model.bin")).unwrap(), b"weights");
        assert_eq!(fs::read(b.folder.join("finder/a.onnx")).unwrap(), b"onnx");
        assert!(!b.folder.join("logs").exists(), "the log is not kept");
        assert!(!b.folder.join("finder/run").exists(), "the finder's working set is not kept");

        // the data is exactly as it was, log and working set included
        assert_eq!(fs::read_to_string(cfg.join("settings.json")).unwrap(), "{}");
        assert!(cfg.join("logs/retrodate.log").is_file());
        assert!(cfg.join("finder/run/dataset/big.jpg").is_file());
        // no temporary folder is left
        let names: Vec<String> = fs::read_dir(&out).unwrap().flatten().map(|e| e.file_name().to_string_lossy().to_string()).collect();
        assert_eq!(names.len(), 1, "{names:?}");
        assert!(!names[0].ends_with(".copying"));
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn a_second_backup_in_the_same_second_is_a_new_folder_and_the_first_is_not_touched() {
        let root = temp("twice");
        let cfg = data(&root);
        let out = root.join("out");
        fs::create_dir_all(&out).unwrap();
        let a = back_up(&cfg, &out, 951_825_600_000).unwrap();
        fs::write(a.folder.join("settings.json"), "changed by hand").unwrap();
        let b = back_up(&cfg, &out, 951_825_600_000).unwrap();
        assert_ne!(a.folder, b.folder);
        assert!(b.folder.file_name().unwrap().to_string_lossy().ends_with("-2"));
        assert_eq!(fs::read_to_string(a.folder.join("settings.json")).unwrap(), "changed by hand", "an existing backup is never written into");
        let c = back_up(&cfg, &out, 951_825_600_000).unwrap();
        assert!(c.folder.file_name().unwrap().to_string_lossy().ends_with("-3"));
        let _ = fs::remove_dir_all(&root);
    }

    /// A folder that is already called like the temporary one (an earlier copy cut short, or something of the user's) is not
    /// deleted and not written into: the backup is made under the next free name.
    #[test]
    fn a_folder_that_is_already_called_like_the_temporary_one_is_never_deleted() {
        let root = temp("tmpname");
        let cfg = data(&root);
        let out = root.join("out");
        fs::create_dir_all(&out).unwrap();
        let theirs = out.join("RetroDate backup 2000-02-29_12-00-00.copying");
        fs::create_dir_all(theirs.join("sub")).unwrap();
        fs::write(theirs.join("sub/keep.txt"), "mine").unwrap();

        let b = back_up(&cfg, &out, 951_825_600_000).unwrap();
        assert_eq!(fs::read_to_string(theirs.join("sub/keep.txt")).unwrap(), "mine", "what was there is untouched");
        assert_eq!(fs::read_dir(&theirs).unwrap().count(), 1, "and nothing was copied into it");
        assert!(b.folder.file_name().unwrap().to_string_lossy().ends_with("-2"), "{:?}", b.folder);
        assert_eq!(b.files, 4);
        assert_eq!(fs::read_to_string(b.folder.join("settings.json")).unwrap(), "{}");
        // the only folders in the destination: theirs, and the finished backup (no temporary folder of ours is left)
        let names: Vec<String> = fs::read_dir(&out).unwrap().flatten().map(|e| e.file_name().to_string_lossy().to_string()).collect();
        assert_eq!(names.len(), 2, "{names:?}");
        assert_eq!(names.iter().filter(|n| n.ends_with(".copying")).count(), 1, "{names:?}");
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn a_folder_inside_the_data_folder_and_the_data_folder_itself_are_refused() {
        let root = temp("inside");
        let cfg = data(&root);
        let inside = cfg.join("sub");
        fs::create_dir_all(&inside).unwrap();
        let e = back_up(&cfg, &inside, 1).unwrap_err();
        assert!(e.contains("outside"), "{e}");
        let e = back_up(&cfg, &cfg, 1).unwrap_err();
        assert!(e.contains("outside"), "{e}");
        // nothing was made in the data folder
        assert_eq!(fs::read_dir(&inside).unwrap().count(), 0);
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn nothing_to_back_up_and_a_destination_that_is_not_a_folder_are_said_plainly() {
        let root = temp("none");
        let out = root.join("out");
        fs::create_dir_all(&out).unwrap();
        let e = back_up(&root.join("not-there"), &out, 1).unwrap_err();
        assert!(e.contains("nothing to back up"), "{e}");
        let cfg = data(&root);
        let e = back_up(&cfg, &root.join("also-not-there"), 1).unwrap_err();
        assert!(e.contains("is not a folder"), "{e}");
        let _ = fs::remove_dir_all(&root);
    }
}
