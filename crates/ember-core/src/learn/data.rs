//! The stamps to learn from: `labels.csv` files with crop pictures next to them.
//!
//! The layout is the one `train_stamps.py` reads and the app's "Teach the reader" writes: columns `image`
//! and `text` (found by name), and optionally `photo` (which scan the crop came from) and `how` (how the label
//! was made). Rows whose text is empty or starts with `?` have not been checked and are left out.
//!
//! **Which stamps are kept aside to test with** is decided by the photo, not the crop, with a fixed formula
//! (a hash of the photo's file name): one photo in five. It does not depend on how many photos there are, so adding
//! photos never moves a stamp from the training side to the test side. That is what makes "it read 86% before and
//! 91% now" a fair comparison from one run to the next, and it keeps two crops of the same photo together.
//!
//! The file name alone is used (no folders) because the same photo is written as a full path by the app and as a
//! bare name by the picker. With the folders in the key, one copy of a stamp could land in the practice set and the
//! other in the test set, and the test would flatter the reader.

use crate::stampnet::{self, ALPHABET};
use image::imageops::{self, FilterType};
use image::RgbImage;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

/// Tallest a crop is kept (the reader squeezes everything to 32 pixels high anyway).
const MAX_H: u32 = 64;
/// Longest label (the reader's output has 64 columns).
const MAX_LABEL: usize = 24;

pub struct Sample {
    pub img: RgbImage,
    /// The text, tidied (`6 17 '03`).
    pub label: String,
    /// The label as the reader's class numbers.
    pub classes: Vec<usize>,
    /// How much this stamp is worth relative to the others when picking what to practise on.
    pub weight: f32,
    pub photo: String,
    pub name: String,
    pub how: String,
}

pub struct Loaded {
    pub train: Vec<Sample>,
    pub held: Vec<Sample>,
    /// Rows that were left out, each with the reason (for the label check).
    pub skipped: Vec<String>,
    /// How many usable stamps came from each kind of label (`how`).
    pub by_how: Vec<(String, usize)>,
    pub folders: usize,
}

impl Loaded {
    pub fn usable(&self) -> usize {
        self.train.len() + self.held.len()
    }
}

pub struct Row {
    pub image: PathBuf,
    pub text: String,
    pub photo: String,
    pub how: String,
}

pub fn fnv1a(s: &str) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in s.bytes() {
        h ^= b as u64;
        h = h.wrapping_mul(0x0000_0100_0000_01b3);
    }
    h
}

/// The text a photo is recognised by: its file name (no folders), lower case.
pub fn photo_key(photo: &str, image: &str) -> String {
    let k = if photo.trim().is_empty() { image } else { photo };
    let k = k.trim().replace('\\', "/").to_lowercase();
    let name = k.rsplit('/').next().unwrap_or("");
    if name.is_empty() {
        k.clone()
    } else {
        name.to_string()
    }
}

/// One photo in five is kept aside to test with.
pub fn is_held_out(key: &str) -> bool {
    fnv1a(key) % 5 == 0
}

pub fn class_of(c: char) -> Option<usize> {
    ALPHABET.iter().position(|&a| a as char == c).map(|i| i + 1)
}

pub fn classes_of(label: &str) -> Option<Vec<usize>> {
    label.chars().map(class_of).collect()
}

/// How much a label is trusted, from its `how`. `None` = leave it out.
pub fn weight_for(how: &str) -> Option<f32> {
    let h = how.trim().to_lowercase();
    if h.starts_with("loose") {
        return None;
    }
    match h.as_str() {
        // made from the reader's own reading, which already agreed with the date: teaches little
        "read" | "enhanced" | "model read it" => Some(0.5),
        // you drew the box and confirmed the date: the most valuable kind
        "marked" => Some(1.5),
        _ => Some(1.0),
    }
}

pub fn parse_csv(text: &str) -> Vec<Vec<String>> {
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

/// The rows of `<dir>/labels.csv`.
pub fn read_rows(dir: &Path) -> Result<Vec<Row>, String> {
    let path = dir.join("labels.csv");
    let text = std::fs::read_to_string(&path).map_err(|e| format!("could not read {}: {e}", path.display()))?;
    let text = text.trim_start_matches('\u{feff}');
    let rows = parse_csv(text);
    if rows.len() < 2 {
        return Ok(Vec::new());
    }
    let header: Vec<String> = rows[0].iter().map(|c| c.trim().to_lowercase()).collect();
    let img_col = header.iter().position(|c| c == "image").unwrap_or(0);
    let text_col = header.iter().position(|c| c == "text").unwrap_or(1);
    let how_col = header.iter().position(|c| c == "how");
    let keys = ["photo", "source", "original", "scan", "orig"];
    let photo_col = header.iter().position(|c| c == "photo").or_else(|| {
        header.iter().enumerate().find(|(i, c)| *i != img_col && *i != text_col && keys.iter().any(|k| c.contains(*k))).map(|(i, _)| i)
    });
    let mut out = Vec::new();
    for r in rows.iter().skip(1) {
        let cell = |i: usize| r.get(i).map(|s| s.trim().to_string()).unwrap_or_default();
        let rel = cell(img_col).replace('\\', "/");
        if rel.is_empty() {
            continue;
        }
        let p = Path::new(&rel);
        let image = if p.is_absolute() { p.to_path_buf() } else { dir.join(&rel) };
        out.push(Row {
            image,
            text: cell(text_col),
            photo: photo_col.map(&cell).unwrap_or_default(),
            how: how_col.map(&cell).unwrap_or_default(),
        });
    }
    Ok(out)
}

fn shrink(img: RgbImage) -> RgbImage {
    if img.height() <= MAX_H {
        return img;
    }
    let nw = ((img.width() as f32 * MAX_H as f32 / img.height() as f32).round() as u32).max(8);
    imageops::resize(&img, nw, MAX_H, FilterType::Triangle)
}

/// Load every usable stamp from the given folders. `progress(done, total)` is called now and then.
pub fn load(dirs: &[PathBuf], progress: &mut dyn FnMut(usize, usize)) -> Result<Loaded, String> {
    let mut all: Vec<Row> = Vec::new();
    let mut folders = 0usize;
    let mut problems: Vec<String> = Vec::new();
    for d in dirs {
        match read_rows(d) {
            Ok(r) => {
                folders += 1;
                all.extend(r);
            }
            Err(e) => problems.push(e),
        }
    }
    if folders == 0 {
        return Err(if problems.is_empty() { "there is no folder of stamps yet".to_string() } else { problems.join("; ") });
    }
    let total = all.len();
    let mut seen: HashSet<String> = HashSet::new();
    let mut by: HashMap<String, usize> = HashMap::new();
    let mut out = Loaded { train: Vec::new(), held: Vec::new(), skipped: Vec::new(), by_how: Vec::new(), folders };
    for (n, row) in all.into_iter().enumerate() {
        if n % 20 == 0 {
            progress(n, total);
        }
        let path_text = row.image.to_string_lossy().to_string();
        if !seen.insert(path_text.to_lowercase()) {
            continue;
        }
        let name = row.image.file_name().map(|s| s.to_string_lossy().to_string()).unwrap_or_else(|| path_text.clone());
        let text = row.text.trim().replace(&['\u{2019}', '\u{2018}', '`', '\u{b4}'][..], "'");
        if text.is_empty() {
            out.skipped.push(format!("{name}: no label"));
            continue;
        }
        if text.starts_with('?') {
            out.skipped.push(format!("{name}: not checked yet"));
            continue;
        }
        let weight = match weight_for(&row.how) {
            Some(w) => w,
            None => {
                out.skipped.push(format!("{name}: its box looked loose"));
                continue;
            }
        };
        let label = stampnet::tidy(&text);
        if label.chars().count() > MAX_LABEL || !label.chars().any(|c| c.is_ascii_digit()) {
            out.skipped.push(format!("{name}: \"{label}\" does not look like a date"));
            continue;
        }
        let classes = match classes_of(&label) {
            Some(c) => c,
            None => {
                out.skipped.push(format!("{name}: \"{label}\" has a character the reader does not know"));
                continue;
            }
        };
        let img = match image::open(&row.image) {
            Ok(i) => i.to_rgb8(),
            Err(e) => {
                out.skipped.push(format!("{name}: could not open the picture ({e})"));
                continue;
            }
        };
        if img.width() < 8 || img.height() < 8 {
            out.skipped.push(format!("{name}: the picture is too small"));
            continue;
        }
        let photo = photo_key(&row.photo, &path_text);
        let how = row.how.trim().to_lowercase();
        *by.entry(if how.is_empty() { "hand-made".to_string() } else { how.clone() }).or_insert(0) += 1;
        let s = Sample { img: shrink(img), label, classes, weight, photo: photo.clone(), name, how };
        if is_held_out(&photo) {
            out.held.push(s);
        } else {
            out.train.push(s);
        }
    }
    progress(total, total);
    let mut by_how: Vec<(String, usize)> = by.into_iter().collect();
    by_how.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    out.by_how = by_how;
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(tag: &str) -> PathBuf {
        let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0);
        let d = std::env::temp_dir().join(format!("ember-learn-{tag}-{}-{nanos}", std::process::id()));
        std::fs::create_dir_all(&d).expect("a temp folder");
        d
    }

    fn write_png(path: &Path, w: u32, h: u32) {
        RgbImage::from_pixel(w, h, image::Rgb([200, 100, 40])).save(path).expect("a picture");
    }

    #[test]
    fn which_photos_are_held_out_is_fixed_and_about_one_in_five() {
        let keys: Vec<String> = (0..2000).map(|i| format!("c:/scans/roll{}/img{i}.jpg", i % 7)).collect();
        let held = keys.iter().filter(|k| is_held_out(k)).count();
        assert!((300..500).contains(&held), "{held} of 2000");
        // the same key always gives the same answer, and slashes and case do not matter
        assert_eq!(is_held_out(&photo_key("C:\\Scans\\A\\1.JPG", "")), is_held_out(&photo_key("c:/scans/a/1.jpg", "")));
        assert_eq!(photo_key("", "X\\Y.png"), "y.png");
        // the answer for one photo does not depend on any other
        let a = is_held_out("c:/scans/a/1.jpg");
        let _ = is_held_out("c:/scans/a/2.jpg");
        assert_eq!(a, is_held_out("c:/scans/a/1.jpg"));
    }

    #[test]
    fn the_same_photo_written_as_a_full_path_and_as_a_bare_name_is_on_the_same_side() {
        // the app writes the full path, the picker writes the bare name
        for i in 0..200 {
            let name = format!("2002-01-02_SC_Photo_{i}_2002-01-02.png");
            let full = format!("C:\\Users\\menac\\Pictures\\Dated photos\\{name}");
            assert_eq!(photo_key(&full, ""), photo_key(&name, ""));
            assert_eq!(is_held_out(&photo_key(&full, "")), is_held_out(&photo_key(&name, "")), "{name}");
        }
        // a photo with no recorded name falls back to the crop's own file name
        assert_eq!(photo_key("", "C:\\x\\crops\\a_1.png"), "a_1.png");
        // a name that ends in a slash keeps what it has rather than becoming empty
        assert_eq!(photo_key("c:/scans/", ""), "c:/scans/");
    }

    #[test]
    fn labels_become_class_numbers_and_unknown_characters_are_refused() {
        assert_eq!(classes_of("0 9"), Some(vec![1, 12, 10]));
        assert_eq!(classes_of("'"), Some(vec![11]));
        assert_eq!(classes_of("6/17"), None);
        assert_eq!(classes_of(""), Some(vec![]));
    }

    #[test]
    fn the_kind_of_label_decides_its_weight() {
        assert_eq!(weight_for("marked"), Some(1.5));
        assert_eq!(weight_for("read"), Some(0.5));
        assert_eq!(weight_for("enhanced"), Some(0.5));
        assert_eq!(weight_for("Model read it"), Some(0.5));
        assert_eq!(weight_for("you drew the box"), Some(1.0));
        assert_eq!(weight_for(""), Some(1.0));
        assert_eq!(weight_for("loose"), None);
        assert_eq!(weight_for(" Loose "), None);
    }

    #[test]
    fn a_folder_is_read_by_column_name_and_unchecked_rows_are_left_out() {
        let dir = temp_dir("load");
        std::fs::create_dir_all(dir.join("crops")).unwrap();
        for n in ["a", "b", "c", "d", "e", "f"] {
            write_png(&dir.join("crops").join(format!("{n}.png")), 120, 30);
        }
        write_png(&dir.join("crops").join("tiny.png"), 4, 4);
        write_png(&dir.join("crops").join("tall.png"), 100, 200);
        let csv = "photo,how,text,image\r\n\
c:\\scans\\1.jpg,read,6 17 '03,crops/a.png\r\n\
c:\\scans\\2.jpg,you drew the box,\"2 4 '02\",crops\\b.png\r\n\
c:\\scans\\3.jpg,check,? 7 1 '03,crops/c.png\r\n\
c:\\scans\\4.jpg,loose,7 1 '03,crops/d.png\r\n\
c:\\scans\\5.jpg,read,,crops/e.png\r\n\
c:\\scans\\6.jpg,marked,8 17'03,crops/f.png\r\n\
c:\\scans\\7.jpg,read,1 1 '03,crops/tiny.png\r\n\
c:\\scans\\8.jpg,read,1 1 '03,crops/tall.png\r\n\
c:\\scans\\9.jpg,read,1 1 '03,crops/missing.png\r\n\
c:\\scans\\1.jpg,read,6 17 '03,crops/a.png\r\n";
        std::fs::write(dir.join("labels.csv"), format!("\u{feff}{csv}")).unwrap();
        let mut last = (0, 0);
        let ds = load(&[dir.clone()], &mut |a, b| last = (a, b)).expect("loads");
        // a, b, f, tall are usable (the repeated row is the same picture); c, d, e, tiny, missing are not
        assert_eq!(ds.usable(), 4, "{:?}", ds.skipped);
        assert_eq!(ds.skipped.len(), 5, "{:?}", ds.skipped);
        assert_eq!(last.0, last.1);
        let all: Vec<&Sample> = ds.train.iter().chain(ds.held.iter()).collect();
        let f = all.iter().find(|s| s.name == "f.png").expect("f");
        assert_eq!(f.label, "8 17 '03", "the missing gap before the apostrophe is put back");
        assert_eq!(f.weight, 1.5);
        let tall = all.iter().find(|s| s.name == "tall.png").expect("tall");
        assert_eq!(tall.img.height(), 64, "tall crops are shrunk");
        assert!(ds.by_how.iter().any(|(h, n)| h == "marked" && *n == 1));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_folder_with_no_labels_file_is_an_error_not_an_empty_success() {
        let dir = temp_dir("none");
        assert!(load(&[dir.clone()], &mut |_, _| {}).is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
