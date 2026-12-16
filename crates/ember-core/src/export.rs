//! Save dated copies. Originals are never touched unless `in_place` is chosen, and then a backup
//! is written and checked first (in one `.retrodate-backups` folder beside the photos, and an
//! existing backup - the first, true original - is never overwritten).
//!
//! The program used to be called Emberstamp and kept its backups in `.emberstamp-backups`. A backup there still counts as the
//! first, true original: if a photo has one in either folder, no new backup is made (the file now would be the already-dated
//! one, and it must never replace the real original).
//!
//! The turn you gave a photo in Review is saved so it shows the same way in every viewer:
//! * PNG: the picture itself is turned (lossless). PNG viewers mostly ignore an EXIF orientation tag.
//! * JPEG: an EXIF Orientation tag is written (lossless; every viewer and photo library honours it).
//! `rotation_save` can force either way for both formats. Turning a JPEG's picture re-saves it at
//! quality 95, which loses a little.
//!
//! A photo you did NOT turn keeps the Orientation tag it already had (a scan from a phone or some scanners carries
//! one, and a copy that lost it would show the photo a different way up); a photo whose picture was turned drops it,
//! or the turn would be applied twice.
//!
//! Files are written under a temporary name (`<name>.retrodate-tmp`) and renamed, so a crash never
//! leaves half a file; the temporary file is removed whatever happens.

use crate::exif::{orientation_for, read_orientation, write_for_extension, ExifDate};
use chrono::{NaiveDate, NaiveDateTime};
use serde::{Deserialize, Serialize};
use std::fs;
use std::io::Cursor;
use std::path::{Path, PathBuf};

/// The folder (beside the photos) that holds the backups made by "change the originals". Its name
/// contains `.retrodate-`, so scanning skips everything in it.
pub const BACKUP_DIR: &str = ".retrodate-backups";

/// The same folder as the program made it when it was called Emberstamp. Backups there still count (see the top of this file).
pub const OLD_BACKUP_DIR: &str = ".emberstamp-backups";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum Naming {
    /// Keep the original file name.
    #[default]
    Keep,
    /// `1998-07-15_name.jpg`
    DatePrefix,
}

/// How a photo's turn is saved.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum RotationSave {
    /// PNG: turn the picture. JPEG: write the EXIF Orientation tag.
    #[default]
    Auto,
    /// Always turn the picture (JPEG is re-saved at quality 95).
    Pixels,
    /// Always write the EXIF Orientation tag only.
    Tag,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct ExportOptions {
    pub output_dir: Option<String>,
    pub in_place: bool,
    pub naming: Naming,
    pub write_exif: bool,
    pub set_file_time: bool,
    /// Put copies in `YYYY` sub-folders.
    pub year_folders: bool,
    /// How the turn you gave a photo is saved.
    pub rotation_save: RotationSave,
}

impl Default for ExportOptions {
    fn default() -> Self {
        ExportOptions {
            output_dir: None,
            in_place: false,
            naming: Naming::Keep,
            write_exif: true,
            set_file_time: true,
            year_folders: false,
            rotation_save: RotationSave::Auto,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ExportResult {
    pub source: String,
    pub target: Option<String>,
    pub exif_written: bool,
    pub note: Option<String>,
    pub error: Option<String>,
}

/// The time written for the `seq`-th photo of a day: noon plus `seq` seconds, so photos from the
/// same day keep their scan order in a photo library.
pub fn datetime_for(date: NaiveDate, seq: u32) -> NaiveDateTime {
    let base = date.and_hms_opt(12, 0, 0).expect("noon is valid");
    base + chrono::Duration::seconds(seq.min(11 * 3600) as i64)
}

fn target_path(src: &Path, date: NaiveDate, opts: &ExportOptions) -> Result<PathBuf, String> {
    let name = src.file_name().ok_or("file has no name")?.to_string_lossy().to_string();
    // "Change the originals" keeps each original's name: a prefixed name would make a NEW file beside the
    // untouched original instead of changing it.
    let name = match opts.naming {
        Naming::DatePrefix if !opts.in_place => format!("{}_{}", date.format("%Y-%m-%d"), name),
        _ => name,
    };
    let mut dir = if opts.in_place {
        src.parent().map(Path::to_path_buf).unwrap_or_default()
    } else {
        PathBuf::from(opts.output_dir.as_deref().ok_or("choose an output folder first")?)
    };
    if opts.year_folders && !opts.in_place {
        dir = dir.join(date.format("%Y").to_string());
    }
    Ok(dir.join(name))
}

/// Where [`export_one`] would write the copy of `src`. A caller that saves many photos uses this to keep two
/// photos with the same name from being written to the same file.
pub fn target_for(src: &Path, date: NaiveDate, opts: &ExportOptions) -> Result<PathBuf, String> {
    target_path(src, date, opts)
}

/// Is `a` the very same file as `b`, even when the two are written differently (another capital letter, a `..`,
/// a mapped drive)? Paths that cannot be resolved are taken as different.
fn same_file(a: &Path, b: &Path) -> bool {
    if a == b {
        return true;
    }
    match (fs::canonicalize(a), fs::canonicalize(b)) {
        (Ok(x), Ok(y)) => x == y,
        _ => false,
    }
}

/// The temporary name beside `target`: the WHOLE file name plus `.retrodate-tmp`. (Replacing the
/// extension instead would give `Scan.png` and `Scan.jpg` the same temporary file.)
fn temp_path(target: &Path) -> PathBuf {
    let mut name = target.file_name().map(|n| n.to_os_string()).unwrap_or_default();
    name.push(".retrodate-tmp");
    target.with_file_name(name)
}

/// Write `data` to `path` through a temporary file; the temporary file never outlives the call.
fn write_atomic(path: &Path, data: &[u8]) -> Result<(), String> {
    let tmp = temp_path(path);
    if let Err(e) = fs::write(&tmp, data) {
        let _ = fs::remove_file(&tmp);
        return Err(format!("could not write: {e}"));
    }
    if let Err(e) = fs::rename(&tmp, path) {
        let _ = fs::remove_file(&tmp);
        return Err(format!("could not save: {e}"));
    }
    Ok(())
}

/// Turn the picture itself by `rotation` degrees clockwise (the way to view it upright). PNG keeps its
/// bit depth and is lossless; JPEG is re-saved at quality 95. Other formats are not supported.
fn turn_picture(bytes: &[u8], ext: &str, rotation: u16) -> Result<Vec<u8>, String> {
    let format = match ext.to_ascii_lowercase().as_str() {
        "png" => image::ImageFormat::Png,
        "jpg" | "jpeg" | "jpe" => image::ImageFormat::Jpeg,
        _ => return Err(format!(".{ext} files can't be turned this way")),
    };
    let img = image::load_from_memory_with_format(bytes, format).map_err(|e| format!("could not read the picture: {e}"))?;
    let turned = match rotation % 360 {
        90 => img.rotate90(),
        180 => img.rotate180(),
        270 => img.rotate270(),
        _ => img,
    };
    let mut out = Cursor::new(Vec::new());
    match format {
        image::ImageFormat::Jpeg => {
            let rgb = turned.to_rgb8();
            let enc = image::codecs::jpeg::JpegEncoder::new_with_quality(&mut out, 95);
            image::ImageEncoder::write_image(enc, rgb.as_raw(), rgb.width(), rgb.height(), image::ExtendedColorType::Rgb8)
                .map_err(|e| format!("could not save the turned picture: {e}"))?;
        }
        _ => turned
            .write_to(&mut out, format)
            .map_err(|e| format!("could not save the turned picture: {e}"))?,
    }
    Ok(out.into_inner())
}

/// Write one dated file. `rotation` (clockwise degrees to view upright) is saved as set in
/// `opts.rotation_save`.
pub fn export_one(src: &Path, date: NaiveDate, seq: u32, rotation: u16, opts: &ExportOptions) -> ExportResult {
    match target_path(src, date, opts) {
        Ok(t) => export_one_to(src, &t, date, seq, rotation, opts),
        Err(e) => ExportResult { source: src.to_string_lossy().to_string(), target: None, exif_written: false, note: None, error: Some(e) },
    }
}

/// [`export_one`] with the file to write chosen by the caller (see [`target_for`]).
pub fn export_one_to(src: &Path, target: &Path, date: NaiveDate, seq: u32, rotation: u16, opts: &ExportOptions) -> ExportResult {
    let mut res = ExportResult {
        source: src.to_string_lossy().to_string(),
        target: None,
        exif_written: false,
        note: None,
        error: None,
    };
    let fail = |mut r: ExportResult, e: String| {
        r.error = Some(e);
        r
    };
    let target = target.to_path_buf();
    // A copy must never be written over the photo it is a copy of - however the output folder was spelled.
    if !opts.in_place && same_file(&target, src) {
        return fail(res, "the output folder is the photo's own folder - choose another one".into());
    }
    let bytes = match fs::read(src) {
        Ok(b) => b,
        Err(e) => return fail(res, format!("could not read: {e}")),
    };
    let dt = datetime_for(date, seq);
    let ext = src.extension().map(|e| e.to_string_lossy().to_string()).unwrap_or_default();
    let mut notes: Vec<String> = Vec::new();
    if opts.in_place && opts.naming == Naming::DatePrefix {
        notes.push("the name was kept (changing the originals does not rename them)".to_string());
    }
    let mut data = bytes.clone();

    // The turn: in the picture itself, or as a tag.
    let turn = rotation % 360 != 0;
    let by_pixels = turn
        && match opts.rotation_save {
            RotationSave::Pixels => true,
            RotationSave::Tag => false,
            RotationSave::Auto => ext.eq_ignore_ascii_case("png"),
        };
    let mut turned = false;
    if by_pixels {
        match turn_picture(&bytes, &ext, rotation) {
            Ok(d) => {
                data = d;
                turned = true;
            }
            Err(e) => notes.push(format!("picture not turned ({e}); the orientation tag was used instead")),
        }
    }

    // The date (and the turn as a tag when the picture was not turned).
    if opts.write_exif {
        // A photo you did not turn keeps the orientation it had; one you turned gets the new absolute turn as a tag, or
        // (when its picture was turned) none at all - an old tag would be applied on top of the turn.
        let kept = if turn { None } else { read_orientation(&bytes).filter(|o| *o != 1) };
        let ed = ExifDate {
            datetime: dt.format("%Y:%m:%d %H:%M:%S").to_string(),
            orientation: if turn && !turned { Some(orientation_for(rotation)) } else { kept },
        };
        match write_for_extension(&ext, &data, &ed) {
            Some(Ok(d)) => {
                data = d;
                res.exif_written = true;
            }
            Some(Err(e)) => notes.push(format!("date not written inside the file ({e}); file date set instead")),
            None => notes.push(format!(".{ext} files can't hold the date inside; file date set instead")),
        }
    }
    if turn && !turned && !res.exif_written {
        notes.push(if opts.write_exif {
            "the turn could not be saved in this file".to_string()
        } else {
            "the turn was not saved: \"Write the date inside the file\" is off".to_string()
        });
    }

    if let Some(parent) = target.parent() {
        if let Err(e) = fs::create_dir_all(parent) {
            return fail(res, format!("could not create folder: {e}"));
        }
    }
    if opts.in_place {
        // Back up first and check the backup before replacing the original. One folder holds them
        // all, and a backup that is already there is the first, true original: it is kept - and so is one that the
        // program made under its old name (Emberstamp), in the old folder.
        let beside = src.parent().map(Path::to_path_buf).unwrap_or_default();
        let file_name = src.file_name().unwrap_or_default().to_os_string();
        let dir = beside.join(BACKUP_DIR);
        let backup = dir.join(&file_name);
        let old_backup = beside.join(OLD_BACKUP_DIR).join(&file_name);
        if !backup.exists() && !old_backup.exists() {
            if let Err(e) = fs::create_dir_all(&dir) {
                return fail(res, format!("could not make the backup folder: {e}"));
            }
            if let Err(e) = write_atomic(&backup, &bytes) {
                return fail(res, format!("could not back up ({e})"));
            }
            match fs::read(&backup) {
                Ok(b) if b == bytes => {}
                _ => return fail(res, "backup could not be verified; original left alone".into()),
            }
        }
    }
    if let Err(e) = write_atomic(&target, &data) {
        return fail(res, e);
    }
    if opts.set_file_time {
        let secs = dt.and_utc().timestamp();
        let t = std::time::UNIX_EPOCH + std::time::Duration::from_secs(secs.max(0) as u64);
        let set = fs::OpenOptions::new()
            .write(true)
            .open(&target)
            .and_then(|f| f.set_times(fs::FileTimes::new().set_accessed(t).set_modified(t)));
        if let Err(e) = set {
            notes.push(format!("file date not set ({e})"));
        }
    }
    if !notes.is_empty() {
        res.note = Some(notes.join("; "));
    }
    res.target = Some(target.to_string_lossy().to_string());
    res
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::{ImageFormat, Rgb, RgbImage};

    fn tmpdir(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("retrodate-test-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(&d).unwrap();
        d
    }

    fn date() -> NaiveDate {
        NaiveDate::from_ymd_opt(1998, 7, 15).unwrap()
    }

    fn out_opts(dir: &Path) -> ExportOptions {
        ExportOptions { output_dir: Some(dir.join("out").to_string_lossy().to_string()), ..Default::default() }
    }

    fn names_in(dir: &Path) -> Vec<String> {
        let mut v: Vec<String> = fs::read_dir(dir).unwrap().flatten().map(|e| e.file_name().to_string_lossy().to_string()).collect();
        v.sort();
        v
    }

    #[test]
    fn copies_with_exif_and_leaves_original() {
        let dir = tmpdir("export");
        let src = dir.join("scan 1.jpg");
        RgbImage::from_pixel(8, 8, image::Rgb([200, 100, 50])).save_with_format(&src, ImageFormat::Jpeg).unwrap();
        let before = fs::read(&src).unwrap();
        let opts = ExportOptions {
            output_dir: Some(dir.join("out").to_string_lossy().to_string()),
            naming: Naming::DatePrefix,
            ..Default::default()
        };
        let r = export_one(&src, date(), 3, 0, &opts);
        assert!(r.error.is_none(), "{:?}", r.error);
        assert!(r.exif_written);
        let out = PathBuf::from(r.target.unwrap());
        assert!(out.ends_with("1998-07-15_scan 1.jpg"));
        let bytes = fs::read(&out).unwrap();
        assert_eq!(crate::exif::read_datetime_original(&bytes).as_deref(), Some("1998:07:15 12:00:03"));
        assert_eq!(fs::read(&src).unwrap(), before, "original must be untouched");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn refuses_to_overwrite_original_by_copy() {
        let dir = tmpdir("same");
        let src = dir.join("a.png");
        RgbImage::from_pixel(4, 4, image::Rgb([1, 2, 3])).save(&src).unwrap();
        let opts = ExportOptions { output_dir: Some(dir.to_string_lossy().to_string()), ..Default::default() };
        let r = export_one(&src, NaiveDate::from_ymd_opt(2001, 1, 1).unwrap(), 0, 0, &opts);
        assert!(r.error.is_some());
        let _ = fs::remove_dir_all(&dir);
    }

    /// The same folder written another way (here with a detour through a sub-folder) is still the photo's own folder.
    #[test]
    fn a_copy_never_overwrites_the_original_even_when_the_folder_is_spelled_differently() {
        let dir = tmpdir("same-spelled");
        let src = dir.join("f.png");
        RgbImage::from_pixel(4, 4, Rgb([1, 2, 3])).save(&src).unwrap();
        let before = fs::read(&src).unwrap();
        fs::create_dir_all(dir.join("sub")).unwrap();
        let detour = dir.join("sub").join("..");
        let opts = ExportOptions { output_dir: Some(detour.to_string_lossy().to_string()), ..Default::default() };
        let r = export_one(&src, date(), 0, 0, &opts);
        assert!(r.error.is_some(), "must refuse");
        assert_eq!(fs::read(&src).unwrap(), before, "the original is untouched");
        let _ = fs::remove_dir_all(&dir);
    }

    /// The turn on a PNG is in the picture itself, because PNG viewers mostly ignore a tag.
    #[test]
    fn a_png_is_turned_in_the_picture() {
        let dir = tmpdir("turn-png");
        let src = dir.join("a.png");
        let mut img = RgbImage::from_pixel(4, 2, Rgb([0, 0, 0]));
        img.put_pixel(0, 0, Rgb([255, 0, 0]));
        img.save(&src).unwrap();
        let r = export_one(&src, date(), 0, 90, &out_opts(&dir));
        assert!(r.error.is_none(), "{:?}", r.error);
        assert!(r.exif_written, "the date still goes inside the file");
        let out = PathBuf::from(r.target.unwrap());
        let back = image::open(&out).unwrap().to_rgb8();
        assert_eq!(back.dimensions(), (2, 4));
        // The top-left pixel of a picture turned a quarter clockwise is in its top-right corner.
        assert_eq!(back.get_pixel(1, 0)[0], 255);
        assert!(crate::exif::read_datetime_original(&fs::read(&out).unwrap()).is_some());
        assert_eq!(image::open(&src).unwrap().to_rgb8().dimensions(), (4, 2), "the original is not touched");
        let _ = fs::remove_dir_all(&dir);
    }

    /// A JPEG keeps its pixels (lossless) and gets the orientation tag; 'pixels' turns it anyway.
    #[test]
    fn a_jpeg_is_tagged_unless_pixels_is_chosen() {
        let dir = tmpdir("turn-jpg");
        let src = dir.join("b.jpg");
        RgbImage::from_pixel(8, 4, Rgb([120, 80, 40])).save_with_format(&src, ImageFormat::Jpeg).unwrap();
        let r = export_one(&src, date(), 0, 90, &out_opts(&dir));
        assert!(r.error.is_none(), "{:?}", r.error);
        let out = PathBuf::from(r.target.unwrap());
        assert_eq!(image::open(&out).unwrap().to_rgb8().dimensions(), (8, 4), "pixels untouched");
        // Orientation 6 (= 90 degrees clockwise), written as tag 0x0112, SHORT, count 1.
        let tag = [0x12u8, 0x01, 0x03, 0x00, 0x01, 0x00, 0x00, 0x00, 0x06, 0x00, 0x00, 0x00];
        assert!(fs::read(&out).unwrap().windows(tag.len()).any(|w| w == tag), "orientation tag missing");

        let dir2 = dir.join("px");
        let opts = ExportOptions { rotation_save: RotationSave::Pixels, ..out_opts(&dir2) };
        let r = export_one(&src, date(), 0, 90, &opts);
        assert!(r.error.is_none(), "{:?}", r.error);
        let out = PathBuf::from(r.target.unwrap());
        assert_eq!(image::open(&out).unwrap().to_rgb8().dimensions(), (4, 8), "picture turned");
        let _ = fs::remove_dir_all(&dir);
    }

    /// A scan from a phone carries an orientation tag. A copy of a photo you did not turn keeps it; a copy whose
    /// picture was turned does not (it would be applied on top of the turn).
    #[test]
    fn a_photo_you_did_not_turn_keeps_the_orientation_it_had() {
        let dir = tmpdir("keep-orient");
        let src = dir.join("o.jpg");
        RgbImage::from_pixel(8, 4, Rgb([120, 80, 40])).save_with_format(&src, ImageFormat::Jpeg).unwrap();
        let tagged = crate::exif::write_jpeg(
            &fs::read(&src).unwrap(),
            &crate::exif::ExifDate { datetime: "1990:01:01 12:00:00".into(), orientation: Some(6) },
        )
        .unwrap();
        fs::write(&src, &tagged).unwrap();
        assert_eq!(read_orientation(&fs::read(&src).unwrap()), Some(6));

        let r = export_one(&src, date(), 0, 0, &out_opts(&dir));
        assert!(r.error.is_none(), "{:?}", r.error);
        let out = PathBuf::from(r.target.unwrap());
        assert_eq!(read_orientation(&fs::read(&out).unwrap()), Some(6), "the tag it had is kept");
        assert_eq!(crate::exif::read_datetime_original(&fs::read(&out).unwrap()).as_deref(), Some("1998:07:15 12:00:00"));

        // turned in the picture: the old tag must not survive
        let opts = ExportOptions { rotation_save: RotationSave::Pixels, ..out_opts(&dir.join("px")) };
        let r = export_one(&src, date(), 0, 90, &opts);
        assert!(r.error.is_none(), "{:?}", r.error);
        let out = PathBuf::from(r.target.unwrap());
        assert_eq!(image::open(&out).unwrap().to_rgb8().dimensions(), (4, 8));
        assert_eq!(read_orientation(&fs::read(&out).unwrap()), None, "no old tag on top of a turned picture");

        // turned as a tag: the new turn replaces the old tag
        let r = export_one(&src, date(), 0, 180, &out_opts(&dir.join("tag")));
        assert!(r.error.is_none(), "{:?}", r.error);
        let out = PathBuf::from(r.target.unwrap());
        assert_eq!(read_orientation(&fs::read(&out).unwrap()), Some(3));
        let _ = fs::remove_dir_all(&dir);
    }

    /// No temporary file is left behind, and two files that differ only by extension do not share one.
    #[test]
    fn no_temporary_files_are_left_and_names_do_not_collide() {
        assert_eq!(temp_path(Path::new("/x/Scan.png")).file_name().unwrap().to_string_lossy(), "Scan.png.retrodate-tmp");
        assert_ne!(temp_path(Path::new("/x/Scan.png")), temp_path(Path::new("/x/Scan.jpg")));
        let dir = tmpdir("tmp");
        let src = dir.join("a.png");
        RgbImage::from_pixel(4, 4, Rgb([1, 2, 3])).save(&src).unwrap();
        let r = export_one(&src, date(), 0, 180, &out_opts(&dir));
        assert!(r.error.is_none(), "{:?}", r.error);
        let left: Vec<String> = names_in(&dir.join("out")).into_iter().filter(|n| n.contains("retrodate")).collect();
        assert!(left.is_empty(), "{left:?}");
        // A failed write cleans up too: the target is a folder, so the rename fails.
        let blocked = dir.join("out").join("b.png");
        fs::create_dir_all(&blocked).unwrap();
        assert!(write_atomic(&blocked, b"x").is_err());
        assert!(!dir.join("out").join("b.png.retrodate-tmp").exists());
        let _ = fs::remove_dir_all(&dir);
    }

    /// 'Change the originals' keeps every backup in one folder, and never replaces the first one.
    #[test]
    fn in_place_backups_go_in_one_folder_and_the_first_one_is_kept() {
        let dir = tmpdir("inplace");
        let src = dir.join("c.png");
        RgbImage::from_pixel(4, 4, Rgb([9, 8, 7])).save(&src).unwrap();
        let before = fs::read(&src).unwrap();
        let opts = ExportOptions { in_place: true, ..Default::default() };
        let r = export_one(&src, date(), 0, 0, &opts);
        assert!(r.error.is_none(), "{:?}", r.error);
        assert_eq!(names_in(&dir), vec![BACKUP_DIR.to_string(), "c.png".to_string()], "nothing else beside the photo");
        let backup = dir.join(BACKUP_DIR).join("c.png");
        assert_eq!(fs::read(&backup).unwrap(), before);
        assert_ne!(fs::read(&src).unwrap(), before, "the original now has its date");
        // Saving again must not replace the backup with the already-dated file.
        let r = export_one(&src, date(), 1, 0, &opts);
        assert!(r.error.is_none(), "{:?}", r.error);
        assert_eq!(fs::read(&backup).unwrap(), before, "the first backup is the true original");
        assert!(names_in(&dir.join(BACKUP_DIR)).iter().all(|n| !n.contains("tmp")));
        let _ = fs::remove_dir_all(&dir);
    }

    /// A backup the program made when it was called Emberstamp (in `.emberstamp-backups`) is the first, true original just the
    /// same: saving over the photo again must not make a new backup of the already-dated file in the new folder.
    #[test]
    fn a_backup_made_under_the_old_name_is_the_first_one_and_is_kept() {
        let dir = tmpdir("old-backup");
        let src = dir.join("c.png");
        RgbImage::from_pixel(4, 4, Rgb([9, 8, 7])).save(&src).unwrap();
        let old = dir.join(OLD_BACKUP_DIR);
        fs::create_dir_all(&old).unwrap();
        fs::write(old.join("c.png"), b"the true original").unwrap();
        let opts = ExportOptions { in_place: true, ..Default::default() };
        let r = export_one(&src, date(), 0, 0, &opts);
        assert!(r.error.is_none(), "{:?}", r.error);
        assert_eq!(fs::read(old.join("c.png")).unwrap(), b"the true original", "the old backup is untouched");
        assert!(!dir.join(BACKUP_DIR).exists(), "no second backup, not even an empty folder");
        let _ = fs::remove_dir_all(&dir);
    }

    /// Changing the originals changes them: with the date-prefix name chosen it must not make a renamed copy beside
    /// an original that is left as it was.
    #[test]
    fn changing_the_originals_keeps_their_names_even_with_a_date_prefix() {
        let dir = tmpdir("inplace-prefix");
        let src = dir.join("e.png");
        RgbImage::from_pixel(4, 4, Rgb([5, 6, 7])).save(&src).unwrap();
        let before = fs::read(&src).unwrap();
        let opts = ExportOptions { in_place: true, naming: Naming::DatePrefix, ..Default::default() };
        let r = export_one(&src, date(), 0, 0, &opts);
        assert!(r.error.is_none(), "{:?}", r.error);
        assert_eq!(PathBuf::from(r.target.clone().unwrap()), src);
        assert!(r.note.unwrap_or_default().contains("name was kept"));
        assert_eq!(names_in(&dir), vec![BACKUP_DIR.to_string(), "e.png".to_string()], "no renamed copy beside the original");
        assert_ne!(fs::read(&src).unwrap(), before, "the original itself was changed");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_turn_that_cannot_be_saved_is_said() {
        let dir = tmpdir("note");
        let src = dir.join("d.bmp");
        RgbImage::from_pixel(4, 2, Rgb([1, 1, 1])).save_with_format(&src, ImageFormat::Bmp).unwrap();
        let r = export_one(&src, date(), 0, 90, &out_opts(&dir));
        assert!(r.error.is_none(), "{:?}", r.error);
        let note = r.note.unwrap_or_default();
        assert!(note.contains("turn"), "{note}");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn old_settings_without_the_new_option_still_load() {
        let o: ExportOptions = serde_json::from_str(r#"{"inPlace":true,"naming":"date_prefix"}"#).unwrap();
        assert!(o.in_place && o.naming == Naming::DatePrefix);
        assert_eq!(o.rotation_save, RotationSave::Auto);
        let j = serde_json::to_string(&ExportOptions { rotation_save: RotationSave::Pixels, ..Default::default() }).unwrap();
        assert!(j.contains("\"rotationSave\":\"pixels\""), "{j}");
    }
}
