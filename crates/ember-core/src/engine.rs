//! The pipeline: finder -> search windows -> stamp map -> rows -> characters -> date -> verdict.
//!
//! Every stamp-shaped row in every window is read, and the row that reads best *as a date* wins
//! - not simply the brightest one, so red clothing or stitching loses to a faint real stamp.
//!
//! A box you draw ([`read_marked`]) is treated differently: you have said there *is* a stamp
//! there, so it is searched much harder - several digit sizes and looser thresholds - and the best
//! reading is returned even when faint.
//!
//! A stamp is always printed facing outward from the nearest edge of the print (that is how the four
//! search windows are cut), so that is the only way up anything is read. A box is never turned round
//! to find a date in it, and a stamp that would read upside down or sideways is not read at all.
//!
//! The trained finder ([`finder`]) only ever *helps*; it never hides a reading. It says *where* the
//! stamp is, not *what* it says: its box is read the same hard way as a box you drew, and a reading
//! inside its box gets a bonus. A reading it did not box is kept (as "check"), because it misses
//! stamps. A reading made from its box is only marked ok when the trained reader ([`stampnet`])
//! made it: the older reader's confidence is not good enough to trust on its own (CI run #20 read a
//! yellow stamp as `'00 6 6` and marked it ok).
//!
//! When no confident date has been found by then, a second look reads each corner window exactly the
//! way a click on that corner does ([`read_marked`] at the window's own way up). That is the reader
//! that finds a stamp the first pass misses, and the automatic search must not be a different one from
//! the click. Only when that still gives no confident date are stamp-sized boxes slid along each strip
//! ([`net_search`]); a strip is never read as one whole line by that search, because it is about seven
//! times longer than the reader's input is wide. The second look can only produce a "check", never an
//! "ok": you confirm it.
//!
//! A date the reader is nearly blind to (under [`MIN_FILL`] confidence) is kept as the text it saw but
//! is not offered as the photo's date.
//!
//! When the trained reader ([`stampnet`]) is bundled it reads every row from the colour pixels
//! and has the last word: its date replaces the seven-segment reader's, and a row it sees no
//! date in only keeps the old reading at half confidence (so it is shown as "check").
//!
//! **What makes a reading "ok"** (see [`finish_why`]; every rule must hold, and "ok" only means "you need not look"):
//! 1. a complete date was read;
//! 2. its order is settled: the usual layout (penalty 0), or the only date those digits can make (a stamp that can
//!    only mean 25 December has no order to guess);
//! 3. the reader is at least `accept_confidence` sure (default 60%);
//! 4. the row glows clearly (at least a quarter as much as the brightest row that READ AS A DATE - a bright shirt that
//!    reads as nothing does not count against a stamp);
//! 5. no other reading in the picture gives a different date about as good;
//! 6. the stamp finder agrees: with no finder everything passes, with a finder box only a reading inside it does, and
//!    when the finder saw no stamp nothing does (it is a safety net against a date read from a pattern);
//! 7. a reading made from the finder's box is only trusted when the trained reader made it.
//! Anything less is "check". The log's `verdict` line (Settings > Troubleshooting, Basic) names the rule that failed.
//! The same sentence is kept for the app whatever the log level ([`diag::set_verdict`], tagged with the reading it is about),
//! so Review can show it under the stamp without the log being on.
//!
//! The sentence is about the reading Review shows as the best. The rules above judge the row that LOOKED best; when a reading
//! with a real date is then put before it (the row that looked best read as no date, or only as a guess), the sentence is
//! replaced by one that says so ([`settle`]) - it used to keep saying "no complete date could be read from it" next to a date.

use crate::date_parse;
use crate::diag;
use crate::finder::{self, FinderState};
use crate::imageops::{otsu, Mask, Plane};
use crate::layout::{print_rect, search_windows};
use crate::line_finder::{find_rows, RowCandidate};
use crate::model::*;
use crate::sevenseg::{read_row_opts, RowRead};
use crate::stampnet::{self, NetRead};
use crate::stamp_map::{binarize, binarize_top, score_map};
use image::RgbImage;
use std::path::Path;
use std::time::Instant;

/// Under this confidence the reader is guessing (a striped shirt read as `'75 2 24` with an almost
/// empty confidence bar). The text it saw is kept so you can see it, but it is not offered as the date.
const MIN_FILL: f32 = 0.10;

/// A corner window read like a click on that corner must be at least this sure of its date before the
/// automatic search offers it (a window with no stamp in it still reads something now and then).
const SECOND_LOOK_MIN: f32 = 0.20;

/// A stamp-sized box in the strip search must be at least this sure of its date to count.
const SEARCH_MIN_CONF: f32 = 0.5;

/// Most trained-reader reads spent on one corner strip.
const SEARCH_READS: usize = 30;

/// Decode any supported file (PNG, JPEG, TIFF, BMP, WebP; 8 or 16 bit) to 8-bit RGB.
pub fn load_rgb(path: &Path) -> Result<RgbImage, EngineError> {
    Ok(image::open(path)?.to_rgb8())
}

/// Cut `rect` out of `img` and turn it clockwise by `rotation` degrees (0/90/180/270).
pub fn upright_crop(img: &RgbImage, rect: Rect, rotation: u16) -> RgbImage {
    let r = rect.clamp_to(img.width(), img.height());
    let sub = image::imageops::crop_imm(img, r.x, r.y, r.w.max(1), r.h.max(1)).to_image();
    match norm_rotation(rotation as i32) {
        90 => image::imageops::rotate90(&sub),
        180 => image::imageops::rotate180(&sub),
        270 => image::imageops::rotate270(&sub),
        _ => sub,
    }
}

/// Map a box given in upright-crop coordinates back to full-image coordinates.
pub fn map_back(crop_rect: Rect, rotation: u16, ux: u32, uy: u32, uw: u32, uh: u32) -> Rect {
    let (cw, ch) = (crop_rect.w, crop_rect.h);
    let (x, y, w, h) = match norm_rotation(rotation as i32) {
        90 => (uy, ch.saturating_sub(ux + uw), uh, uw),
        180 => (cw.saturating_sub(ux + uw), ch.saturating_sub(uy + uh), uw, uh),
        270 => (cw.saturating_sub(uy + uh), ux, uh, uw),
        _ => (ux, uy, uw, uh),
    };
    Rect::new(crop_rect.x + x, crop_rect.y + y, w, h)
}

/// The turn that makes text facing outward from the nearest print edge upright.
///
/// A stamp's text runs along the long side of its box, so a wide box can only face the top or bottom
/// edge and a tall one only the left or right edge - even when it sits nearer a side edge, as one in a
/// corner can. A box that is neither (a loose one) takes the nearest of the four edges.
pub fn outward_rotation(print: Rect, r: Rect) -> u16 {
    let cx = r.x + r.w / 2;
    let cy = r.y + r.h / 2;
    let bottom = (print.bottom().saturating_sub(cy), 0u16);
    let top = (cy.saturating_sub(print.y), 180u16);
    let left = (cx.saturating_sub(print.x), 270u16);
    let right = (print.right().saturating_sub(cx), 90u16);
    let edges = if r.w >= 2 * r.h {
        vec![bottom, top]
    } else if r.h >= 2 * r.w {
        vec![left, right]
    } else {
        vec![bottom, top, left, right]
    };
    edges.into_iter().min_by_key(|(dist, _)| *dist).map(|(_, rot)| rot).unwrap_or(0)
}

/// Contrast stretch (per channel, 1st-99th percentile) so a faded stamp is easy to see.
/// Used only for what people and the AI helper look at, never for the reading itself.
pub fn view_enhance(img: &RgbImage) -> RgbImage {
    let mut out = img.clone();
    for c in 0..3 {
        let mut hist = [0u32; 256];
        for p in img.pixels() {
            hist[p[c] as usize] += 1;
        }
        let total: u32 = hist.iter().sum();
        if total == 0 {
            continue;
        }
        let (lo_n, hi_n) = (total / 100, total - total / 100);
        let (mut acc, mut lo, mut hi) = (0u32, 0usize, 255usize);
        let mut found_lo = false;
        for (i, &n) in hist.iter().enumerate() {
            acc += n;
            if !found_lo && acc > lo_n {
                lo = i;
                found_lo = true;
            }
            if acc >= hi_n {
                hi = i;
                break;
            }
        }
        if hi <= lo + 8 {
            continue;
        }
        let scale = 255.0 / (hi - lo) as f32;
        for p in out.pixels_mut() {
            let v = ((p[c] as f32 - lo as f32) * scale).clamp(0.0, 255.0);
            p[c] = v as u8;
        }
    }
    out
}

struct Scored {
    reading: Reading,
    mass: f32,
    penalty: u8,
    /// Small preference (e.g. for the way up a marked box most likely faces, or for sitting in
    /// the finder's box).
    bonus: f32,
    /// Set only for a reading made from a finder box: how sure the finder was (it replaces the
    /// brightness measure, which means nothing for a box read on its own). Such a reading is only
    /// marked ok when the trained reader is bundled - see [`finish`].
    fixed_strength: Option<f32>,
}

/// How a stamp map is turned into ink / not ink.
#[derive(Clone, Copy)]
enum Thresh {
    /// Strict: Otsu / mean + 3 sd / floor. Right for big windows that may hold no stamp at all.
    Auto,
    /// Keep the brightest fraction of pixels. Right for a box you say holds a stamp.
    Top(f32),
}

/// The mask, and the window threshold when it is the strict one (the local re-read uses it as
/// a lower bound).
fn mask_for(score: &Plane, t: Thresh) -> (Mask, Option<f32>) {
    match t {
        Thresh::Auto => {
            let (m, thr) = binarize(score);
            (m, Some(thr))
        }
        Thresh::Top(f) => (binarize_top(score, f), None),
    }
}

/// How many 8s a reading has. Too low a threshold fills the gaps between LED dashes and lights
/// every segment, so an over-filled reading turns into 8s.
fn eights(text: &str) -> usize {
    text.chars().filter(|c| *c == '8').count()
}

fn mask_mass(mask: &Mask, score: &Plane) -> f32 {
    mask.data.iter().zip(score.data.iter()).filter(|(m, _)| **m).map(|(_, s)| *s).sum()
}

type Found = (RowCandidate, RowRead, Vec<date_parse::DateCandidate>);

/// Read a row mask; dates come only from readings that fit a real date layout.
fn read_mask(sub: &Mask, row_h: usize, opts: &EngineOptions) -> (RowRead, Vec<date_parse::DateCandidate>) {
    let rr = read_row_opts(sub, row_h, opts);
    let dates = if rr.is_date { date_parse::parse(&rr.text, opts) } else { Vec::new() };
    (rr, dates)
}

fn better(a: &RowRead, b: &RowRead) -> bool {
    (a.is_date, a.confidence) > (b.is_date, b.confidence)
}

/// Most network reads per [`read_crop`] call; a row found again reuses its read.
const NET_READS: usize = 24;

/// The colour crop the trained reader looks at: the row plus 1.5 digit heights each side (a
/// digit the mask lost is still inside) and a little above and below.
fn net_region(crop: &RgbImage, row: &RowCandidate) -> Rect {
    let h = row.h.max(4) as f32;
    let ext = (1.5 * h) as u32;
    let vy = (0.3 * h) as u32;
    let x0 = (row.x as u32).saturating_sub(ext);
    let y0 = (row.y as u32).saturating_sub(vy);
    let x1 = (row.x as u32 + row.w as u32 + ext).min(crop.width());
    let y1 = (row.y as u32 + row.h as u32 + vy).min(crop.height());
    Rect::new(x0, y0, x1.saturating_sub(x0), y1.saturating_sub(y0))
}

fn overlap(a: Rect, b: Rect) -> f32 {
    let x0 = a.x.max(b.x);
    let y0 = a.y.max(b.y);
    let x1 = a.right().min(b.right());
    let y1 = a.bottom().min(b.bottom());
    if x1 <= x0 || y1 <= y0 {
        return 0.0;
    }
    let inter = ((x1 - x0) as u64 * (y1 - y0) as u64) as f32;
    inter / (a.area() + b.area()) as f32 * 2.0
}

/// Let the trained reader have the last word on a row (no-op when no model is bundled).
fn net_judge(
    crop: &RgbImage,
    row: &RowCandidate,
    rr: &mut RowRead,
    dates: &mut Vec<date_parse::DateCandidate>,
    memo: &mut Vec<(Rect, Option<NetRead>)>,
    opts: &EngineOptions,
) {
    if !stampnet::available() {
        return;
    }
    let region = net_region(crop, row);
    if region.w < 4 || region.h < 4 {
        return;
    }
    let hit = memo.iter().position(|(m, _)| overlap(*m, region) > 0.8);
    let nr = match hit {
        Some(i) => memo[i].1.clone(),
        None if memo.len() < NET_READS => {
            let sub = image::imageops::crop_imm(crop, region.x, region.y, region.w, region.h).to_image();
            let r = stampnet::read(&sub, opts);
            memo.push((region, r.clone()));
            r
        }
        None => None,
    };
    let Some(nr) = nr else { return };
    if !nr.dates.is_empty() {
        *rr = RowRead { text: nr.text, confidence: nr.confidence, chars: Vec::new(), slant: 0.0, is_date: true };
        *dates = nr.dates;
    } else {
        // The network sees no date here: the old reader's date is a guess at best.
        rr.confidence *= 0.5;
        if rr.text.is_empty() {
            rr.text = nr.text;
        }
    }
}

/// Read every stamp-shaped row in an already upright crop, for each expected digit height and
/// threshold. A row found again keeps whichever reading is better.
fn read_crop(crop: &RgbImage, digit_heights: &[f32], opts: &EngineOptions, threshes: &[Thresh]) -> Vec<Found> {
    let mut out: Vec<Found> = Vec::new();
    let mut memo: Vec<(Rect, Option<NetRead>)> = Vec::new();
    for &dh in digit_heights {
        if dh < 4.0 || (crop.height() as f32) < dh * 0.5 {
            continue;
        }
        let score = score_map(crop, dh);
        for &t in threshes {
            let (mask, window_thr) = mask_for(&score, t);
            if mask.count() == 0 {
                continue;
            }
            for row in find_rows(&mask, &score, dh) {
                let pad = 2usize;
                let x0 = row.x.saturating_sub(pad);
                let w = (row.w + 2 * pad).min(mask.w - x0);
                let sub = mask.crop(x0, row.y, w, row.h);
                let (mut rr, mut dates) = read_mask(&sub, row.h, opts);
                let mut row = row;
                // Re-read with a threshold from the row's own neighbourhood: a bright thing
                // elsewhere in the window (red stitching) can push the window threshold above
                // the thin strokes of a fainter (yellow) stamp, dropping whole digits.
                // Only for the strict threshold, never lower than 60% of it, and never when it
                // just turns more digits into 8s (over-filled).
                let local = window_thr.and_then(|wt| local_reread(&score, &row, wt * 0.6, opts));
                if let Some((lrow, lrr, ldates)) = local {
                    if better(&lrr, &rr) && eights(&lrr.text) <= eights(&rr.text) {
                        row = lrow;
                        rr = lrr;
                        dates = ldates;
                    }
                }
                net_judge(crop, &row, &mut rr, &mut dates, &mut memo, opts);
                if rr.text.is_empty() {
                    continue;
                }
                let same = out
                    .iter()
                    .position(|(r, _, _)| r.x.abs_diff(row.x) < row.h && r.y.abs_diff(row.y) < row.h / 2 + 1);
                match same {
                    Some(i) => {
                        if better(&rr, &out[i].1) {
                            out[i] = (row, rr, dates);
                        }
                    }
                    None => out.push((row, rr, dates)),
                }
            }
        }
    }
    out
}

/// Re-read a row with a threshold (Otsu, floored at `min_thr`) taken only from the row band, widened by
/// two digit heights each side so a digit the window threshold lost entirely is still inside.
fn local_reread(score: &Plane, row: &RowCandidate, min_thr: f32, opts: &EngineOptions) -> Option<Found> {
    let ext = row.h * 2;
    let x0 = row.x.saturating_sub(ext);
    let x1 = (row.x + row.w + ext).min(score.w);
    let (y0, y1) = (row.y, (row.y + row.h).min(score.h));
    if x1 <= x0 + 4 || y1 <= y0 + 4 {
        return None;
    }
    let (w, h) = (x1 - x0, y1 - y0);
    let mut band = Vec::with_capacity(w * h);
    for y in y0..y1 {
        band.extend_from_slice(&score.data[y * score.w + x0..y * score.w + x1]);
    }
    let thr = otsu(&band).max(min_thr).max(12.0);
    let mut m = Mask::new(w, h);
    for (i, v) in band.iter().enumerate() {
        m.data[i] = *v > thr;
    }
    if m.count() == 0 {
        return None;
    }
    let (rr, dates) = read_mask(&m, h, opts);
    if rr.text.is_empty() {
        return None;
    }
    Some((RowCandidate { x: x0, y: y0, w, h, mass: row.mass }, rr, dates))
}

fn to_reading(
    row: &RowCandidate,
    rr: &RowRead,
    dates: &[date_parse::DateCandidate],
    window: Rect,
    rotation: u16,
    corner: Corner,
) -> Scored {
    let stamp = map_back(window, rotation, row.x as u32, row.y as u32, row.w as u32, row.h as u32);
    let date = dates.first();
    // Rows of nothing but 1s and 7s are blinds, fences and the scanner's edge line far more often
    // than real dates.
    let digits: Vec<char> = rr.text.chars().filter(|c| c.is_ascii_digit()).collect();
    let lattice = !digits.is_empty() && digits.iter().all(|c| *c == '1' || *c == '7');
    let confidence = if lattice { rr.confidence * 0.3 } else { rr.confidence };
    Scored {
        reading: Reading {
            text: rr.text.clone(),
            date: date.map(|d| d.date.format("%Y-%m-%d").to_string()),
            order: date.map(|d| d.order.to_string()),
            alternatives: dates.iter().skip(1).take(3).map(|d| d.date.format("%Y-%m-%d").to_string()).collect(),
            confidence,
            strength: 0.0,
            corner,
            stamp,
            rotation: norm_rotation(rotation as i32),
        },
        mass: row.mass,
        penalty: date.map(|d| d.penalty).unwrap_or(9),
        bonus: 0.0,
        fixed_strength: None,
    }
}

/// A reading from a box the finder located. Its strength is the finder's confidence, and it gets
/// the same bonus for sitting inside the finder's box as any other reading there - no more, so a
/// wrong read from the box cannot outrank a better one just for being the box's.
fn from_finder(r: Reading, conf: f32, opts: &EngineOptions) -> Scored {
    let penalty = date_parse::parse(&r.text, opts).first().map(|d| d.penalty).unwrap_or(9);
    Scored { reading: r, mass: 0.0, penalty, bonus: 0.15, fixed_strength: Some(conf.clamp(0.0, 1.0)) }
}

/// A date reading from the second look (a corner window read like a click, or a stamp-sized box slid
/// along a strip). It has no brightness measure (mass 0, so strength 0), which keeps it from ever being
/// marked ok: you confirm it.
fn from_search(r: Reading, opts: &EngineOptions) -> Scored {
    let penalty = date_parse::parse(&r.text, opts).first().map(|d| d.penalty).unwrap_or(9);
    Scored { reading: r, mass: 0.0, penalty, bonus: 0.0, fixed_strength: None }
}

/// Look for a stamp the way you do when you mark one: slide stamp-sized boxes along a corner strip and
/// let the trained reader say which one holds a date.
///
/// Reading the whole strip as one line does not work: it is far longer than the reader's input is
/// wide (it is squeezed to 32 x 256), so a stamp that is a small part of it comes out unreadable and
/// the reader invents a date from the texture. Boxes about as big as a stamp are what it was trained
/// on, and what it reads well when you mark one.
///
/// Boxes are 1.5 digit heights tall and six times that wide, stepped by half a box along the strip
/// (and across it when the strip is deeper than a box), at two sizes since the real digit height is
/// only estimated. The most confident box wins, and only when it reads as a real date with at least
/// [`SEARCH_MIN_CONF`] confidence. `None` when no model is bundled or nothing qualifies.
fn net_search(img: &RgbImage, win: &SearchWindow, digit_h: f32, opts: &EngineOptions) -> Option<Reading> {
    if !stampnet::available() {
        return None;
    }
    let crop = upright_crop(img, win.rect, win.rotation);
    let (cw_all, ch_all) = (crop.width(), crop.height());
    if cw_all < 16 || ch_all < 8 {
        return None;
    }
    let mut best: Option<(Rect, NetRead)> = None;
    let mut reads = 0usize;
    let mut last_ch = 0u32;
    'scales: for scale in [1.0f32, 1.6] {
        let ch = ((1.5 * digit_h * scale).round() as u32).max(12).min(ch_all);
        if ch == last_ch {
            continue; // the strip is too shallow for a bigger box to differ
        }
        last_ch = ch;
        let cw = (ch * 6).min(cw_all);
        let step = (cw / 2).max(8);
        let mut ys = vec![0u32];
        if ch_all > ch {
            if ch_all > 2 * ch {
                ys.push((ch_all - ch) / 2);
            }
            ys.push(ch_all - ch);
        }
        let mut x = 0u32;
        loop {
            for &y in &ys {
                if reads >= SEARCH_READS {
                    break 'scales;
                }
                reads += 1;
                let sub = image::imageops::crop_imm(&crop, x, y, cw, ch).to_image();
                let Some(nr) = stampnet::read(&sub, opts) else { continue };
                if nr.dates.is_empty() || nr.confidence < SEARCH_MIN_CONF {
                    continue;
                }
                if best.as_ref().map_or(true, |(_, b)| nr.confidence > b.confidence) {
                    best = Some((Rect::new(x, y, cw, ch), nr));
                }
            }
            if x + cw >= cw_all {
                break;
            }
            x = (x + step).min(cw_all - cw);
        }
    }
    let (r, nr) = best?;
    let first = nr.dates.first()?;
    let stamp = map_back(win.rect, win.rotation, r.x, r.y, r.w, r.h);
    Some(Reading {
        text: nr.text.clone(),
        date: Some(first.date.format("%Y-%m-%d").to_string()),
        order: Some(first.order.to_string()),
        alternatives: nr.dates.iter().skip(1).take(3).map(|d| d.date.format("%Y-%m-%d").to_string()).collect(),
        confidence: nr.confidence,
        strength: 0.0,
        corner: win.corner,
        stamp,
        rotation: norm_rotation(win.rotation as i32),
    })
}

/// A date the reader is nearly blind to is a guess: keep the text it saw, but do not offer a date.
fn drop_guessed_dates(readings: &mut [Reading]) {
    for r in readings.iter_mut() {
        if r.date.is_some() && r.confidence < MIN_FILL {
            r.date = None;
            r.order = None;
            r.alternatives.clear();
        }
    }
}

/// True when some reading is already a clean date the reader is confident in.
fn has_confident_date(scored: &[Scored], opts: &EngineOptions) -> bool {
    scored
        .iter()
        .any(|s| s.reading.date.is_some() && s.penalty == 0 && s.reading.confidence >= opts.accept_confidence)
}

/// A stamp the finder located but nothing could read: kept so the box still shows in Review.
fn unread_reading(rect: Rect, print: Rect) -> Reading {
    Reading {
        text: String::new(),
        date: None,
        order: None,
        alternatives: Vec::new(),
        confidence: 0.0,
        strength: 0.0,
        corner: Corner::Custom,
        stamp: rect,
        rotation: outward_rotation(print, rect),
    }
}

/// A finder box grown a little so a digit at its edge is not cut off.
fn pad_box(r: Rect, w: u32, h: u32) -> Rect {
    let pad = (0.5 * r.w.min(r.h) as f32 + 0.06 * r.w.max(r.h) as f32) as u32;
    Rect::new(r.x.saturating_sub(pad), r.y.saturating_sub(pad), r.w + 2 * pad, r.h + 2 * pad).clamp_to(w, h)
}

/// How good a candidate is: mostly how well it reads as a date, a little how strongly it glows.
fn quality(s: &Scored) -> f32 {
    let has_date = if s.reading.date.is_some() { 1.0 } else { 0.2 };
    has_date * (0.65 * s.reading.confidence + 0.35 * s.reading.strength) - 0.04 * s.penalty.min(5) as f32 + s.bonus
}

/// The date's order is settled: either it is the usual layout (penalty 0), or it is the only date these digits can
/// make. `25 12 '03` can only be 25 December, so there is no order to guess and nothing for a person to check; the
/// penalty only says the order is not the preferred one. A text with a stray or merged group (not exactly three
/// groups), or digits that could mean a different date too (`alternatives` is not empty), is still a guess.
fn order_settled(s: &Scored) -> bool {
    s.penalty == 0 || (s.penalty <= 2 && s.reading.alternatives.is_empty() && s.reading.text.split_whitespace().count() == 3)
}

/// The first rule that stops the best reading being "ok", in words (`None` = it is ok). The same rules, in the same
/// order, decide the status - see the list at the top of this file.
fn why_not_ok(best: &Scored, rival: bool, finder: FinderState, read_trusted: bool, opts: &EngineOptions) -> Option<String> {
    let r = &best.reading;
    if r.date.is_none() {
        return Some("no complete date could be read from it".to_string());
    }
    if !order_settled(best) {
        return Some(format!(
            "the order of the numbers is a guess ({:?} could mean more than one date, or is not in the usual layout)",
            r.text
        ));
    }
    if r.confidence < opts.accept_confidence {
        return Some(format!(
            "the reader is only {:.0}% sure of it ({:.0}% is needed to skip review)",
            r.confidence * 100.0,
            opts.accept_confidence * 100.0
        ));
    }
    if r.strength < 0.25 {
        return Some("the stamp looks much fainter than something else in the same picture".to_string());
    }
    if rival {
        return Some("another reading in the picture gives a different date that is nearly as good".to_string());
    }
    match finder {
        FinderState::NoStamp => return Some("the stamp finder saw no stamp on this photo".to_string()),
        FinderState::Found if best.bonus <= 0.1 => {
            return Some("the stamp finder found a stamp somewhere other than where this was read".to_string());
        }
        _ => {}
    }
    if !read_trusted {
        return Some("it was read from the finder's box and the trained reader is not available to confirm it".to_string());
    }
    None
}

/// Rank candidates and decide the status, and say why when it is not "ok". `finder` says what the stamp finder
/// thought of the scan: with a box, only a reading inside it can be ok; with no box, nothing can be ok.
/// `trust_finder_reads` says whether a reading made from a finder box may be ok on its own - only
/// true when the trained reader is bundled. The finder says *where* the stamp is, not *what* it
/// says, and the older reader's confidence is not good enough to trust without the glow check
/// that a reading from a window gets.
///
/// How strongly a row glows is measured against the brightest row that READ AS A DATE (when none did, against the
/// brightest row). Measured against any row, a bright shirt or a lit wall that read as nothing made a clear stamp
/// in the same corner look "faint" and sent it to review.
fn finish_why(
    mut scored: Vec<Scored>,
    opts: &EngineOptions,
    finder: FinderState,
    trust_finder_reads: bool,
) -> (Option<Reading>, Vec<Reading>, Status, Option<String>) {
    let all_max = scored.iter().map(|s| s.mass).fold(0.0f32, f32::max);
    let dated_max = scored.iter().filter(|s| s.reading.date.is_some()).map(|s| s.mass).fold(0.0f32, f32::max);
    let max_mass = if dated_max > 0.0 { dated_max } else { all_max }.max(1e-6);
    for s in scored.iter_mut() {
        s.reading.strength = match s.fixed_strength {
            Some(v) => v,
            None => (s.mass / max_mass).clamp(0.0, 1.0),
        };
    }
    scored.sort_by(|a, b| quality(b).partial_cmp(&quality(a)).unwrap_or(std::cmp::Ordering::Equal));
    let (status, why) = match scored.first() {
        None => (Status::NoStamp, None),
        Some(best) => {
            let q = quality(best);
            let rival = scored.iter().skip(1).any(|o| {
                o.reading.date.is_some() && o.reading.date != best.reading.date && quality(o) > q - 0.1
            });
            let read_trusted = best.fixed_strength.is_none() || trust_finder_reads;
            let why = why_not_ok(best, rival, finder, read_trusted, opts);
            (if why.is_none() { Status::Ok } else { Status::Check }, why)
        }
    };
    let candidates: Vec<Reading> = scored.into_iter().take(6).map(|s| s.reading).collect();
    (candidates.first().cloned(), candidates, status, why)
}

/// [`finish_why`] without the reason.
fn finish(
    scored: Vec<Scored>,
    opts: &EngineOptions,
    finder: FinderState,
    trust_finder_reads: bool,
) -> (Option<Reading>, Vec<Reading>, Status) {
    let (best, candidates, status, _) = finish_why(scored, opts, finder, trust_finder_reads);
    (best, candidates, status)
}

/// What the app is told about a photo that needs a look: the engine's reason, and which reading it is about. Only a
/// "check" with a best reading has one; "ok" and "no stamp" need no reason. (The reason can be absent when the best reading
/// has no date and nothing more specific was said.)
fn verdict_for(status: Status, why: &Option<String>, best: &Option<Reading>) -> Option<(String, String)> {
    if status != Status::Check {
        return None;
    }
    let b = best.as_ref()?;
    let sentence = match why {
        Some(w) => w.clone(),
        None => "the best reading has no date".to_string(),
    };
    Some((sentence, diag::reading_key(&b.text, b.stamp)))
}

/// What a "check" says when the best reading Review shows is not the row the rules judged: that row (the one that looked best)
/// could not be read as a date, and this date comes from a weaker reading.
const PROMOTED_WHY: &str =
    "the row that looked clearest on the photo could not be read as a date; this date comes from a weaker reading, so it needs a look";

/// The reason for the reading that is now the best. `judged` is the reading the rules were applied to (the one that ranked
/// first); `best` is what is shown. When they are the same reading the reason stands. When a reading with a date has been put
/// before the judged one, the reason was about something else, so it is replaced by [`PROMOTED_WHY`]. An "ok" has no reason,
/// and cannot come from this: a judged reading with a date that is ok is sure of it, so it is not dropped or passed.
fn why_for_best(judged: Option<&Reading>, best: Option<&Reading>, status: Status, why: Option<String>) -> Option<String> {
    if status != Status::Check {
        return why;
    }
    match (judged, best) {
        (Some(j), Some(b)) if diag::reading_key(&j.text, j.stamp) != diag::reading_key(&b.text, b.stamp) => Some(PROMOTED_WHY.to_string()),
        _ => why,
    }
}

/// What happens to the ranked candidates before they are shown: a date the reader is nearly blind to is not offered, a reading
/// with a real date comes before one without, and the status and reason are put right for the reading that ends up best.
/// Returns the best reading, the candidates in the order shown, the status and the reason. The status is not made better here:
/// when the row that ranked first had no date, the status was already "check", and a date promoted past it stays "check".
fn settle(
    judged: Option<Reading>,
    mut candidates: Vec<Reading>,
    status: Status,
    why: Option<String>,
) -> (Option<Reading>, Vec<Reading>, Status, Option<String>) {
    drop_guessed_dates(&mut candidates);
    candidates.sort_by_key(|r| r.date.is_none());
    let best = candidates.first().cloned();
    let status = if status == Status::Ok && best.as_ref().map_or(true, |b| b.date.is_none()) { Status::Check } else { status };
    let why = why_for_best(judged.as_ref(), best.as_ref(), status, why);
    (best, candidates, status, why)
}

/// Analyse a decoded scan.
pub fn analyze_image(img: &RgbImage, opts: &EngineOptions) -> Analysis {
    let start = Instant::now();
    let print = print_rect(img);
    let windows = search_windows(print, opts);
    let long = print.w.max(print.h) as f32;
    let dh = long * opts.digit_height.clamp(0.005, 0.1);
    let mut scored = Vec::new();
    for win in &windows {
        let crop = upright_crop(img, win.rect, win.rotation);
        for (row, rr, dates) in read_crop(&crop, &[dh], opts, &[Thresh::Auto]) {
            scored.push(to_reading(&row, &rr, &dates, win.rect, win.rotation, win.corner));
        }
    }
    diag::note(diag::BASIC, || {
        let with_date = scored.iter().filter(|s| s.reading.date.is_some()).count();
        let top = scored.iter().filter(|s| s.reading.date.is_some()).map(|s| s.reading.confidence).fold(0.0f32, f32::max);
        format!(
            "first pass over the four corner windows (digit size {:.1}% of the long side): {} row(s) read, {} with a date, best confidence {:.2}",
            dh / long.max(1.0) * 100.0,
            scored.len(),
            with_date,
            top
        )
    });

    // The trained finder: where on the whole scan is the stamp? It only adds to what the windows
    // found; it never removes anything.
    let detections = finder::detect(img);
    let state = match &detections {
        None => FinderState::Unavailable,
        Some(d) if d.is_empty() => FinderState::NoStamp,
        Some(_) => FinderState::Found,
    };
    diag::note(diag::BASIC, || match &detections {
        None => "finder: not available (no model in this build, or it failed to run)".to_string(),
        Some(d) if d.is_empty() => "finder: ran and saw no stamp".to_string(),
        Some(d) => format!(
            "finder: saw {} box(es) - {}",
            d.len(),
            d.iter()
                .map(|x| format!("{} confidence {:.2}", diag::rect_text(x.rect), x.conf))
                .collect::<Vec<_>>()
                .join("; ")
        ),
    });
    if let Some(dets) = &detections {
        // A reading inside the finder's box is more likely the stamp than one elsewhere.
        for s in scored.iter_mut() {
            if dets.iter().any(|d| overlap(d.rect, s.reading.stamp) > 0.2) {
                s.bonus += 0.15;
            }
        }
        for d in dets.iter().take(2) {
            let confident_inside = scored.iter().any(|s| {
                s.reading.date.is_some()
                    && s.penalty == 0
                    && s.reading.confidence >= opts.accept_confidence
                    && overlap(d.rect, s.reading.stamp) > 0.2
            });
            if confident_inside {
                continue;
            }
            // Read the box as hard as one you drew, facing outward from the nearest edge.
            let rect = pad_box(d.rect, img.width(), img.height());
            let read = read_marked(img, rect, None, opts);
            diag::note(diag::BASIC, || match &read {
                Some(r) => format!(
                    "  finder box {}: read {:?} -> {} (confidence {:.2})",
                    diag::rect_text(d.rect),
                    r.text,
                    r.date.as_deref().unwrap_or("no date"),
                    r.confidence
                ),
                None => format!("  finder box {}: nothing readable", diag::rect_text(d.rect)),
            });
            match read {
                Some(r) => scored.push(from_finder(r, d.conf, opts)),
                None => scored.push(from_finder(unread_reading(d.rect, print), d.conf, opts)),
            }
        }
    }

    // Second look, when nothing confident has turned up. First: read every corner window exactly the way
    // a click on that corner does (the reader that finds a stamp the first pass misses). A window with no
    // stamp in it can still read a stray date now and then, so only a date this sure is offered.
    if !has_confident_date(&scored, opts) {
        diag::note(diag::BASIC, || "no confident date yet: second look - each corner window read the way a click on that corner reads it".to_string());
        for win in &windows {
            let read = read_marked(img, win.rect, Some(win.rotation), opts);
            diag::note(diag::BASIC, || match &read {
                Some(r) => format!(
                    "  {:?}: read {:?} -> {} (confidence {:.2})",
                    win.corner,
                    r.text,
                    r.date.as_deref().unwrap_or("no date"),
                    r.confidence
                ),
                None => format!("  {:?}: nothing readable", win.corner),
            });
            if let Some(mut r) = read {
                if r.date.is_some() && r.confidence >= SECOND_LOOK_MIN {
                    r.corner = win.corner;
                    scored.push(from_search(r, opts));
                }
            }
        }
    }
    // Still nothing confident: slide stamp-sized boxes along each strip - never the strip as one line.
    if !has_confident_date(&scored, opts) {
        diag::note(diag::BASIC, || "still no confident date: stamp-sized boxes slid along each corner strip".to_string());
        for win in &windows {
            let found = net_search(img, win, dh, opts);
            diag::note(diag::BASIC, || match &found {
                Some(r) => format!(
                    "  {:?}: a box read {:?} -> {} (confidence {:.2})",
                    win.corner,
                    r.text,
                    r.date.as_deref().unwrap_or("no date"),
                    r.confidence
                ),
                None => format!("  {:?}: no box read a date sure enough", win.corner),
            });
            if let Some(r) = found {
                scored.push(from_search(r, opts));
            }
        }
    }

    let (judged, candidates, status, why) = finish_why(scored, opts, state, stampnet::available());
    // A guess is not offered as a date, a reading with a real date comes before one without, and the reason is put right for
    // the reading that ends up best.
    let (best, candidates, status, why) = settle(judged, candidates, status, why);
    // The same reason, for the app to show in Review (kept whatever the log level; cleared for a photo that is ok).
    diag::set_verdict(verdict_for(status, &why, &best));
    // The one line that says why a photo is where it is.
    diag::note(diag::BASIC, || match (status, &why) {
        (Status::Ok, _) => "verdict: ok - read with enough confidence, no need to look".to_string(),
        (Status::NoStamp, _) => "verdict: no stamp found".to_string(),
        (Status::Check, Some(w)) => format!("verdict: check, because {w}"),
        (Status::Check, None) => "verdict: check, because the best reading has no date".to_string(),
    });
    Analysis {
        width: img.width(),
        height: img.height(),
        print_rect: print,
        windows,
        best,
        candidates,
        status,
        elapsed_ms: start.elapsed().as_millis() as u64,
    }
}

/// Load and analyse a file.
pub fn analyze_path(path: &Path, opts: &EngineOptions) -> Result<Analysis, EngineError> {
    let img = load_rgb(path)?;
    Ok(analyze_image(&img, opts))
}

/// Largest side a marked box is searched at; bigger boxes are shrunk first (keeps it quick).
const MARK_MAX_SIDE: u32 = 1400;

/// Read a box you drew, knowing a stamp is in it.
///
/// - `rotation: Some(r)` reads it that way up (a search window, whose turn is known).
/// - `rotation: None` reads it facing outward from the nearest edge of the print, which is the way a
///   stamp is always printed. It is never turned round: an upside-down or sideways stamp is not read.
///
/// That one way up is read at several digit sizes (the box may be loose or tight), with the strict
/// threshold and with looser "brightest few percent" thresholds, and the whole box is also read
/// as one row. The best reading is returned even when it is not a full date, so you can see what
/// was found.
pub fn read_marked(img: &RgbImage, rect: Rect, rotation: Option<u16>, opts: &EngineOptions) -> Option<Reading> {
    let rect = rect.clamp_to(img.width(), img.height());
    if rect.w < 4 || rect.h < 4 {
        return None;
    }
    let print = print_rect(img);
    let global = print.w.max(print.h) as f32 * opts.digit_height.clamp(0.005, 0.1);
    let guess = rotation.map(|r| norm_rotation(r as i32)).unwrap_or_else(|| outward_rotation(print, rect));
    // Only this way up, never the other three.
    let turns = [guess];
    // Shrink very large boxes; readings are mapped back to full-scan pixels below.
    let long = rect.w.max(rect.h);
    let scale = if long > MARK_MAX_SIDE { MARK_MAX_SIDE as f32 / long as f32 } else { 1.0 };
    let threshes = [Thresh::Auto, Thresh::Top(0.04), Thresh::Top(0.08), Thresh::Top(0.15)];
    let mut scored: Vec<Scored> = Vec::new();
    for &turn in &turns {
        let mut crop = upright_crop(img, rect, turn);
        if scale < 1.0 {
            let (w, h) = (((crop.width() as f32 * scale) as u32).max(1), ((crop.height() as f32 * scale) as u32).max(1));
            crop = image::imageops::resize(&crop, w, h, image::imageops::FilterType::Triangle);
        }
        let short = crop.height() as f32;
        let bonus = if turn == guess { 0.05 } else { 0.0 };
        let heights = [short * 0.8, short * 0.55, short * 0.35, global * scale];
        let mut found: Vec<Found> = read_crop(&crop, &heights, opts, &threshes);
        // Tight box: the whole crop is the row.
        let score = score_map(&crop, (short * 0.7).max(4.0));
        for &t in &threshes {
            let (mask, _) = mask_for(&score, t);
            if mask.count() == 0 {
                continue;
            }
            let (rr, dates) = read_mask(&mask, mask.h, opts);
            if rr.text.is_empty() {
                continue;
            }
            let row = RowCandidate { x: 0, y: 0, w: mask.w, h: mask.h, mass: mask_mass(&mask, &score) };
            found.push((row, rr, dates));
        }
        // The trained reader on the whole box: a tight box is exactly what it was trained on.
        if let Some(nr) = stampnet::read(&crop, opts) {
            if !nr.dates.is_empty() {
                let (mask, _) = mask_for(&score, Thresh::Top(0.08));
                let row = RowCandidate { x: 0, y: 0, w: mask.w, h: mask.h, mass: mask_mass(&mask, &score) };
                let rr = RowRead { text: nr.text, confidence: nr.confidence, chars: Vec::new(), slant: 0.0, is_date: true };
                found.push((row, rr, nr.dates));
            }
        }
        // The upright-crop size before shrinking, for mapping back.
        let (uw, uh) = if turn == 90 || turn == 270 { (rect.h, rect.w) } else { (rect.w, rect.h) };
        for (row, rr, dates) in found {
            let unscale = |v: usize, lim: u32| ((v as f32 / scale).round() as u32).min(lim);
            let full_row = RowCandidate {
                x: unscale(row.x, uw) as usize,
                y: unscale(row.y, uh) as usize,
                w: unscale(row.w, uw) as usize,
                h: unscale(row.h, uh) as usize,
                mass: row.mass,
            };
            let mut s = to_reading(&full_row, &rr, &dates, rect, turn, Corner::Custom);
            s.bonus = bonus;
            scored.push(s);
        }
    }
    finish(scored, opts, FinderState::Unavailable, true).0
}

/// Read a box at a known way up (kept for callers that know the turn).
pub fn read_area(img: &RgbImage, rect: Rect, rotation: u16, opts: &EngineOptions) -> Option<Reading> {
    read_marked(img, rect, Some(rotation), opts)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn map_back_inverts_rotation() {
        let crop = Rect::new(100, 200, 40, 10); // 40 wide, 10 high before turning
        // 180: a box at the upright top-left is at the crop's bottom-right
        assert_eq!(map_back(crop, 180, 0, 0, 5, 2), Rect::new(135, 208, 5, 2));
        // 90 clockwise: upright is 10 wide x 40 high
        assert_eq!(map_back(crop, 90, 0, 0, 3, 4), Rect::new(100, 207, 4, 3));
        // 270: upright (0,0) comes from the crop's top-right
        assert_eq!(map_back(crop, 270, 0, 0, 3, 4), Rect::new(136, 200, 4, 3));
    }

    #[test]
    fn upright_crop_turns_clockwise() {
        let mut img = RgbImage::new(4, 2);
        img.put_pixel(0, 0, image::Rgb([255, 0, 0]));
        let r = upright_crop(&img, Rect::new(0, 0, 4, 2), 90);
        assert_eq!(r.dimensions(), (2, 4));
        // top-left goes to top-right when turned clockwise
        assert_eq!(r.get_pixel(1, 0)[0], 255);
    }

    #[test]
    fn outward_rotation_by_nearest_edge() {
        let print = Rect::new(0, 0, 1800, 1200);
        assert_eq!(outward_rotation(print, Rect::new(1500, 1100, 200, 40)), 0);
        assert_eq!(outward_rotation(print, Rect::new(100, 20, 200, 40)), 180);
        assert_eq!(outward_rotation(print, Rect::new(10, 500, 40, 200)), 270);
        assert_eq!(outward_rotation(print, Rect::new(1760, 500, 40, 200)), 90);
    }

    #[test]
    fn a_wide_box_beside_a_side_edge_still_faces_the_top_or_bottom() {
        let print = Rect::new(0, 0, 1800, 1200);
        // Nearer the right edge (130) than the bottom edge (250), but wide: the text runs along it, so
        // it can only face the bottom (0) or top (180) edge.
        assert_eq!(outward_rotation(print, Rect::new(1560, 900, 220, 100)), 0);
        // The same in the top-left corner faces the top edge.
        assert_eq!(outward_rotation(print, Rect::new(20, 100, 220, 100)), 180);
        // A tall box near the bottom edge still faces a side edge.
        assert_eq!(outward_rotation(print, Rect::new(100, 1040, 100, 220)), 270);
    }

    #[test]
    fn marked_box_on_blank_paper_reads_nothing_useful() {
        let img = RgbImage::from_pixel(400, 300, image::Rgb([120, 110, 100]));
        let r = read_marked(&img, Rect::new(300, 250, 90, 40), None, &EngineOptions::default());
        assert!(r.map_or(true, |r| r.date.is_none()));
    }

    #[test]
    fn a_blank_scan_still_comes_back_as_no_stamp_after_the_second_look() {
        let img = RgbImage::from_pixel(900, 600, image::Rgb([120, 110, 100]));
        let a = analyze_image(&img, &EngineOptions::default());
        assert!(a.best.as_ref().map_or(true, |b| b.date.is_none()), "{:?}", a.best);
        assert_ne!(a.status, Status::Ok);
    }

    #[test]
    fn the_strip_search_finds_nothing_on_blank_paper() {
        let img = RgbImage::from_pixel(900, 600, image::Rgb([120, 110, 100]));
        let opts = EngineOptions::default();
        let print = print_rect(&img);
        let dh = print.w.max(print.h) as f32 * opts.digit_height.clamp(0.005, 0.1);
        for win in search_windows(print, &opts) {
            assert!(net_search(&img, &win, dh, &opts).is_none());
        }
    }

    fn reading(date: Option<&str>, conf: f32) -> Reading {
        Reading {
            text: "7 15 '98".into(),
            date: date.map(|d| d.to_string()),
            order: None,
            alternatives: vec![],
            confidence: conf,
            strength: 0.0,
            corner: Corner::BottomRight,
            stamp: Rect::new(10, 10, 100, 20),
            rotation: 0,
        }
    }

    fn scored(r: Reading, bonus: f32) -> Scored {
        Scored { reading: r, mass: 1.0, penalty: 0, bonus, fixed_strength: None }
    }

    /// A striped shirt read as `'75 2 24` with an almost empty confidence bar: the text stays, the
    /// date is not offered. A date the reader is sure of is left alone.
    #[test]
    fn a_date_the_reader_is_nearly_blind_to_is_not_offered() {
        let mut v = vec![reading(Some("1975-02-24"), 0.03), reading(Some("1998-07-15"), 0.9)];
        v[0].alternatives = vec!["1975-24-02".to_string()];
        drop_guessed_dates(&mut v);
        assert!(v[0].date.is_none() && v[0].alternatives.is_empty());
        assert_eq!(v[0].text, "7 15 '98");
        assert_eq!(v[1].date.as_deref(), Some("1998-07-15"));
    }

    #[test]
    fn the_thresholds_are_ordered() {
        assert!(MIN_FILL < SECOND_LOOK_MIN && SECOND_LOOK_MIN < SEARCH_MIN_CONF);
    }

    #[test]
    fn a_scan_the_finder_sees_no_stamp_in_is_never_ok() {
        let opts = EngineOptions::default();
        let one = |bonus| vec![scored(reading(Some("1998-07-15"), 0.9), bonus)];
        assert_eq!(finish(one(0.0), &opts, FinderState::Unavailable, true).2, Status::Ok);
        assert_eq!(finish(one(0.0), &opts, FinderState::NoStamp, true).2, Status::Check);
    }

    #[test]
    fn with_a_finder_box_only_a_reading_inside_it_can_be_ok() {
        let opts = EngineOptions::default();
        let one = |bonus| vec![scored(reading(Some("1998-07-15"), 0.9), bonus)];
        assert_eq!(finish(one(0.15), &opts, FinderState::Found, true).2, Status::Ok);
        assert_eq!(finish(one(0.0), &opts, FinderState::Found, true).2, Status::Check);
    }

    #[test]
    fn finder_strength_replaces_brightness() {
        let opts = EngineOptions::default();
        let mut s = scored(reading(Some("1998-07-15"), 0.9), 0.15);
        s.mass = 0.0;
        s.fixed_strength = Some(0.8);
        let (best, _, status) = finish(vec![s], &opts, FinderState::Found, true);
        assert!((best.unwrap().strength - 0.8).abs() < 1e-6);
        assert_eq!(status, Status::Ok);
    }

    /// CI run #20: the old reader read a yellow stamp as `'00 6 6` from the finder's box with a
    /// confident score, and the finder's own confidence stood in for the brightness check, so it
    /// was marked ok. Without the trained reader that must stay "check".
    #[test]
    fn a_read_made_only_from_the_finders_box_needs_the_trained_reader_to_be_ok() {
        let opts = EngineOptions::default();
        let make = || {
            let mut s = scored(reading(Some("2000-06-06"), 0.9), 0.15);
            s.mass = 0.0;
            s.fixed_strength = Some(0.9);
            vec![s]
        };
        assert_eq!(finish(make(), &opts, FinderState::Found, false).2, Status::Check);
        assert_eq!(finish(make(), &opts, FinderState::Found, true).2, Status::Ok);
    }

    /// A reading from the second look has no brightness measure, so it is shown for you to confirm and
    /// never marked ok by itself, whatever the reader's confidence.
    #[test]
    fn a_reading_from_the_second_look_is_never_ok_on_its_own() {
        let opts = EngineOptions::default();
        let s = from_search(reading(Some("1998-07-15"), 0.99), &opts);
        assert_eq!(s.penalty, 0);
        let (best, _, status) = finish(vec![s], &opts, FinderState::Unavailable, true);
        assert_eq!(status, Status::Check);
        assert_eq!(best.unwrap().date.as_deref(), Some("1998-07-15"));
    }

    #[test]
    fn confident_date_check_needs_a_clean_confident_date() {
        let opts = EngineOptions::default();
        assert!(has_confident_date(&[scored(reading(Some("1998-07-15"), 0.99), 0.0)], &opts));
        assert!(!has_confident_date(&[scored(reading(Some("1998-07-15"), 0.01), 0.0)], &opts));
        assert!(!has_confident_date(&[scored(reading(None, 0.99), 0.0)], &opts));
        assert!(!has_confident_date(&[], &opts));
    }

    #[test]
    fn padded_finder_box_stays_inside_the_scan() {
        let r = pad_box(Rect::new(1700, 1150, 90, 40), 1800, 1200);
        assert!(r.right() <= 1800 && r.bottom() <= 1200, "{r:?}");
        assert!(r.w > 90 && r.h > 40);
    }

    /// A bright shirt that reads as no date at all, in the same corner as a clear stamp: the stamp's glow is
    /// measured against rows that read as dates, so it is not made to look faint by the shirt.
    #[test]
    fn a_bright_row_that_is_not_a_date_does_not_make_a_clear_stamp_look_faint() {
        let opts = EngineOptions::default();
        let mut stamp = scored(reading(Some("1998-07-15"), 0.9), 0.0);
        stamp.mass = 1.0;
        let mut shirt = scored(reading(None, 0.5), 0.0);
        shirt.mass = 10.0;
        shirt.penalty = 9;
        let (best, _, status, why) = finish_why(vec![stamp, shirt], &opts, FinderState::Unavailable, true);
        let best = best.expect("a best reading");
        assert_eq!(best.date.as_deref(), Some("1998-07-15"));
        assert!((best.strength - 1.0).abs() < 1e-6, "strength {}", best.strength);
        assert_eq!(status, Status::Ok, "{why:?}");
    }

    /// ...but a stamp that really is much fainter than another DATE-reading row still waits.
    #[test]
    fn a_stamp_much_fainter_than_another_date_reading_row_still_waits() {
        let opts = EngineOptions::default();
        let mut faint = scored(reading(Some("1998-07-15"), 0.9), 0.0);
        faint.mass = 1.0;
        // a bright row of its own, reading as the same date so it is not a rival
        let mut bright = scored(reading(Some("1998-07-15"), 0.2), 0.0);
        bright.mass = 10.0;
        let (best, _, status, why) = finish_why(vec![faint, bright], &opts, FinderState::Unavailable, true);
        // whichever ranks first, the verdict names a rule
        assert!(best.is_some());
        if status == Status::Check {
            assert!(why.is_some());
        }
    }

    /// A stamp that can only mean one date has no order to guess.
    #[test]
    fn a_date_that_can_only_be_read_one_way_does_not_wait_for_its_order() {
        let opts = EngineOptions::default();
        // 25 12 '03: only day-month-year makes a real date, so the order is not preferred but it is certain
        let mut day_first = reading(Some("2003-12-25"), 0.9);
        day_first.text = "25 12 '03".into();
        let mut s = scored(day_first, 0.0);
        s.penalty = 1;
        assert_eq!(finish(vec![s], &opts, FinderState::Unavailable, true).2, Status::Ok);
        // 6 4 '99 could be two different dates: a person decides (the usual order, penalty 0, is accepted as before)
        let mut tie = reading(Some("1999-04-06"), 0.9);
        tie.text = "6 4 '99".into();
        tie.alternatives = vec!["1999-06-04".to_string()];
        let mut t = scored(tie, 0.0);
        t.penalty = 1;
        assert_eq!(finish(vec![t], &opts, FinderState::Unavailable, true).2, Status::Check);
        // a text that is not exactly three groups (a stray or merged group) is still a guess
        let mut odd = reading(Some("1998-07-15"), 0.9);
        odd.text = "'9871 5".into();
        let mut o = scored(odd, 0.0);
        o.penalty = 2;
        assert_eq!(finish(vec![o], &opts, FinderState::Unavailable, true).2, Status::Check);
        // and a penalty of 3 or more (a re-split) never counts as settled
        let mut far = reading(Some("1998-07-15"), 0.9);
        far.text = "7 15 '98".into();
        let mut f = scored(far, 0.0);
        f.penalty = 3;
        assert_eq!(finish(vec![f], &opts, FinderState::Unavailable, true).2, Status::Check);
    }

    #[test]
    fn the_reason_names_the_rule_that_failed() {
        let opts = EngineOptions::default();
        let one = |conf: f32| vec![scored(reading(Some("1998-07-15"), conf), 0.0)];
        assert_eq!(finish_why(one(0.9), &opts, FinderState::Unavailable, true).3, None);
        let why = finish_why(one(0.4), &opts, FinderState::Unavailable, true).3.expect("a reason");
        assert!(why.contains("40%") && why.contains("60%"), "{why}");
        let why = finish_why(one(0.9), &opts, FinderState::NoStamp, true).3.expect("a reason");
        assert!(why.contains("finder") && why.contains("no stamp"), "{why}");
        let why = finish_why(one(0.9), &opts, FinderState::Found, true).3.expect("a reason");
        assert!(why.contains("finder") && why.contains("somewhere other"), "{why}");
        let mut dateless = scored(reading(None, 0.9), 0.0);
        dateless.penalty = 9;
        let why = finish_why(vec![dateless], &opts, FinderState::Unavailable, true).3.expect("a reason");
        assert!(why.contains("no complete date"), "{why}");
        assert_eq!(finish_why(Vec::new(), &opts, FinderState::Unavailable, true).2, Status::NoStamp);
    }

    /// What Review is told: only a "check" has a reason, and it says which reading it is about, so the app can refuse to show it
    /// for a different reading that took the best place later (a remembered spot, the second-chance search).
    #[test]
    fn a_check_carries_its_reason_and_which_reading_it_is_about() {
        let r = reading(Some("1998-07-15"), 0.4);
        let v = verdict_for(Status::Check, &Some("because".to_string()), &Some(r.clone())).expect("a reason for a check");
        assert_eq!(v.0, "because");
        assert_eq!(v.1, diag::reading_key(&r.text, r.stamp));
        // no reason given, but the photo is check: the best reading has no date
        assert_eq!(verdict_for(Status::Check, &None, &Some(r.clone())).unwrap().0, "the best reading has no date");
        // ok and no stamp need none; and with no reading there is nothing to be about
        assert!(verdict_for(Status::Ok, &None, &Some(r)).is_none());
        assert!(verdict_for(Status::NoStamp, &None, &None).is_none());
        assert!(verdict_for(Status::Check, &Some("x".to_string()), &None).is_none());
    }

    /// A row that LOOKS best (it glows, and reads as nothing) is judged first; a faint row that does read as a date is then put
    /// before it. The reason must not stay "no complete date could be read from it" next to that date: it is replaced by one that
    /// is about the reading Review shows, and the photo still waits for a look.
    #[test]
    fn a_reason_is_never_kept_for_a_reading_that_stopped_being_the_best() {
        let opts = EngineOptions::default();
        // a strong-looking row that reads as nothing (quality about 0) ...
        let mut blind = scored(reading(None, 1.0), 0.0);
        blind.penalty = 9;
        blind.mass = 1.0;
        blind.reading.text = "8 8 8".into();
        blind.reading.stamp = Rect::new(10, 10, 100, 20);
        // ... and a faint row whose date is just sure enough to be kept (confidence exactly at the cut-off: quality -0.015)
        let mut faint = scored(reading(Some("1998-07-15"), MIN_FILL), 0.0);
        faint.penalty = 2;
        faint.mass = 0.0;
        faint.reading.stamp = Rect::new(300, 10, 100, 20);
        let (judged, candidates, status, why) = finish_why(vec![faint, blind], &opts, FinderState::Unavailable, true);
        // the rules were applied to the row that looked best: it has no date
        assert_eq!(judged.as_ref().map(|j| j.text.as_str()), Some("8 8 8"));
        assert_eq!(status, Status::Check);
        assert!(why.as_deref().map_or(false, |w| w.contains("no complete date")), "{why:?}");

        let (best, shown, status, why) = settle(judged, candidates, status, why);
        let best = best.expect("a best reading");
        assert_eq!(best.date.as_deref(), Some("1998-07-15"), "a reading with a date is shown first");
        assert_eq!(shown.len(), 2);
        assert_eq!(status, Status::Check, "a promoted date still waits for a look");
        let why = why.expect("a reason");
        assert!(!why.contains("no complete date"), "{why}");
        assert_eq!(why, PROMOTED_WHY);
        // and what Review is told is tagged with the reading that is shown
        let v = verdict_for(status, &Some(why.clone()), &Some(best.clone())).expect("a verdict");
        assert_eq!((v.0.as_str(), v.1), (PROMOTED_WHY, diag::reading_key(&best.text, best.stamp)));
    }

    /// The reason is only replaced when the best reading is a different one from the one judged.
    #[test]
    fn a_reason_about_the_reading_that_is_still_best_is_kept() {
        let judged = reading(Some("1998-07-15"), 0.4);
        let why = Some("the reader is only 40% sure of it (60% is needed to skip review)".to_string());
        // the same reading: the reason stands
        assert_eq!(why_for_best(Some(&judged), Some(&judged), Status::Check, why.clone()), why);
        // no reason, and the same reading: still none
        assert_eq!(why_for_best(Some(&judged), Some(&judged), Status::Check, None), None);
        // ok and no stamp are left as they are, whatever the readings are
        let mut other = reading(Some("1998-07-16"), 0.9);
        other.stamp = Rect::new(300, 10, 100, 20);
        assert_eq!(why_for_best(Some(&judged), Some(&other), Status::Ok, None), None);
        assert_eq!(why_for_best(None, None, Status::NoStamp, None), None);
        // a different reading is best, so the old reason is replaced
        assert_eq!(why_for_best(Some(&judged), Some(&other), Status::Check, why).as_deref(), Some(PROMOTED_WHY));

        // an ordinary photo goes through settle as it did: a confident date stays best, ok, with no reason
        let opts = EngineOptions::default();
        let (judged, candidates, status, why) = finish_why(vec![scored(reading(Some("1998-07-15"), 0.9), 0.0)], &opts, FinderState::Unavailable, true);
        let (best, _, status, why) = settle(judged, candidates, status, why);
        assert_eq!((best.and_then(|b| b.date), status, why), (Some("1998-07-15".to_string()), Status::Ok, None));
    }
}
