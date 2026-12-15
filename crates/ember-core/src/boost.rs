//! A second chance for a stamp the main search missed.
//!
//! [`crate::engine`] (and [`crate::spot`] on top of it) stay exactly as they are and are tried first. Only
//! when they come back without a date they are sure of does this run, and it can only *add*: its reading
//! is used when it has a date and the main one has none or is less sure, and it is never marked ok (you
//! confirm it). It needs the trained reader; without one it does nothing.
//!
//! What it does differently from the main search, which was missing stamps in three ways:
//!
//! * Where to look. [`crate::dots`] proposes rows of dots or dashes from how the ink is *built*, not how
//!   much there is, so a faint dot-matrix stamp, or one beside a red sleeve, is still proposed. Each
//!   proposal is cut a little loose and a little looser, and the trained reader says what, if anything,
//!   it reads. The reported stamp box is the row itself (tight), not the cut.
//! * How big. The digit size is only an estimate, so rows are looked for at five sizes around it (and
//!   around the box, for a tight box you drew).
//! * The fallback slide. Boxes about a stamp's size are slid along the strip, stepping *less than a box
//!   high* across it - the old slide stepped further than a box was high, so a stamp lying between two
//!   boxes was cut by both - and each size gets its own budget of reads.
//!
//! On top of that sits the OPTIONAL brightened read ([`crate::enhance`], `EngineOptions::enhance`, off by
//! default). Only when it is on, and only for a box the steps above could not give a date for, a
//! brightened copy of the stamp box is read too. What it finds is always offered for review
//! (`Status::Check`), never accepted. With the setting off, none of that code runs and every result is
//! exactly what it was before.

use crate::diag;
use crate::dots;
use crate::enhance;
use crate::engine::{self, map_back, outward_rotation, upright_crop};
use crate::layout::print_rect;
use crate::model::*;
use crate::spot;
use crate::stamp_map::score_map;
use crate::stampnet::{self, NetRead};
use image::RgbImage;
use std::path::Path;
use std::time::Instant;

/// A rescued reading must be at least this sure of its date. It is only ever offered as "check".
const MIN_CONF: f32 = 0.25;

/// A box found only by sliding along the strip (nothing proposed it) must be surer: with nothing to say
/// *why* that place, a date read from plain texture has to be believed more.
const SLIDE_MIN_CONF: f32 = 0.40;

/// Most trained-reader reads spent on the proposed rows of one crop.
const PROPOSAL_READS: usize = 36;

/// Most trained-reader reads spent on the fallback slide of one crop.
const SLIDE_READS: usize = 48;

/// Hard cap on the time the brightened read may spend on one photo: no further box is started after this.
const MAX_ENHANCE_SCAN_MS: u128 = 250;

/// Most boxes the brightened read tries on one scanned photo.
const MAX_ENHANCE_BOXES: usize = 3;

/// Digit sizes looked at, as multiples of the estimate (the estimate's own first).
const SCALES: [f32; 5] = [1.0, 0.7, 1.4, 0.5, 1.9];

/// The best read so far: where the stamp is (in the upright crop) and what the reader made of it.
struct Hit {
    stamp: Rect,
    read: NetRead,
}

/// True when this reading already has a date the reader is confident in.
fn good(r: Option<&Reading>, opts: &EngineOptions) -> bool {
    r.map_or(false, |r| r.date.is_some() && r.confidence >= opts.accept_confidence)
}

/// Two boxes that are (nearly) the same place: not worth reading twice.
fn same_box(a: Rect, b: Rect) -> bool {
    let x0 = a.x.max(b.x);
    let y0 = a.y.max(b.y);
    let x1 = a.right().min(b.right());
    let y1 = a.bottom().min(b.bottom());
    if x1 <= x0 || y1 <= y0 {
        return false;
    }
    let inter = (x1 - x0) as f32 * (y1 - y0) as f32;
    let smaller = (a.w as f32 * a.h as f32).min(b.w as f32 * b.h as f32);
    smaller > 0.0 && inter / smaller > 0.85
}

/// A row grown by `px` row-heights each side along the row and `py` across it, kept inside the crop.
fn pad_row(r: Rect, px: f32, py: f32, cw: u32, ch: u32) -> Rect {
    let h = r.h as f32;
    let x0 = (r.x as f32 - px * h).max(0.0) as u32;
    let y0 = (r.y as f32 - py * h).max(0.0) as u32;
    let x1 = (((r.x + r.w) as f32) + px * h).min(cw as f32) as u32;
    let y1 = (((r.y + r.h) as f32) + py * h).min(ch as f32) as u32;
    Rect::new(x0, y0, x1.saturating_sub(x0), y1.saturating_sub(y0))
}

/// Read `area` of the crop with the trained reader; keep it when it is the surest date so far.
fn read_box(crop: &RgbImage, area: Rect, stamp: Rect, min_conf: f32, opts: &EngineOptions, best: &mut Option<Hit>) {
    if area.w < 8 || area.h < 8 {
        return;
    }
    let sub = image::imageops::crop_imm(crop, area.x, area.y, area.w, area.h).to_image();
    let Some(nr) = stampnet::read(&sub, opts) else { return };
    if nr.dates.is_empty() || nr.confidence < min_conf {
        return;
    }
    if best.as_ref().map_or(true, |b| nr.confidence > b.read.confidence) {
        *best = Some(Hit { stamp, read: nr });
    }
}

/// Rows of dots or dashes, at several sizes, each read loosely and more loosely cut.
fn propose(crop: &RgbImage, refs: &[f32], opts: &EngineOptions, tried: &mut Vec<Rect>, best: &mut Option<Hit>) -> usize {
    let (cw, ch) = (crop.width(), crop.height());
    let mut reads = 0usize;
    'outer: for &reference in refs {
        for &scale in SCALES.iter() {
            let dh = reference * scale;
            if dh < 6.0 || dh > ch as f32 * 2.0 {
                continue;
            }
            let score = score_map(crop, dh);
            for d in dots::find_rows(&score, dh).into_iter().take(3) {
                let stamp = Rect::new(d.row.x as u32, d.row.y as u32, d.row.w as u32, d.row.h as u32);
                for (px, py) in [(0.6f32, 0.35f32), (1.5, 0.5)] {
                    let area = pad_row(stamp, px, py, cw, ch);
                    if tried.iter().any(|t| same_box(*t, area)) {
                        continue;
                    }
                    if reads >= PROPOSAL_READS {
                        break 'outer;
                    }
                    reads += 1;
                    tried.push(area);
                    read_box(crop, area, stamp, MIN_CONF, opts, best);
                }
            }
        }
    }
    reads
}

/// Slide stamp-sized boxes along the strip, overlapping both ways, at two sizes.
fn slide(crop: &RgbImage, reference: f32, opts: &EngineOptions, tried: &mut Vec<Rect>, best: &mut Option<Hit>) {
    let (cw_all, ch_all) = (crop.width(), crop.height());
    if cw_all < 16 || ch_all < 8 {
        return;
    }
    for scale in [1.0f32, 1.6] {
        let mut reads = 0usize;
        let bh = ((1.5 * reference * scale).round() as u32).max(12).min(ch_all);
        let bw = (bh * 6).min(cw_all);
        let step_x = (bw / 2).max(8);
        let step_y = (bh / 2).max(6);
        let mut y = 0u32;
        loop {
            let mut x = 0u32;
            loop {
                if reads >= SLIDE_READS / 2 {
                    break;
                }
                let area = Rect::new(x, y, bw, bh);
                if !tried.iter().any(|t| same_box(*t, area)) {
                    reads += 1;
                    tried.push(area);
                    read_box(crop, area, area, SLIDE_MIN_CONF, opts, best);
                }
                if x + bw >= cw_all {
                    break;
                }
                x = (x + step_x).min(cw_all - bw);
            }
            if y + bh >= ch_all || reads >= SLIDE_READS / 2 {
                break;
            }
            y = (y + step_y).min(ch_all - bh);
        }
    }
}

/// Look for a stamp in `rect` (turned `rotation` to be upright) the way described at the top. `refs` are
/// the digit heights to look for, in pixels of the upright crop; `slide_too` adds the fallback slide when
/// nothing was proposed (for a box or corner you picked yourself, not for every scan).
fn rescue(img: &RgbImage, rect: Rect, rotation: u16, refs: &[f32], opts: &EngineOptions, slide_too: bool) -> Option<Reading> {
    if !stampnet::available() || refs.is_empty() {
        return None;
    }
    let rect = rect.clamp_to(img.width(), img.height());
    if rect.w < 16 || rect.h < 8 {
        return None;
    }
    let crop = upright_crop(img, rect, rotation);
    let mut tried: Vec<Rect> = Vec::new();
    let mut best: Option<Hit> = None;
    propose(&crop, refs, opts, &mut tried, &mut best);
    if best.is_none() && slide_too {
        slide(&crop, refs[0], opts, &mut tried, &mut best);
    }
    let hit = best?;
    let first = hit.read.dates.first()?;
    let stamp = map_back(rect, rotation, hit.stamp.x, hit.stamp.y, hit.stamp.w, hit.stamp.h);
    Some(Reading {
        text: hit.read.text.clone(),
        date: Some(first.date.format("%Y-%m-%d").to_string()),
        order: Some(first.order.to_string()),
        alternatives: hit.read.dates.iter().skip(1).take(3).map(|d| d.date.format("%Y-%m-%d").to_string()).collect(),
        confidence: hit.read.confidence,
        strength: 0.0,
        corner: Corner::Custom,
        stamp,
        rotation: norm_rotation(rotation as i32),
    })
}

/// [`engine::read_marked`], and when that gives no date it is sure of, the rescue search in the same box.
/// (With the optional brightened read on, see [`read_marked_ex`].)
pub fn read_marked(img: &RgbImage, rect: Rect, rotation: Option<u16>, opts: &EngineOptions) -> Option<Reading> {
    read_marked_ex(img, rect, rotation, opts).0
}

/// [`read_marked`], and also the name of the brightened variant when the reading came only from a
/// brightened copy of the box (`None` for every normal read, and always `None` with the option off).
///
/// With `EngineOptions::enhance` off this is exactly the normal read. With it on, a box the normal read
/// gave no valid date for is read once more from a brightened copy; what that finds is capped at a low
/// confidence and the app always marks it "check".
pub fn read_marked_ex(
    img: &RgbImage,
    rect: Rect,
    rotation: Option<u16>,
    opts: &EngineOptions,
) -> (Option<Reading>, Option<String>) {
    let base = read_marked_core(img, rect, rotation, opts);
    if opts.enhance != EnhanceMode::Fallback {
        return (base, None);
    }
    if base.as_ref().map_or(false, |r| r.date.is_some()) {
        diag::note(diag::BASIC, || "  brightened read not tried: the normal read of that box already gave a date".to_string());
        return (base, None);
    }
    let rect = rect.clamp_to(img.width(), img.height());
    let print = print_rect(img);
    let turn = rotation.map(|r| norm_rotation(r as i32)).unwrap_or_else(|| outward_rotation(print, rect));
    match enhance::read_box(img, rect, turn, opts) {
        Some((reading, variant)) => {
            diag::note(diag::BASIC, || {
                format!(
                    "  brightened read USED for that box: {} {:?} -> {} (confidence {:.2}); it waits for you to check",
                    variant,
                    reading.text,
                    reading.date.as_deref().unwrap_or("no date"),
                    reading.confidence
                )
            });
            (Some(reading), Some(variant.to_string()))
        }
        None => {
            diag::note(diag::BASIC, || "  brightened read ignored for that box: it gave no valid date".to_string());
            (base, None)
        }
    }
}

/// The search without the optional brightened read: [`engine::read_marked`] plus the rescue search.
fn read_marked_core(img: &RgbImage, rect: Rect, rotation: Option<u16>, opts: &EngineOptions) -> Option<Reading> {
    let base = engine::read_marked(img, rect, rotation, opts);
    if good(base.as_ref(), opts) || !stampnet::available() {
        return base;
    }
    let started = Instant::now();
    let rect = rect.clamp_to(img.width(), img.height());
    if rect.w < 4 || rect.h < 4 {
        return base;
    }
    let print = print_rect(img);
    let turn = rotation.map(|r| norm_rotation(r as i32)).unwrap_or_else(|| outward_rotation(print, rect));
    let global = print.w.max(print.h) as f32 * opts.digit_height.clamp(0.005, 0.1);
    let mut refs = vec![global];
    // A tight box: the digits are about as high as the box, whatever the digit-size setting says.
    let (uw, uh) = if turn == 90 || turn == 270 { (rect.h, rect.w) } else { (rect.w, rect.h) };
    let short = uw.min(uh) as f32;
    let tight = 0.7 * short;
    if short < 3.0 * global && tight > 6.0 && (tight < 0.75 * global || tight > 1.33 * global) {
        refs.push(tight);
    }
    let Some(found) = rescue(img, rect, turn, &refs, opts, true) else {
        diag::note(diag::BASIC, || "  rescue search in that box: found nothing".to_string());
        return base;
    };
    diag::note(diag::BASIC, || {
        format!(
            "  rescue search in that box: read {:?} -> {} (confidence {:.2}) in {} ms",
            found.text,
            found.date.as_deref().unwrap_or("no date"),
            found.confidence,
            started.elapsed().as_millis()
        )
    });
    let better = base.as_ref().map_or(true, |b| b.date.is_none() || found.confidence > b.confidence);
    if better {
        Some(found)
    } else {
        base
    }
}

/// [`spot::analyze_image`], and when that ends with no date it is sure of, the rescue search over the
/// four corner windows. A reading it finds is offered as "check", never "ok".
/// (With the optional brightened read on, see [`analyze_image_ex`].)
pub fn analyze_image(img: &RgbImage, opts: &EngineOptions) -> Analysis {
    analyze_image_ex(img, opts).0
}

/// [`analyze_image`], and also the name of the brightened variant when the photo's date came only from a
/// brightened copy of a stamp box (`None` otherwise, and always `None` with the option off).
///
/// With `EngineOptions::enhance` off this is exactly [`analyze_image`]. With it on, a photo that is not
/// `Ok` after the normal search gets its candidate boxes (at most three) read from brightened copies; the
/// result is merged conservatively by [`merge_scan`] and can never make a photo `Ok`.
pub fn analyze_image_ex(img: &RgbImage, opts: &EngineOptions) -> (Analysis, Option<String>) {
    let mut a = analyze_core(img, opts);
    if opts.enhance != EnhanceMode::Fallback {
        return (a, None);
    }
    if a.status == Status::Ok || good(a.best.as_ref(), opts) {
        diag::note(diag::BASIC, || "  brightened read not tried: the normal read is already sure".to_string());
        return (a, None);
    }
    // The boxes there is something to read in: the best candidate's stamp row, then the next best rows.
    let mut boxes: Vec<(Rect, u16, Corner)> = Vec::new();
    if let Some(b) = a.best.as_ref() {
        boxes.push((b.stamp, b.rotation, b.corner));
    }
    for c in &a.candidates {
        if boxes.len() >= MAX_ENHANCE_BOXES {
            break;
        }
        if !boxes.iter().any(|(r, _, _)| same_box(*r, c.stamp)) {
            boxes.push((c.stamp, c.rotation, c.corner));
        }
    }
    if boxes.is_empty() {
        diag::note(diag::BASIC, || "  brightened read not tried: no stamp box to read".to_string());
        return (a, None);
    }
    let started = Instant::now();
    let mut found: Option<(Reading, &'static str)> = None;
    for (rect, rot, corner) in boxes {
        if started.elapsed().as_millis() > MAX_ENHANCE_SCAN_MS {
            break;
        }
        if let Some((mut r, v)) = enhance::read_box(img, rect, rot, opts) {
            r.corner = corner;
            if found.as_ref().map_or(true, |(f, _)| r.confidence > f.confidence) {
                found = Some((r, v));
            }
        }
    }
    let marker = match found {
        Some((r, v)) => merge_scan(&mut a, r, v),
        None => {
            diag::note(diag::BASIC, || "  brightened read ignored: none of the boxes gave a valid date".to_string());
            None
        }
    };
    a.elapsed_ms += started.elapsed().as_millis() as u64;
    (a, marker)
}

/// Put a brightened reading into an analysis the normal search could not finish. Conservative:
/// * no valid date so far -> the brightened reading becomes the best one, as "check" (returns its variant);
/// * a valid but unsure date, the same one -> nothing changes (it only agreed);
/// * a valid but unsure date, a different one -> kept as a candidate so Review can show it, best unchanged.
/// A photo is never made `Ok` here, whatever the confidence.
fn merge_scan(a: &mut Analysis, r: Reading, variant: &'static str) -> Option<String> {
    let has_date = a.best.as_ref().map_or(false, |b| b.date.is_some());
    if !has_date {
        diag::note(diag::BASIC, || {
            format!(
                "  brightened read USED ({}): {:?} -> {} (confidence {:.2}); it waits for you to check",
                variant,
                r.text,
                r.date.as_deref().unwrap_or("no date"),
                r.confidence
            )
        });
        a.candidates.insert(0, r.clone());
        a.candidates.truncate(6);
        a.best = Some(r);
        a.status = Status::Check;
        return Some(variant.to_string());
    }
    let same = a.best.as_ref().and_then(|b| b.date.as_deref()) == r.date.as_deref();
    if same {
        diag::note(diag::BASIC, || {
            format!("  brightened read ignored ({}): it agreed with the normal read ({})", variant, r.date.as_deref().unwrap_or(""))
        });
    } else {
        diag::note(diag::BASIC, || {
            format!(
                "  brightened read kept as a candidate only ({}): {} differs from the normal read",
                variant,
                r.date.as_deref().unwrap_or("")
            )
        });
        a.candidates.push(r);
        a.candidates.truncate(6);
    }
    None
}

/// The search without the optional brightened read.
fn analyze_core(img: &RgbImage, opts: &EngineOptions) -> Analysis {
    let mut a = spot::analyze_image(img, opts);
    if a.status == Status::Ok || good(a.best.as_ref(), opts) || !stampnet::available() {
        return a;
    }
    let started = Instant::now();
    let long = a.print_rect.w.max(a.print_rect.h) as f32;
    let reference = long * opts.digit_height.clamp(0.005, 0.1);
    let mut found: Option<Reading> = None;
    for win in a.windows.clone() {
        if let Some(mut r) = rescue(img, win.rect, win.rotation, &[reference], opts, false) {
            r.corner = win.corner;
            diag::note(diag::BASIC, || {
                format!(
                    "  rescue search, {:?}: read {:?} -> {} (confidence {:.2})",
                    win.corner,
                    r.text,
                    r.date.as_deref().unwrap_or("no date"),
                    r.confidence
                )
            });
            if found.as_ref().map_or(true, |f| r.confidence > f.confidence) {
                found = Some(r);
            }
        }
    }
    if let Some(r) = found {
        let replace = match a.best.as_ref() {
            None => true,
            Some(b) => b.date.is_none() || (b.date != r.date && r.confidence > b.confidence + 0.05),
        };
        if replace {
            a.candidates.insert(0, r.clone());
            a.candidates.truncate(6);
            a.best = Some(r);
            a.status = Status::Check;
        }
    }
    a.elapsed_ms += started.elapsed().as_millis() as u64;
    a
}

/// Load and analyse a file (with the rescue search).
pub fn analyze_path(path: &Path, opts: &EngineOptions) -> Result<Analysis, EngineError> {
    let img = engine::load_rgb(path)?;
    Ok(analyze_image(&img, opts))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_padded_row_stays_inside_the_crop() {
        let r = pad_row(Rect::new(5, 3, 100, 20), 1.5, 0.5, 120, 30);
        assert!(r.right() <= 120 && r.bottom() <= 30, "{r:?}");
        assert!(r.w > 100 && r.h > 20, "{r:?}");
    }

    #[test]
    fn the_same_place_is_not_read_twice() {
        let a = Rect::new(10, 10, 100, 30);
        assert!(same_box(a, a));
        assert!(same_box(a, Rect::new(11, 10, 100, 30)));
        assert!(!same_box(a, Rect::new(300, 10, 100, 30)));
        assert!(!same_box(a, Rect::new(10, 200, 100, 30)));
    }

    // ---------------------------------------------------------------- the optional brightened read

    fn reading_json(text: &str, date: Option<&str>, conf: f32) -> Reading {
        serde_json::from_value(serde_json::json!({
            "text": text, "date": date, "order": "MDY", "alternatives": [], "confidence": conf, "strength": 0.5,
            "corner": "bottom-right", "stamp": { "x": 10, "y": 20, "w": 90, "h": 14 }, "rotation": 0
        }))
        .expect("a Reading")
    }

    fn analysis_with(best: Option<Reading>, status: Status) -> Analysis {
        let candidates = best.iter().cloned().collect::<Vec<_>>();
        Analysis {
            width: 600,
            height: 400,
            print_rect: Rect::new(0, 0, 600, 400),
            windows: Vec::new(),
            best,
            candidates,
            status,
            elapsed_ms: 0,
        }
    }

    #[test]
    fn a_brightened_date_where_there_was_none_becomes_best_as_check_never_ok() {
        for before in [Status::Check, Status::NoStamp] {
            let mut a = analysis_with(Some(reading_json("7 1", None, 0.2)), before);
            // Even a (capped) confidence above the accept level must not make the photo ok.
            let r = reading_json("7 15 '98", Some("1998-07-15"), 0.99);
            let marker = merge_scan(&mut a, r, "ink_axis");
            assert_eq!(marker.as_deref(), Some("ink_axis"));
            assert_eq!(a.status, Status::Check, "from {before:?}");
            assert_eq!(a.best.as_ref().and_then(|b| b.date.as_deref()), Some("1998-07-15"));
            assert_eq!(a.candidates[0].date.as_deref(), Some("1998-07-15"));
        }
    }

    #[test]
    fn a_brightened_date_that_only_agrees_changes_nothing() {
        let mut a = analysis_with(Some(reading_json("7 15 '98", Some("1998-07-15"), 0.4)), Status::Check);
        let marker = merge_scan(&mut a, reading_json("7 15 '98", Some("1998-07-15"), 0.5), "red");
        assert!(marker.is_none());
        assert_eq!(a.status, Status::Check);
        assert_eq!(a.candidates.len(), 1);
        assert_eq!(a.best.as_ref().map(|b| b.confidence), Some(0.4));
    }

    #[test]
    fn a_different_brightened_date_is_only_a_candidate() {
        let mut a = analysis_with(Some(reading_json("7 15 '98", Some("1998-07-15"), 0.4)), Status::Check);
        let marker = merge_scan(&mut a, reading_json("7 16 '98", Some("1998-07-16"), 0.5), "red_minus_blue");
        assert!(marker.is_none());
        assert_eq!(a.status, Status::Check);
        assert_eq!(a.best.as_ref().and_then(|b| b.date.as_deref()), Some("1998-07-15"));
        assert_eq!(a.candidates.len(), 2);
        assert_eq!(a.candidates[1].date.as_deref(), Some("1998-07-16"));
    }

    #[test]
    fn the_candidate_list_stays_a_handful() {
        let mut a = analysis_with(Some(reading_json("7 1", None, 0.2)), Status::Check);
        for _ in 0..10 {
            a.candidates.push(reading_json("x", None, 0.1));
        }
        merge_scan(&mut a, reading_json("7 15 '98", Some("1998-07-15"), 0.5), "red");
        assert!(a.candidates.len() <= 6);
    }

    /// A plain grey picture: nothing on it for any search to find.
    fn blank() -> RgbImage {
        RgbImage::from_pixel(600, 400, image::Rgb([128, 128, 128]))
    }

    #[test]
    fn with_the_option_off_a_read_is_exactly_the_normal_read() {
        let img = blank();
        let off = EngineOptions::default();
        assert_eq!(off.enhance, EnhanceMode::Off);
        let (a, marker) = analyze_image_ex(&img, &off);
        let core = analyze_core(&img, &off);
        assert!(marker.is_none());
        assert_eq!(a.status, core.status);
        assert_eq!(a.best.as_ref().map(|b| (b.text.clone(), b.date.clone(), b.stamp)), core.best.as_ref().map(|b| (b.text.clone(), b.date.clone(), b.stamp)));
        assert_eq!(a.candidates.len(), core.candidates.len());
        assert_eq!(a.windows, core.windows);
        let rect = Rect::new(400, 300, 150, 40);
        let (m, marker) = read_marked_ex(&img, rect, None, &off);
        let base = read_marked_core(&img, rect, None, &off);
        assert!(marker.is_none());
        assert_eq!(m.as_ref().map(|r| (r.text.clone(), r.date.clone(), r.stamp)), base.as_ref().map(|r| (r.text.clone(), r.date.clone(), r.stamp)));
    }

    #[test]
    fn with_the_option_on_a_picture_with_nothing_to_enhance_is_left_alone() {
        let img = blank();
        let on = EngineOptions { enhance: EnhanceMode::Fallback, ..Default::default() };
        let off = EngineOptions::default();
        let (a, marker) = analyze_image_ex(&img, &on);
        let core = analyze_core(&img, &off);
        assert!(marker.is_none());
        assert_eq!(a.status, core.status);
        assert!(a.status != Status::Ok);
        assert_eq!(a.candidates.len(), core.candidates.len());
        let (m, marker) = read_marked_ex(&img, Rect::new(400, 300, 150, 40), None, &on);
        assert!(marker.is_none());
        assert!(m.map_or(true, |r| r.date.is_none()));
    }
}
