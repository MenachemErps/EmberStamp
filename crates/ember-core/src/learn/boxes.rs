//! Where the stamp is on each photo you confirmed: `boxes.csv`, kept next to `labels.csv`.
//!
//! The reader learns from crops, but the stamp *finder* has to learn from whole photos and a box on each one,
//! and a crop alone does not say where on the photo it was cut. So every time a crop is saved, the box it was
//! cut from is written here too, in full-photo pixels, with the photo's size (so the box still means the same
//! thing if the photo is later shrunk for training) and how the box was found:
//!
//! * `marked` - you drew a box round the stamp (even if you then had to type the date): the most valuable kind;
//! * `read` / `enhanced` - the app found the stamp itself and read the date you confirmed;
//! * `loose` / `check` - the box is probably not tight round the stamp, or you typed a different date than it
//!   read (so it may have boxed the wrong place). Kept, but left out of training until looked at.
//!
//! One row per photo (keyed by its path), so confirming a photo again replaces its box and clearing its date
//! removes it. The test photos are chosen with the same fixed formula as the reader's ([`data::is_held_out`]),
//! so a photo is on the same side for both.

use super::data::{self, parse_csv};
use super::registry;
use crate::model::Rect;
use std::collections::HashSet;
use std::path::{Path, PathBuf};

pub const FILE: &str = "boxes.csv";
pub const HEADER: [&str; 10] = ["photo", "width", "height", "x", "y", "w", "h", "rotation", "how", "date"];

/// One photo and where its stamp is.
#[derive(Debug, Clone, PartialEq)]
pub struct BoxRow {
    /// The scan, as a full path.
    pub photo: String,
    /// The scan's size in pixels when the box was taken.
    pub width: u32,
    pub height: u32,
    /// The stamp, in the scan's pixels.
    pub rect: Rect,
    /// The turn that makes the stamp upright (0/90/180/270).
    pub rotation: u16,
    pub how: String,
    /// The confirmed date (`YYYY-MM-DD`).
    pub date: String,
}

impl BoxRow {
    /// The box makes sense: big enough, and inside a photo of a sensible size.
    pub fn valid(&self) -> bool {
        self.width >= 16
            && self.height >= 16
            && self.rect.w >= 4
            && self.rect.h >= 4
            && self.rect.x as u64 + self.rect.w as u64 <= self.width as u64
            && self.rect.y as u64 + self.rect.h as u64 <= self.height as u64
    }

    /// Safe to learn from: a box the app read the confirmed date from, or one you drew.
    pub fn trusted(&self) -> bool {
        matches!(self.how.trim().to_lowercase().as_str(), "marked" | "read" | "enhanced")
    }

    /// Kept aside to test with (the same photos as the reader's test set).
    pub fn held_out(&self) -> bool {
        data::is_held_out(&data::photo_key(&self.photo, ""))
    }

    /// The box as a YOLO label line: class 0, centre and size as fractions of the photo.
    pub fn yolo_line(&self) -> String {
        let (w, h) = (self.width.max(1) as f64, self.height.max(1) as f64);
        let cx = (self.rect.x as f64 + self.rect.w as f64 / 2.0) / w;
        let cy = (self.rect.y as f64 + self.rect.h as f64 / 2.0) / h;
        format!("0 {:.6} {:.6} {:.6} {:.6}", cx, cy, self.rect.w as f64 / w, self.rect.h as f64 / h)
    }

    fn cells(&self) -> Vec<String> {
        vec![
            self.photo.clone(),
            self.width.to_string(),
            self.height.to_string(),
            self.rect.x.to_string(),
            self.rect.y.to_string(),
            self.rect.w.to_string(),
            self.rect.h.to_string(),
            self.rotation.to_string(),
            self.how.clone(),
            self.date.clone(),
        ]
    }
}

fn same_photo(a: &str, b: &str) -> bool {
    let n = |s: &str| s.trim().replace('\\', "/").to_lowercase();
    n(a) == n(b)
}

fn field(s: &str) -> String {
    if s.contains(|c: char| matches!(c, ',' | '"' | '\n' | '\r')) {
        format!("\"{}\"", s.replace('"', "\"\""))
    } else {
        s.to_string()
    }
}

fn parse_row(header: &[String], r: &[String]) -> Option<BoxRow> {
    let col = |name: &str| header.iter().position(|c| c == name).and_then(|i| r.get(i)).map(|s| s.trim().to_string());
    let num = |name: &str| col(name).and_then(|s| s.parse::<u32>().ok());
    let photo = col("photo")?;
    if photo.is_empty() {
        return None;
    }
    Some(BoxRow {
        photo,
        width: num("width")?,
        height: num("height")?,
        rect: Rect::new(num("x")?, num("y")?, num("w")?, num("h")?),
        rotation: col("rotation").and_then(|s| s.parse::<u16>().ok()).unwrap_or(0),
        how: col("how").unwrap_or_default(),
        date: col("date").unwrap_or_default(),
    })
}

/// The rows of `<dir>/boxes.csv` (none when there is no such file yet). Rows that cannot be understood are
/// skipped, never fatal.
pub fn read(dir: &Path) -> Result<Vec<BoxRow>, String> {
    let path = dir.join(FILE);
    let text = match std::fs::read_to_string(&path) {
        Ok(t) => t,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(format!("could not read {}: {e}", path.display())),
    };
    let rows = parse_csv(text.trim_start_matches('\u{feff}'));
    let Some(first) = rows.first() else { return Ok(Vec::new()) };
    let header: Vec<String> = first.iter().map(|c| c.trim().to_lowercase()).collect();
    Ok(rows.iter().skip(1).filter_map(|r| parse_row(&header, r)).collect())
}

/// Put `row` in place of the row for `photo` (or add it); `None` removes that row. Returns whether such a row
/// was there. Every other row is kept, and the file is written whole to a temporary file first.
pub fn upsert(dir: &Path, photo: &str, row: Option<BoxRow>) -> Result<bool, String> {
    let path = dir.join(FILE);
    if row.is_none() && !path.is_file() {
        return Ok(false);
    }
    let mut rows = read(dir)?;
    let before = rows.len();
    rows.retain(|r| !same_photo(&r.photo, photo));
    let found = rows.len() != before;
    if row.is_none() && !found {
        return Ok(false);
    }
    if let Some(r) = row {
        rows.push(r);
    }
    let mut body = HEADER.join(",");
    body.push('\n');
    for r in &rows {
        body.push_str(&r.cells().iter().map(|c| field(c)).collect::<Vec<_>>().join(","));
        body.push('\n');
    }
    registry::atomic_write(&path, body.as_bytes())?;
    Ok(found)
}

/// What the folders hold for the finder.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Counts {
    pub rows: usize,
    pub trusted: usize,
    pub marked: usize,
    pub train: usize,
    pub held: usize,
    pub folders: usize,
}

/// Count the usable boxes in `dirs` (a photo listed in two folders counts once).
pub fn count(dirs: &[PathBuf]) -> Counts {
    let mut c = Counts::default();
    let mut seen: HashSet<String> = HashSet::new();
    for d in dirs {
        let Ok(rows) = read(d) else { continue };
        if d.join(FILE).is_file() {
            c.folders += 1;
        }
        for r in rows {
            let key = r.photo.trim().replace('\\', "/").to_lowercase();
            if !seen.insert(key) {
                continue;
            }
            c.rows += 1;
            if !r.valid() || !r.trusted() {
                continue;
            }
            c.trusted += 1;
            if r.how.trim().eq_ignore_ascii_case("marked") {
                c.marked += 1;
            }
            if r.held_out() {
                c.held += 1;
            } else {
                c.train += 1;
            }
        }
    }
    c
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(tag: &str) -> PathBuf {
        let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0);
        let d = std::env::temp_dir().join(format!("ember-boxes-{tag}-{}-{nanos}", std::process::id()));
        std::fs::create_dir_all(&d).expect("a temp folder");
        d
    }

    fn row(photo: &str, how: &str) -> BoxRow {
        BoxRow {
            photo: photo.to_string(),
            width: 1800,
            height: 1200,
            rect: Rect::new(1500, 1100, 200, 40),
            rotation: 0,
            how: how.to_string(),
            date: "1998-07-15".to_string(),
        }
    }

    #[test]
    fn a_box_becomes_a_yolo_line_in_fractions_of_the_photo() {
        // centre (1600, 1120) of 1800 x 1200, size 200 x 40
        assert_eq!(row("a.jpg", "read").yolo_line(), "0 0.888889 0.933333 0.111111 0.033333");
    }

    #[test]
    fn only_sensible_boxes_and_trusted_kinds_count() {
        assert!(row("a.jpg", "marked").trusted() && row("a.jpg", "Read").trusted() && row("a.jpg", "enhanced").trusted());
        assert!(!row("a.jpg", "check").trusted() && !row("a.jpg", "loose").trusted() && !row("a.jpg", "").trusted());
        assert!(row("a.jpg", "read").valid());
        let mut out = row("a.jpg", "read");
        out.rect = Rect::new(1700, 1100, 200, 40); // runs off the right edge
        assert!(!out.valid());
        let mut tiny = row("a.jpg", "read");
        tiny.rect = Rect::new(10, 10, 3, 40);
        assert!(!tiny.valid());
    }

    #[test]
    fn the_test_photos_are_the_same_ones_the_reader_keeps_aside() {
        for i in 0..100 {
            let p = format!("C:\\Users\\menac\\Pictures\\Dated photos\\scan_{i}.jpg");
            assert_eq!(row(&p, "read").held_out(), data::is_held_out(&data::photo_key(&p, "")));
        }
    }

    #[test]
    fn rows_are_added_replaced_and_removed_by_photo_and_others_are_kept() {
        let dir = temp_dir("upsert");
        assert!(!upsert(&dir, "C:\\scans\\1.jpg", None).unwrap(), "removing from no file is a no-op");
        assert!(!dir.join(FILE).exists());
        assert!(!upsert(&dir, "C:\\scans\\1.jpg", Some(row("C:\\scans\\1.jpg", "read"))).unwrap());
        assert!(!upsert(&dir, "C:\\scans\\2, the beach.jpg", Some(row("C:\\scans\\2, the beach.jpg", "marked"))).unwrap());
        let mut moved = row("c:/scans/1.jpg", "marked");
        moved.rect = Rect::new(10, 20, 220, 44);
        assert!(upsert(&dir, "c:/SCANS/1.jpg", Some(moved.clone())).unwrap(), "the same photo, written another way");
        let rows = read(&dir).unwrap();
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0].photo, "C:\\scans\\2, the beach.jpg", "a comma in the name survives");
        assert_eq!(rows[1], moved);
        assert!(upsert(&dir, "C:\\scans\\1.jpg", None).unwrap());
        assert_eq!(read(&dir).unwrap().len(), 1);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_damaged_row_is_skipped_and_the_rest_are_read() {
        let dir = temp_dir("damaged");
        let text = "\u{feff}photo,width,height,x,y,w,h,rotation,how,date\n\
a.jpg,1800,1200,1500,1100,200,40,0,read,1998-07-15\n\
b.jpg,lots,1200,1,1,1,1,0,read,1998-07-15\n\
,1800,1200,1,1,1,1,0,read,1998-07-15\n\
c.jpg,1200,1800,20,100,40,200,270,marked,2001-01-02\n";
        std::fs::write(dir.join(FILE), text).unwrap();
        let rows = read(&dir).unwrap();
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[1].rotation, 270);
        assert_eq!(rows[1].how, "marked");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn counting_leaves_out_untrusted_and_repeated_photos() {
        let a = temp_dir("count-a");
        let b = temp_dir("count-b");
        upsert(&a, "x/1.jpg", Some(row("x/1.jpg", "marked"))).unwrap();
        upsert(&a, "x/2.jpg", Some(row("x/2.jpg", "check"))).unwrap();
        upsert(&a, "x/3.jpg", Some(row("x/3.jpg", "read"))).unwrap();
        upsert(&b, "X\\1.jpg", Some(row("X\\1.jpg", "read"))).unwrap();
        let c = count(&[a.clone(), b.clone(), PathBuf::from("no/such/folder")]);
        assert_eq!(c.folders, 2);
        assert_eq!(c.rows, 3, "{c:?}");
        assert_eq!(c.trusted, 2);
        assert_eq!(c.marked, 1);
        assert_eq!(c.train + c.held, 2);
        let _ = std::fs::remove_dir_all(&a);
        let _ = std::fs::remove_dir_all(&b);
    }
}
