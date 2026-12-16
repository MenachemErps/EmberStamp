//! Minimal EXIF writer: DateTime, DateTimeOriginal, DateTimeDigitized and (optionally)
//! Orientation, written into
//! * JPEG - an `APP1 Exif` segment right after `SOI`/`APP0` (any old Exif segment is replaced);
//! * PNG  - an `eXIf` chunk before the first `IDAT` (any old one is replaced).
//!
//! The picture data itself is copied byte for byte, so nothing is re-compressed.
//! Other formats are not changed (the file date and name still carry the date).
//!
//! **Only these tags are written.** Anything else the old Exif block held (camera make and model, exposure, GPS) is
//! not carried over: merging two TIFF structures blind is how files get damaged. The one thing that IS carried over
//! is the Orientation tag of a photo you did not turn (see [`read_orientation`] and `export.rs`), because dropping it
//! changes how every viewer shows the photo.

use std::fmt;

#[derive(Debug)]
pub enum ExifError {
    NotJpeg,
    NotPng,
    Corrupt(&'static str),
    Unsupported(String),
}

impl fmt::Display for ExifError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ExifError::NotJpeg => write!(f, "not a JPEG file"),
            ExifError::NotPng => write!(f, "not a PNG file"),
            ExifError::Corrupt(s) => write!(f, "damaged file: {s}"),
            ExifError::Unsupported(s) => write!(f, "{s}"),
        }
    }
}

impl std::error::Error for ExifError {}

/// What to write. `datetime` is `YYYY:MM:DD HH:MM:SS` (EXIF's own format).
#[derive(Debug, Clone)]
pub struct ExifDate {
    pub datetime: String,
    /// EXIF Orientation value (1 = as stored, 3 = 180, 6 = 90 clockwise, 8 = 90 anticlockwise).
    pub orientation: Option<u16>,
}

/// EXIF orientation for "turn this many degrees clockwise to view".
pub fn orientation_for(rotation: u16) -> u16 {
    match rotation % 360 {
        90 => 6,
        180 => 3,
        270 => 8,
        _ => 1,
    }
}

fn ascii20(s: &str) -> [u8; 20] {
    let mut out = [0u8; 20];
    for (i, b) in s.bytes().take(19).enumerate() {
        out[i] = b;
    }
    out
}

/// Build a little-endian TIFF structure holding the tags.
pub fn build_tiff(d: &ExifDate) -> Vec<u8> {
    let dt = ascii20(&d.datetime);
    // IFD0 entries: [Orientation], DateTime, ExifIFD pointer.
    let n0: u16 = if d.orientation.is_some() { 3 } else { 2 };
    let ifd0_off: u32 = 8;
    let ifd0_size = 2 + 12 * n0 as u32 + 4;
    let dt0_off = ifd0_off + ifd0_size; // DateTime string
    let exif_off = dt0_off + 20;
    let n1: u16 = 2;
    let exif_size = 2 + 12 * n1 as u32 + 4;
    let dto_off = exif_off + exif_size; // DateTimeOriginal
    let dtd_off = dto_off + 20; // DateTimeDigitized

    let mut v: Vec<u8> = Vec::with_capacity(dtd_off as usize + 20);
    v.extend_from_slice(b"II");
    v.extend_from_slice(&42u16.to_le_bytes());
    v.extend_from_slice(&ifd0_off.to_le_bytes());

    let entry = |v: &mut Vec<u8>, tag: u16, typ: u16, count: u32, value: u32| {
        v.extend_from_slice(&tag.to_le_bytes());
        v.extend_from_slice(&typ.to_le_bytes());
        v.extend_from_slice(&count.to_le_bytes());
        v.extend_from_slice(&value.to_le_bytes());
    };
    // IFD0 (tags must be ascending)
    v.extend_from_slice(&n0.to_le_bytes());
    if let Some(o) = d.orientation {
        entry(&mut v, 0x0112, 3, 1, o as u32); // SHORT stored in the low bytes (little endian)
    }
    entry(&mut v, 0x0132, 2, 20, dt0_off);
    entry(&mut v, 0x8769, 4, 1, exif_off);
    v.extend_from_slice(&0u32.to_le_bytes());
    v.extend_from_slice(&dt);
    // Exif IFD
    v.extend_from_slice(&n1.to_le_bytes());
    entry(&mut v, 0x9003, 2, 20, dto_off);
    entry(&mut v, 0x9004, 2, 20, dtd_off);
    v.extend_from_slice(&0u32.to_le_bytes());
    v.extend_from_slice(&dt);
    v.extend_from_slice(&dt);
    v
}

/// Return a copy of a JPEG with a fresh Exif segment.
pub fn write_jpeg(src: &[u8], d: &ExifDate) -> Result<Vec<u8>, ExifError> {
    if src.len() < 4 || src[0] != 0xFF || src[1] != 0xD8 {
        return Err(ExifError::NotJpeg);
    }
    let tiff = build_tiff(d);
    let seg_len = 2 + 6 + tiff.len();
    if seg_len > 0xFFFF {
        return Err(ExifError::Corrupt("Exif block too large"));
    }
    let mut app1 = Vec::with_capacity(seg_len + 2);
    app1.extend_from_slice(&[0xFF, 0xE1]);
    app1.extend_from_slice(&(seg_len as u16).to_be_bytes());
    app1.extend_from_slice(b"Exif\0\0");
    app1.extend_from_slice(&tiff);

    let mut out = Vec::with_capacity(src.len() + app1.len());
    out.extend_from_slice(&src[..2]);
    let mut i = 2usize;
    let mut inserted = false;
    loop {
        if i + 4 > src.len() {
            return Err(ExifError::Corrupt("ran out of data before the image"));
        }
        if src[i] != 0xFF {
            return Err(ExifError::Corrupt("bad marker"));
        }
        let marker = src[i + 1];
        if marker == 0xFF {
            i += 1; // fill byte
            continue;
        }
        // Start of scan (or anything without a length): copy the rest verbatim.
        if marker == 0xDA || (0xD0..=0xD9).contains(&marker) || marker == 0x01 {
            if !inserted {
                out.extend_from_slice(&app1);
            }
            out.extend_from_slice(&src[i..]);
            return Ok(out);
        }
        let len = u16::from_be_bytes([src[i + 2], src[i + 3]]) as usize;
        if len < 2 || i + 2 + len > src.len() {
            return Err(ExifError::Corrupt("bad segment length"));
        }
        let seg = &src[i..i + 2 + len];
        let is_exif = marker == 0xE1 && len >= 8 && &seg[4..10] == b"Exif\0\0";
        if !inserted && marker != 0xE0 {
            out.extend_from_slice(&app1);
            inserted = true;
        }
        if !is_exif {
            out.extend_from_slice(seg);
        }
        i += 2 + len;
    }
}

fn crc32(data: &[u8]) -> u32 {
    let mut crc = 0xFFFF_FFFFu32;
    for &b in data {
        crc ^= b as u32;
        for _ in 0..8 {
            let mask = (crc & 1).wrapping_neg();
            crc = (crc >> 1) ^ (0xEDB8_8320 & mask);
        }
    }
    !crc
}

/// Return a copy of a PNG with a fresh `eXIf` chunk.
pub fn write_png(src: &[u8], d: &ExifDate) -> Result<Vec<u8>, ExifError> {
    const SIG: [u8; 8] = [0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A];
    if src.len() < 8 || src[..8] != SIG {
        return Err(ExifError::NotPng);
    }
    let tiff = build_tiff(d);
    let mut chunk = Vec::with_capacity(tiff.len() + 12);
    chunk.extend_from_slice(&(tiff.len() as u32).to_be_bytes());
    let mut typed = Vec::with_capacity(tiff.len() + 4);
    typed.extend_from_slice(b"eXIf");
    typed.extend_from_slice(&tiff);
    chunk.extend_from_slice(&typed);
    chunk.extend_from_slice(&crc32(&typed).to_be_bytes());

    let mut out = Vec::with_capacity(src.len() + chunk.len());
    out.extend_from_slice(&SIG);
    let mut i = 8usize;
    let mut inserted = false;
    while i + 12 <= src.len() {
        let len = u32::from_be_bytes([src[i], src[i + 1], src[i + 2], src[i + 3]]) as usize;
        let end = i + 12 + len;
        if end > src.len() {
            return Err(ExifError::Corrupt("bad chunk length"));
        }
        let kind = &src[i + 4..i + 8];
        if kind == b"IDAT" && !inserted {
            out.extend_from_slice(&chunk);
            inserted = true;
        }
        if kind != b"eXIf" {
            out.extend_from_slice(&src[i..end]);
        }
        i = end;
    }
    if !inserted {
        return Err(ExifError::Corrupt("no image data"));
    }
    Ok(out)
}

/// Write the date into file bytes according to the extension. `None` means "format not supported".
pub fn write_for_extension(ext: &str, src: &[u8], d: &ExifDate) -> Option<Result<Vec<u8>, ExifError>> {
    match ext.to_ascii_lowercase().as_str() {
        "jpg" | "jpeg" | "jpe" => Some(write_jpeg(src, d)),
        "png" => Some(write_png(src, d)),
        _ => None,
    }
}

/// Read DateTimeOriginal back (used by the tests and the app's "already dated" check).
pub fn read_datetime_original(bytes: &[u8]) -> Option<String> {
    // Find the TIFF header inside a JPEG APP1 or PNG eXIf and walk to tag 0x9003.
    let start = find_tiff(bytes)?;
    let t = &bytes[start..];
    if t.len() < 8 || &t[..2] != b"II" {
        return None;
    }
    let u16le = |o: usize| -> Option<u16> { Some(u16::from_le_bytes([*t.get(o)?, *t.get(o + 1)?])) };
    let u32le = |o: usize| -> Option<u32> { Some(u32::from_le_bytes([*t.get(o)?, *t.get(o + 1)?, *t.get(o + 2)?, *t.get(o + 3)?])) };
    let find_tag = |ifd: usize, tag: u16| -> Option<u32> {
        let n = u16le(ifd)? as usize;
        for k in 0..n {
            let e = ifd + 2 + 12 * k;
            if u16le(e)? == tag {
                return u32le(e + 8);
            }
        }
        None
    };
    let ifd0 = u32le(4)? as usize;
    let exif = find_tag(ifd0, 0x8769)? as usize;
    let off = find_tag(exif, 0x9003)? as usize;
    let s = t.get(off..off + 19)?;
    Some(String::from_utf8_lossy(s).to_string())
}

fn find_tiff(bytes: &[u8]) -> Option<usize> {
    let needle_jpeg = b"Exif\0\0II";
    if let Some(p) = bytes.windows(needle_jpeg.len()).position(|w| w == needle_jpeg) {
        return Some(p + 6);
    }
    let needle_png = b"eXIfII";
    bytes.windows(needle_png.len()).position(|w| w == needle_png).map(|p| p + 4)
}

/// The Orientation tag (1-8) of the first Exif block in a JPEG or PNG, in either byte order, or `None` when there is
/// none (or it is not a sensible value). A scan from a phone or some scanners carries one; a viewer applies it, so
/// a copy that loses it shows the photo a different way up.
pub fn read_orientation(bytes: &[u8]) -> Option<u16> {
    let jpeg = bytes
        .windows(8)
        .position(|w| &w[..6] == b"Exif\0\0" && (&w[6..8] == b"II" || &w[6..8] == b"MM"))
        .map(|p| p + 6);
    let start = match jpeg {
        Some(p) => p,
        None => bytes.windows(6).position(|w| &w[..4] == b"eXIf" && (&w[4..6] == b"II" || &w[4..6] == b"MM")).map(|p| p + 4)?,
    };
    let t = &bytes[start..];
    let little = &t[..2] == b"II";
    let u16at = |o: usize| -> Option<u16> {
        let b = [*t.get(o)?, *t.get(o + 1)?];
        Some(if little { u16::from_le_bytes(b) } else { u16::from_be_bytes(b) })
    };
    let u32at = |o: usize| -> Option<u32> {
        let b = [*t.get(o)?, *t.get(o + 1)?, *t.get(o + 2)?, *t.get(o + 3)?];
        Some(if little { u32::from_le_bytes(b) } else { u32::from_be_bytes(b) })
    };
    if u16at(2)? != 42 {
        return None;
    }
    let ifd0 = u32at(4)? as usize;
    let n = u16at(ifd0)? as usize;
    for k in 0..n.min(256) {
        let e = ifd0 + 2 + 12 * k;
        if u16at(e)? == 0x0112 {
            // a SHORT with a count of 1: the value is in the first two bytes of the four-byte field, in the file's byte order
            let v = u16at(e + 8)?;
            return if (1..=8).contains(&v) { Some(v) } else { None };
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::{ImageFormat, RgbImage};
    use std::io::Cursor;

    fn sample(format: ImageFormat) -> Vec<u8> {
        let img = RgbImage::from_fn(16, 12, |x, y| image::Rgb([(x * 10) as u8, (y * 20) as u8, 90]));
        let mut buf = Cursor::new(Vec::new());
        img.write_to(&mut buf, format).unwrap();
        buf.into_inner()
    }

    fn date() -> ExifDate {
        ExifDate { datetime: "1998:07:15 12:00:00".into(), orientation: Some(6) }
    }

    #[test]
    fn jpeg_round_trip_and_still_decodes() {
        let src = sample(ImageFormat::Jpeg);
        let out = write_jpeg(&src, &date()).unwrap();
        assert_eq!(read_datetime_original(&out).as_deref(), Some("1998:07:15 12:00:00"));
        let img = image::load_from_memory_with_format(&out, ImageFormat::Jpeg).unwrap();
        assert_eq!(img.width(), 16);
        // writing twice replaces, not duplicates
        let again = write_jpeg(&out, &ExifDate { datetime: "2001:01:02 12:00:00".into(), orientation: None }).unwrap();
        assert_eq!(read_datetime_original(&again).as_deref(), Some("2001:01:02 12:00:00"));
        assert_eq!(again.windows(6).filter(|w| *w == b"Exif\0\0").count(), 1);
    }

    #[test]
    fn png_round_trip_and_still_decodes() {
        let src = sample(ImageFormat::Png);
        let out = write_png(&src, &date()).unwrap();
        assert_eq!(read_datetime_original(&out).as_deref(), Some("1998:07:15 12:00:00"));
        let img = image::load_from_memory_with_format(&out, ImageFormat::Png).unwrap();
        assert_eq!(img.height(), 12);
    }

    #[test]
    fn crc_matches_known_value() {
        assert_eq!(crc32(b"IEND"), 0xAE42_6082);
    }

    #[test]
    fn the_orientation_is_read_back_from_jpeg_and_png_and_absent_when_there_is_none() {
        let jpg = write_jpeg(&sample(ImageFormat::Jpeg), &date()).unwrap();
        assert_eq!(read_orientation(&jpg), Some(6));
        let png = write_png(&sample(ImageFormat::Png), &ExifDate { datetime: "1998:07:15 12:00:00".into(), orientation: Some(8) }).unwrap();
        assert_eq!(read_orientation(&png), Some(8));
        let none = write_jpeg(&sample(ImageFormat::Jpeg), &ExifDate { datetime: "1998:07:15 12:00:00".into(), orientation: None }).unwrap();
        assert_eq!(read_orientation(&none), None);
        assert_eq!(read_orientation(&sample(ImageFormat::Jpeg)), None, "a file with no Exif block");
        assert_eq!(read_orientation(b""), None);
    }

    /// Cameras and phones write big-endian (`MM`) Exif as often as little-endian.
    #[test]
    fn a_big_endian_orientation_is_read() {
        // "Exif\0\0", then the TIFF block: "MM", 42, the first IFD at 8, one entry (tag 0x0112, SHORT, count 1, value 8), no next IFD.
        let b = b"Exif\0\0MM\0\x2a\0\0\0\x08\0\x01\x01\x12\0\x03\0\0\0\x01\0\x08\0\0\0\0\0\0".to_vec();
        assert_eq!(read_orientation(&b), Some(8));
        // The value is the FIRST two bytes of the four-byte field: 6 ("Exif\0\0") + 8 (TIFF header) + 2 (entry count) + 8 (tag, type,
        // count) = 24. An out-of-range value there is not an orientation. (An earlier version of this test wrote to the last two
        // bytes of the field, which are padding, so it never changed the value it meant to.)
        let at = 6 + 8 + 2 + 8;
        assert_eq!(&b[at..at + 2], &[0u8, 8u8], "this is where the value is");
        let mut bad = b.clone();
        bad[at] = 0;
        bad[at + 1] = 9;
        assert_eq!(read_orientation(&bad), None);
        let mut zero = b.clone();
        zero[at + 1] = 0;
        assert_eq!(read_orientation(&zero), None, "0 is not an orientation either");
        // a header that is cut short is just "none"
        assert_eq!(read_orientation(&b[..14]), None);
    }
}
