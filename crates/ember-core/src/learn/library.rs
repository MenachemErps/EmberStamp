//! What is in the teaching folders, counted without opening a single picture (so the window can show it at once),
//! and whether it is enough to learn from.
//!
//! The counts follow the same rules as [`super::data::load`] - an empty or unchecked (`?`) label, a loose box, a
//! label that is not a date, a repeated picture - and the same fixed split of which photos are kept aside to test
//! with. The one difference: a picture is only checked to exist, not decoded, so a damaged or tiny picture is
//! counted here and left out when the run starts. The numbers are "about", and the run says the exact ones.

use super::data::{classes_of, is_held_out, photo_key, read_rows, weight_for};
use super::train::{MIN_HELD, MIN_TRAIN};
use crate::stampnet;
use std::collections::HashSet;
use std::path::PathBuf;

/// The longest label the trainer keeps (the same number as `data::load` uses).
const MAX_LABEL: usize = 24;

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Counts {
    /// Stamps that can be used.
    pub usable: usize,
    /// ...of which this many are practised on...
    pub train: usize,
    /// ...and this many are kept aside to test with.
    pub held: usize,
    /// Rows whose label starts with `?` (not checked yet).
    pub unchecked: usize,
    /// Rows left out for another reason (no label, a loose box, not a date, no picture).
    pub left_out: usize,
    /// Folders that have a `labels.csv`.
    pub folders: usize,
    /// Folders that could not be read, each with the reason.
    pub problems: Vec<String>,
}

/// Count what the given folders hold.
pub fn count(dirs: &[PathBuf]) -> Counts {
    let mut c = Counts::default();
    let mut seen: HashSet<String> = HashSet::new();
    for d in dirs {
        let rows = match read_rows(d) {
            Ok(r) => r,
            Err(e) => {
                c.problems.push(e);
                continue;
            }
        };
        c.folders += 1;
        for row in rows {
            let path_text = row.image.to_string_lossy().to_string();
            if !seen.insert(path_text.to_lowercase()) {
                continue;
            }
            let text = row.text.trim().replace(&['\u{2019}', '\u{2018}', '`', '\u{b4}'][..], "'");
            if text.is_empty() {
                c.left_out += 1;
                continue;
            }
            if text.starts_with('?') {
                c.unchecked += 1;
                continue;
            }
            if weight_for(&row.how).is_none() {
                c.left_out += 1;
                continue;
            }
            let label = stampnet::tidy(&text);
            if label.chars().count() > MAX_LABEL || !label.chars().any(|ch| ch.is_ascii_digit()) || classes_of(&label).is_none() {
                c.left_out += 1;
                continue;
            }
            if !row.image.is_file() {
                c.left_out += 1;
                continue;
            }
            c.usable += 1;
            if is_held_out(&photo_key(&row.photo, &path_text)) {
                c.held += 1;
            } else {
                c.train += 1;
            }
        }
    }
    c
}

/// `None` when there is enough to learn from; otherwise a plain sentence saying what is missing.
pub fn readiness(c: &Counts) -> Option<String> {
    if c.usable == 0 {
        return Some(
            "There are no stamps to learn from yet. Turn on \"Keep a picture of every stamp I confirm\" and confirm some dates, or add a folder of labelled stamps."
                .to_string(),
        );
    }
    if c.train < MIN_TRAIN || c.held < MIN_HELD {
        return Some(format!(
            "Not enough yet: {} stamps to practise on (at least {} are needed) and {} to test with (at least {}). Confirm more dates, or add a folder of labelled stamps.",
            c.train, MIN_TRAIN, c.held, MIN_HELD
        ));
    }
    None
}

#[cfg(test)]
mod tests {
    use super::super::data;
    use super::*;
    use image::RgbImage;
    use std::path::Path;

    fn temp_dir(tag: &str) -> PathBuf {
        let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0);
        let d = std::env::temp_dir().join(format!("ember-library-{tag}-{}-{nanos}", std::process::id()));
        std::fs::create_dir_all(&d).expect("a temp folder");
        d
    }

    fn write_png(path: &Path) {
        RgbImage::from_pixel(120, 30, image::Rgb([200, 100, 40])).save(path).expect("a picture");
    }

    fn folder_with_stamps(tag: &str, n: usize) -> PathBuf {
        let dir = temp_dir(tag);
        std::fs::create_dir_all(dir.join("crops")).unwrap();
        let mut csv = String::from("image,text,photo,how\n");
        for i in 0..n {
            write_png(&dir.join("crops").join(format!("{i}.png")));
            csv.push_str(&format!("crops/{i}.png,6 17 '03,c:/scans/{tag}/{i}.jpg,you drew the box\n"));
        }
        // the same picture twice, an unchecked one, an empty label, a loose box, a picture that is not there
        csv.push_str(&format!("crops/0.png,6 17 '03,c:/scans/{tag}/0.jpg,you drew the box\n"));
        csv.push_str("crops/u.png,? 1 1 '03,c:/scans/u.jpg,check\n");
        csv.push_str("crops/e.png,,c:/scans/e.jpg,read\n");
        csv.push_str("crops/l.png,7 1 '03,c:/scans/l.jpg,loose\n");
        csv.push_str("crops/missing.png,7 1 '03,c:/scans/m.jpg,read\n");
        std::fs::write(dir.join("labels.csv"), csv).unwrap();
        dir
    }

    #[test]
    fn the_counts_match_what_loading_finds_when_every_picture_is_fine() {
        let dir = folder_with_stamps("match", 30);
        let c = count(&[dir.clone()]);
        let ds = data::load(&[dir.clone()], &mut |_, _| {}).expect("loads");
        assert_eq!(c.usable, 30);
        assert_eq!(c.usable, ds.usable());
        assert_eq!(c.train, ds.train.len());
        assert_eq!(c.held, ds.held.len());
        assert_eq!(c.train + c.held, c.usable);
        assert_eq!(c.unchecked, 1);
        assert_eq!(c.left_out, 3, "an empty label, a loose box and a picture that is not there");
        assert_eq!(c.folders, 1);
        assert!(c.problems.is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn two_folders_add_up_and_the_same_folder_twice_counts_once() {
        let a = folder_with_stamps("two-a", 20);
        let b = folder_with_stamps("two-b", 15);
        let both = count(&[a.clone(), b.clone()]);
        assert_eq!(both.usable, 35);
        assert_eq!(both.folders, 2);
        let twice = count(&[a.clone(), a.clone()]);
        assert_eq!(twice.usable, 20, "the same folder given twice is not counted twice");
        let _ = std::fs::remove_dir_all(&a);
        let _ = std::fs::remove_dir_all(&b);
    }

    #[test]
    fn a_folder_with_no_labels_file_is_a_problem_not_zero_stamps_in_silence() {
        let dir = temp_dir("none");
        let c = count(&[dir.clone()]);
        assert_eq!((c.usable, c.folders), (0, 0));
        assert_eq!(c.problems.len(), 1);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_run_says_what_is_missing_in_plain_words() {
        let none = Counts::default();
        assert!(readiness(&none).unwrap().contains("no stamps"));
        let few = Counts { usable: 13, train: 10, held: 3, ..Default::default() };
        let msg = readiness(&few).unwrap();
        assert!(msg.contains("10 stamps to practise on") && msg.contains("3 to test with"), "{msg}");
        let enough = Counts { usable: 130, train: 100, held: 30, ..Default::default() };
        assert_eq!(readiness(&enough), None);
        // exactly at the minimums is enough
        let edge = Counts { usable: MIN_TRAIN + MIN_HELD, train: MIN_TRAIN, held: MIN_HELD, ..Default::default() };
        assert_eq!(readiness(&edge), None);
        let one_short = Counts { usable: MIN_TRAIN + MIN_HELD - 1, train: MIN_TRAIN, held: MIN_HELD - 1, ..Default::default() };
        assert!(readiness(&one_short).is_some());
    }
}
