//! RetroDate used to be called Emberstamp. The program keeps its settings, the readers and finders it taught itself, the
//! pictures of confirmed stamps and your remembered review work in a folder named after its bundle identifier, and the new
//! name has a new identifier - so without this the new program would start with none of it.
//!
//! [`adopt_old_data`] copies the old folder across once, the first time the new program starts:
//! * It is a COPY. The old folder is left exactly as it was, so nothing can be lost (and the old program, if it is still
//!   installed, keeps working).
//! * It happens only when the new folder does not exist yet and the old one does.
//! * It is built in a temporary folder next to the new one and renamed into place at the end, so a copy that is interrupted
//!   leaves no half-filled folder behind (the next start simply tries again).
//! * Folders called `run` (the finder's training set, rebuilt every time it teaches) are not copied: they can be hundreds of
//!   megabytes.
//! * A path INSIDE the old folder that was saved in the settings or in the list of extra labelled folders (the pictures-of-stamps
//!   folder is saved as a full path) is rewritten to the new folder, so the new program does not keep reaching into the old one.
//!   Folders you chose yourself somewhere else are not touched.

use std::fs;
use std::io;
use std::path::Path;

/// The folder name (the bundle identifier) the program had when it was called Emberstamp.
pub const OLD_IDENTIFIER: &str = "io.github.tomtechch.emberstamp";

/// Small text files that can hold a full path into the old folder.
const PATH_FILES: [&str; 2] = ["settings.json", "learn/folders.txt"];

fn copy_tree(from: &Path, to: &Path) -> io::Result<()> {
    fs::create_dir_all(to)?;
    for entry in fs::read_dir(from)? {
        let entry = entry?;
        let kind = entry.file_type()?;
        let target = to.join(entry.file_name());
        if kind.is_dir() {
            if entry.file_name().to_string_lossy() == "run" {
                continue;
            }
            copy_tree(&entry.path(), &target)?;
        } else if kind.is_file() {
            fs::copy(entry.path(), &target)?;
        }
        // a link is not followed or copied
    }
    Ok(())
}

/// Make the paths in the copied files point at the new folder (`new_name` is the new folder's own name).
fn point_paths_at(copy: &Path, new_name: &str) {
    for rel in PATH_FILES {
        let path = copy.join(rel);
        let Ok(text) = fs::read_to_string(&path) else { continue };
        if text.contains(OLD_IDENTIFIER) {
            let _ = fs::write(&path, text.replace(OLD_IDENTIFIER, new_name));
        }
    }
}

/// Copy the old program's data folder to `new_dir` (the new program's config folder) when there is something to copy and
/// nothing there yet. `Ok(true)` when it copied, `Ok(false)` when there was nothing to do.
pub fn adopt_old_data(new_dir: &Path) -> Result<bool, String> {
    if new_dir.exists() {
        return Ok(false);
    }
    let (Some(parent), Some(name)) = (new_dir.parent(), new_dir.file_name()) else { return Ok(false) };
    let old = parent.join(OLD_IDENTIFIER);
    if !old.is_dir() {
        return Ok(false);
    }
    let name = name.to_string_lossy().to_string();
    let tmp = parent.join(format!("{name}.copying"));
    // a copy left unfinished by an earlier start is only ever a copy: throw it away and begin again
    let _ = fs::remove_dir_all(&tmp);
    if let Err(e) = copy_tree(&old, &tmp) {
        let _ = fs::remove_dir_all(&tmp);
        return Err(format!("could not copy {}: {e}", old.display()));
    }
    point_paths_at(&tmp, &name);
    if let Err(e) = fs::rename(&tmp, new_dir) {
        let _ = fs::remove_dir_all(&tmp);
        return Err(format!("could not put the copy of {} in place: {e}", old.display()));
    }
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;
    use std::time::{SystemTime, UNIX_EPOCH};

    const NEW_NAME: &str = "io.github.menachemerps.retrodate";

    fn temp(tag: &str) -> PathBuf {
        let nanos = SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0);
        let d = std::env::temp_dir().join(format!("retrodate-migrate-{tag}-{}-{nanos}", std::process::id()));
        fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn the_old_folder_is_copied_once_and_left_exactly_as_it_was() {
        let root = temp("copy");
        let old = root.join(OLD_IDENTIFIER);
        fs::create_dir_all(old.join("learn")).unwrap();
        fs::create_dir_all(old.join("finder/run/dataset")).unwrap();
        fs::create_dir_all(old.join("teaching/crops")).unwrap();
        let settings = r#"{"training":{"folder":"C:\\Users\\me\\AppData\\Roaming\\OLDID\\teaching"}}"#.replace("OLDID", OLD_IDENTIFIER);
        fs::write(old.join("settings.json"), &settings).unwrap();
        fs::write(old.join("work.jsonl"), "one line\n").unwrap();
        fs::write(old.join("learn/folders.txt"), format!("C:\\x\\{OLD_IDENTIFIER}\\more\nD:\\mine\n")).unwrap();
        fs::write(old.join("teaching/crops/a.png"), "png").unwrap();
        fs::write(old.join("finder/run/dataset/big.jpg"), "jpg").unwrap();

        let new = root.join(NEW_NAME);
        assert_eq!(adopt_old_data(&new), Ok(true));

        assert_eq!(fs::read_to_string(new.join("work.jsonl")).unwrap(), "one line\n");
        assert!(new.join("teaching/crops/a.png").is_file());
        assert!(!new.join("finder/run").exists(), "the finder's working folder is rebuilt every time, so it is not copied");
        let s = fs::read_to_string(new.join("settings.json")).unwrap();
        assert!(!s.contains(OLD_IDENTIFIER) && s.contains(NEW_NAME), "{s}");
        let f = fs::read_to_string(new.join("learn/folders.txt")).unwrap();
        assert!(!f.contains(OLD_IDENTIFIER) && f.contains(NEW_NAME) && f.contains("D:\\mine"), "{f}");

        // the old folder is untouched, working folder included
        assert_eq!(fs::read_to_string(old.join("settings.json")).unwrap(), settings);
        assert!(old.join("finder/run/dataset/big.jpg").is_file());
        // no temporary folder is left
        assert!(!root.join(format!("{NEW_NAME}.copying")).exists());

        // the next start does nothing, and never overwrites what the new program has written since
        fs::write(new.join("work.jsonl"), "newer\n").unwrap();
        assert_eq!(adopt_old_data(&new), Ok(false));
        assert_eq!(fs::read_to_string(new.join("work.jsonl")).unwrap(), "newer\n");
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn with_no_old_folder_nothing_happens_and_nothing_is_created() {
        let root = temp("none");
        let new = root.join(NEW_NAME);
        assert_eq!(adopt_old_data(&new), Ok(false));
        assert!(!new.exists());
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn a_copy_an_earlier_start_left_unfinished_is_thrown_away() {
        let root = temp("stale");
        let old = root.join(OLD_IDENTIFIER);
        fs::create_dir_all(&old).unwrap();
        fs::write(old.join("work.jsonl"), "real\n").unwrap();
        let stale = root.join(format!("{NEW_NAME}.copying"));
        fs::create_dir_all(&stale).unwrap();
        fs::write(stale.join("stale.txt"), "half a copy").unwrap();
        let new = root.join(NEW_NAME);
        assert_eq!(adopt_old_data(&new), Ok(true));
        assert!(!new.join("stale.txt").exists());
        assert_eq!(fs::read_to_string(new.join("work.jsonl")).unwrap(), "real\n");
        assert!(!stale.exists());
        let _ = fs::remove_dir_all(&root);
    }
}
