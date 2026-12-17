//! Stamp spots: where *this camera* prints its date.
//!
//! A camera burns the date into the same place of every frame, so once you know where, there is no
//! need to search the whole print. A spot is a box on the **upright** print - turned so the stamp's
//! text reads normally - stored as fractions of that print. Because it is stored upright, one spot
//! covers a print scanned either way up and either way round: on a landscape scan it lands at
//! the bottom right or (turned 180 degrees) the top left, on a portrait scan down the left or right edge.
//!
//! [`analyze_image`] reads a remembered spot **very hard** before looking anywhere else: the box is
//! cut out many times (padded different amounts, nudged along the text, plain and contrast-stretched)
//! and each cut is read by the trained reader. The date most of the cuts agree on wins, and how many
//! agreed is the confidence. The reader that serves "Mark the stamp" also gets a vote. When the spot
//! gives nothing convincing, the normal search runs as before (unless the mode is "only my spots").
//!
//! A date read this way is shown for you to confirm; it is never marked ok on its own, because a
//! reader that is wrong the same way on every cut would then be wrong silently. The reading's `strength` (how
//! brightly the stamp glows) is 0 - a spot reading has no brightness measure, the same signal the second look and the
//! rescue search give - so the app does not make it ok either when the AI helper reads the same date (see
//! `services/decide.rs`). How well the cuts agreed is kept in [`SpotHit::agreement`], not in `strength`.
//!
//! When the app's log is on ([`crate::diag`]), every step above leaves a plain-language note.

use crate::date_parse::{self, DateCandidate};
use crate::diag;
use crate::engine::{self, map_back, read_marked, upright_crop, view_enhance};
use crate::finder;
use crate::layout::{print_rect, search_windows};
use crate::model::*;
use crate::stampnet;
use chrono::NaiveDate;
use image::RgbImage;
use std::path::Path;
use std::time::Instant;

/// Fewest of the cuts' average probability and agreement for a date to be offered at all.
const MIN_MEAN: f64 = 0.08;
const MIN_AGREEMENT: f64 = 0.30;
/// At least this much agreement (and average probability) and the normal search is skipped.
const STRONG_AGREEMENT: f64 = 0.60;
const STRONG_MEAN: f64 = 0.15;

// ------------------------------------------------------------------------------------ geometry

/// Size of the print after turning it by `rot` (a quarter turn swaps width and height).
fn turned_size(print: Rect, rot: u16) -> (u32, u32) {
    if rot == 90 || rot == 270 {
        (print.h, print.w)
    } else {
        (print.w, print.h)
    }
}

/// A box in scan pixels -> its position in the print after the print is turned clockwise by `rot`,
/// relative to the turned print's top-left corner: `(x, y, w, h)`. The inverse of [`map_back`].
pub fn to_turned(print: Rect, rot: u16, r: Rect) -> (i64, i64, i64, i64) {
    let x = r.x as i64 - print.x as i64;
    let y = r.y as i64 - print.y as i64;
    let (w, h) = (r.w as i64, r.h as i64);
    let (cw, ch) = (print.w as i64, print.h as i64);
    match norm_rotation(rot as i32) {
        90 => (ch - y - h, x, h, w),
        180 => (cw - x - w, ch - y - h, w, h),
        270 => (y, cw - x - w, h, w),
        _ => (x, y, w, h),
    }
}

/// Make a spot from a box on a scan. `rot` is the turn that makes the stamp in the box read normally
/// (for a box you drew: [`crate::outward_rotation`]). `None` when the box is not on the print.
pub fn spot_from_box(print: Rect, r: Rect, rot: u16, name: &str) -> Option<StampSpot> {
    if print.w < 8 || print.h < 8 || r.w < 4 || r.h < 4 {
        return None;
    }
    let (tw, th) = turned_size(print, rot);
    let (x, y, w, h) = to_turned(print, rot, r);
    let (tw, th) = (tw as f32, th as f32);
    let x0 = (x as f32 / tw).clamp(0.0, 1.0);
    let y0 = (y as f32 / th).clamp(0.0, 1.0);
    let x1 = ((x + w) as f32 / tw).clamp(0.0, 1.0);
    let y1 = ((y + h) as f32 / th).clamp(0.0, 1.0);
    if x1 - x0 < 0.005 || y1 - y0 < 0.005 {
        return None;
    }
    Some(StampSpot { name: name.to_string(), enabled: true, x: x0, y: y0, w: x1 - x0, h: y1 - y0, aspect: tw / th, samples: 0 })
}

/// True when two spots are (nearly) the same place, so a new one should replace the old.
pub fn same_place(a: &StampSpot, b: &StampSpot) -> bool {
    let (ax, ay) = (a.x + a.w / 2.0, a.y + a.h / 2.0);
    let (bx, by) = (b.x + b.w / 2.0, b.y + b.h / 2.0);
    (ax - bx).abs() < 0.04 && (ay - by).abs() < 0.04 && (a.aspect - b.aspect).abs() <= 0.1 * a.aspect
}

/// A spot placed on a particular scan.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Placed {
    /// The box in scan pixels.
    pub rect: Rect,
    /// The clockwise turn that makes the stamp in it read normally.
    pub rotation: u16,
    /// Which spot (index into the list it came from).
    pub spot: usize,
}

/// Where the enabled spots land on a print: for each, every turn that gives the print the shape it
/// had when the spot was made (two for a 4x6, one way round or the other).
pub fn place(print: Rect, spots: &[StampSpot]) -> Vec<Placed> {
    let mut out: Vec<Placed> = Vec::new();
    for (i, s) in spots.iter().enumerate().filter(|(_, s)| s.enabled) {
        for rot in [0u16, 90, 180, 270] {
            let (tw, th) = turned_size(print, rot);
            if tw == 0 || th == 0 || s.aspect <= 0.0 {
                continue;
            }
            let aspect = tw as f32 / th as f32;
            if (aspect - s.aspect).abs() > 0.15 * s.aspect {
                continue;
            }
            let (twf, thf) = (tw as f32, th as f32);
            let ux = (s.x * twf).round().max(0.0) as u32;
            let uy = (s.y * thf).round().max(0.0) as u32;
            if ux + 4 > tw || uy + 4 > th {
                continue;
            }
            let uw = ((s.w * twf).round() as u32).clamp(4, tw - ux);
            let uh = ((s.h * thf).round() as u32).clamp(4, th - uy);
            let rect = map_back(print, rot, ux, uy, uw, uh);
            if out.iter().any(|p| p.rect == rect) {
                continue;
            }
            out.push(Placed { rect, rotation: rot, spot: i });
        }
    }
    out
}

// ------------------------------------------------------------------------------------ learning

/// A stamp that was read right and confirmed: where it was on its scan.
#[derive(Debug, Clone, Copy)]
pub struct Sample {
    pub print: Rect,
    pub rect: Rect,
    /// The turn that made the stamp read normally.
    pub rotation: u16,
}

/// What [`learn`] found.
#[derive(Debug, Clone)]
pub struct Learned {
    pub spot: StampSpot,
    /// How many photos it was learned from.
    pub used: usize,
    /// How far the stamps sat from the middle one, as a share of the print (the middle value). Under
    /// about 0.05 means they really are in one place.
    pub spread: f32,
}

fn median(v: &mut [f32]) -> f32 {
    v.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    let n = v.len();
    if n == 0 {
        return 0.0;
    }
    if n % 2 == 1 {
        v[n / 2]
    } else {
        (v[n / 2 - 1] + v[n / 2]) / 2.0
    }
}

/// The middle of where these stamps were. The middle value, so a stray one does not move it.
pub fn learn(samples: &[Sample]) -> Option<Learned> {
    let mut spots: Vec<StampSpot> =
        samples.iter().filter_map(|s| spot_from_box(s.print, s.rect, s.rotation, "")).collect();
    if spots.is_empty() {
        return None;
    }
    let mut aspects: Vec<f32> = spots.iter().map(|s| s.aspect).collect();
    let ma = median(&mut aspects);
    spots.retain(|s| (s.aspect - ma).abs() <= 0.1 * ma);
    if spots.is_empty() {
        return None;
    }
    let mut xs: Vec<f32> = spots.iter().map(|s| s.x).collect();
    let mut ys: Vec<f32> = spots.iter().map(|s| s.y).collect();
    let mut ws: Vec<f32> = spots.iter().map(|s| s.w).collect();
    let mut hs: Vec<f32> = spots.iter().map(|s| s.h).collect();
    let (mx, my, mw, mh) = (median(&mut xs), median(&mut ys), median(&mut ws), median(&mut hs));
    let (cx, cy) = (mx + mw / 2.0, my + mh / 2.0);
    let mut dist: Vec<f32> = spots
        .iter()
        .map(|s| (s.x + s.w / 2.0 - cx).abs().max((s.y + s.h / 2.0 - cy).abs()))
        .collect();
    let spread = median(&mut dist);
    let used = spots.len();
    Some(Learned {
        spot: StampSpot { name: String::new(), enabled: true, x: mx, y: my, w: mw, h: mh, aspect: ma, samples: used as u32 },
        used,
        spread,
    })
}

// ------------------------------------------------------------------------------------ voting

/// One date the reader considers for a crop.
#[derive(Debug, Clone)]
pub struct DateVote {
    /// The most likely text that says this date.
    pub text: String,
    pub dates: Vec<DateCandidate>,
    /// Total probability of every reading that means this date.
    pub prob: f64,
    /// Probability of the single most likely of them.
    pub top: f64,
}

/// The text with its year apostrophe filled in when the reader left it out: `3 9 00` -> `3 9 '00`.
fn canonical(text: &str) -> String {
    let t = stampnet::tidy(text);
    let groups: Vec<&str> = t.split_whitespace().collect();
    if groups.len() == 3 && !t.contains('\'') && groups[2].len() == 2 && groups[2].bytes().all(|b| b.is_ascii_digit()) {
        return format!("{} {} '{}", groups[0], groups[1], groups[2]);
    }
    t
}

/// Group the reader's candidate texts by the date they mean, most probable first. Only exact
/// three-group texts that parse as a date count.
fn votes_from_beams(beams: &[(String, f64)], opts: &EngineOptions) -> Vec<DateVote> {
    let mut out: Vec<DateVote> = Vec::new();
    for (text, lp) in beams {
        let text = canonical(text);
        if text.split_whitespace().count() != 3 {
            continue;
        }
        let dates = date_parse::parse(&text, opts);
        let Some(first) = dates.first() else { continue };
        let key = first.date;
        let p = lp.exp();
        match out.iter_mut().find(|v| v.dates.first().map(|d| d.date) == Some(key)) {
            Some(v) => {
                v.prob += p;
                if p > v.top {
                    v.top = p;
                    v.text = text;
                    v.dates = dates;
                }
            }
            None => out.push(DateVote { text, dates, prob: p, top: p }),
        }
    }
    out.sort_by(|a, b| b.prob.partial_cmp(&a.prob).unwrap_or(std::cmp::Ordering::Equal));
    out
}

/// Every date the trained reader considers for a crop. `None` when no model is bundled.
fn read_votes(crop: &RgbImage, opts: &EngineOptions) -> Option<Vec<DateVote>> {
    let net = stampnet::net()?;
    if crop.width() < 4 || crop.height() < 4 {
        return None;
    }
    let lp = stampnet::log_probs(net, &stampnet::prepare(crop));
    Some(votes_from_beams(&stampnet::beam_search(&lp, 24), opts))
}

struct Tally {
    date: NaiveDate,
    sum: f64,
    /// How many cuts had this date as their first choice (with at least a little probability).
    tops: f64,
    text: String,
    dates: Vec<DateCandidate>,
    top: f64,
}

/// Add one cut's votes to the running tally. `weight` says how many cuts this one stands for.
fn tally(tallies: &mut Vec<Tally>, votes: &[DateVote], weight: f64) {
    for (i, v) in votes.iter().enumerate() {
        let Some(first) = v.dates.first() else { continue };
        let date = first.date;
        let k = match tallies.iter().position(|t| t.date == date) {
            Some(k) => k,
            None => {
                tallies.push(Tally { date, sum: 0.0, tops: 0.0, text: v.text.clone(), dates: v.dates.clone(), top: v.top });
                tallies.len() - 1
            }
        };
        let e = &mut tallies[k];
        e.sum += v.prob * weight;
        if v.top > e.top {
            e.top = v.top;
            e.text = v.text.clone();
            e.dates = v.dates.clone();
        }
        if i == 0 && v.prob >= 0.1 {
            e.tops += weight;
        }
    }
}

/// What a hard read of one spot found.
#[derive(Debug, Clone)]
pub struct SpotHit {
    pub reading: Reading,
    /// Share of the cuts that put this date first (0-1).
    pub agreement: f32,
    /// Agreed on well enough that the normal search can be skipped.
    pub strong: bool,
    /// Cuts read (the reader that serves "Mark the stamp" counts as several).
    pub reads: usize,
}

/// Pick the date the cuts agree on. `n` is the number of cuts (weights included).
fn summarize(tallies: &[Tally], n: f64, p: &Placed) -> Option<SpotHit> {
    if n <= 0.0 {
        return None;
    }
    let best = tallies.iter().max_by(|a, b| a.sum.partial_cmp(&b.sum).unwrap_or(std::cmp::Ordering::Equal))?;
    let first = best.dates.first()?;
    let mean = (best.sum / n).clamp(0.0, 1.0);
    let agreement = (best.tops / n).clamp(0.0, 1.0);
    if mean < MIN_MEAN || agreement < MIN_AGREEMENT {
        return None;
    }
    let reading = Reading {
        text: best.text.clone(),
        date: Some(first.date.format("%Y-%m-%d").to_string()),
        order: Some(first.order.to_string()),
        alternatives: best.dates.iter().skip(1).take(3).map(|d| d.date.format("%Y-%m-%d").to_string()).collect(),
        confidence: (0.5 * (mean + agreement)) as f32,
        // No brightness measure: how well the cuts agreed is not how brightly the stamp glows. 0 is the signal the second
        // look and the rescue search use for "never ok on its own", so an AI that reads the same date cannot make this ok
        // either (`services/decide.rs`). The agreement is in `SpotHit::agreement`.
        strength: 0.0,
        corner: Corner::Custom,
        stamp: p.rect,
        rotation: p.rotation,
    };
    Some(SpotHit {
        reading,
        agreement: agreement as f32,
        strong: agreement >= STRONG_AGREEMENT && mean >= STRONG_MEAN,
        reads: n as usize,
    })
}

/// Paddings (as a share of the stamp's height) and nudges along the text (as a share of its length)
/// at each effort level.
fn plan(effort: SpotEffort) -> (Vec<f32>, Vec<f32>) {
    match effort {
        SpotEffort::Normal => (vec![0.5], vec![0.0]),
        SpotEffort::Hard => (vec![0.25, 0.6, 1.0], vec![-0.12, 0.0, 0.12]),
        SpotEffort::Max => (vec![0.1, 0.3, 0.55, 0.85, 1.2], vec![-0.25, -0.12, 0.0, 0.12, 0.25]),
    }
}

/// Read one placed spot as hard as the effort level allows.
fn hammer(img: &RgbImage, p: &Placed, opts: &EngineOptions) -> Option<SpotHit> {
    let (iw, ih) = img.dimensions();
    let rect = p.rect.clamp_to(iw, ih);
    if rect.w < 8 || rect.h < 8 {
        diag::note(diag::BASIC, || format!("  spot at {} is too small to read (under 8 px)", diag::rect_text(rect)));
        return None;
    }
    let short = rect.w.min(rect.h);
    // A generous upright view around the spot; every cut is made from it.
    let g = short * 2;
    let region = Rect::new(rect.x.saturating_sub(g), rect.y.saturating_sub(g), rect.w + 2 * g, rect.h + 2 * g).clamp_to(iw, ih);
    let big = upright_crop(img, region, p.rotation);
    let (bx, by, bw, bh) = to_turned(region, p.rotation, rect);
    let (bx, by, bw, bh) = (bx.max(0) as f32, by.max(0) as f32, bw.max(1) as f32, bh.max(1) as f32);
    let (bigw, bigh) = (big.width() as f32, big.height() as f32);

    let (pads, shifts) = plan(opts.spot_effort);
    let mut tallies: Vec<Tally> = Vec::new();
    let mut reads = 0.0f64;
    for &pad in &pads {
        for &shift in &shifts {
            let (pd, sh) = (pad * bh, shift * bw);
            let x0 = (bx + sh - pd).max(0.0);
            let y0 = (by - pd).max(0.0);
            let x1 = (bx + bw + sh + pd).min(bigw);
            let y1 = (by + bh + pd).min(bigh);
            if x1 - x0 < 8.0 || y1 - y0 < 8.0 {
                continue;
            }
            let crop = image::imageops::crop_imm(&big, x0 as u32, y0 as u32, (x1 - x0) as u32, (y1 - y0) as u32).to_image();
            let enhanced = view_enhance(&crop);
            for (vi, view) in [&crop, &enhanced].iter().enumerate() {
                reads += 1.0;
                let votes = read_votes(view, opts);
                diag::note(diag::DETAIL, || {
                    let kind = if vi == 0 { "plain" } else { "stretched" };
                    match votes.as_ref().and_then(|v| v.first()) {
                        Some(t) => format!("    cut pad {pad:.2} shift {shift:+.2} {kind}: {:?} -> {} (p {:.2})", t.text, t.dates[0].date, t.prob),
                        None => format!("    cut pad {pad:.2} shift {shift:+.2} {kind}: no date read"),
                    }
                });
                if let Some(votes) = votes {
                    tally(&mut tallies, &votes, 1.0);
                }
            }
        }
    }

    // The reader behind "Mark the stamp", which you have seen read this kind of box right, on a
    // generously padded box: one more voter, standing for about a third of the cuts.
    let weight = (reads / 3.0).max(1.0).round();
    let padded = Rect::new(rect.x.saturating_sub(short / 2), rect.y.saturating_sub(short / 2), rect.w + short, rect.h + short)
        .clamp_to(iw, ih);
    reads += weight;
    let marked = read_marked(img, padded, Some(p.rotation), opts);
    diag::note(diag::DETAIL, || match &marked {
        Some(r) => format!("    mark-style read of the padded box: {:?} -> {} (confidence {:.2}), counted as {} cuts", r.text, r.date.as_deref().unwrap_or("no date"), r.confidence, weight as usize),
        None => "    mark-style read of the padded box: nothing".to_string(),
    });
    if let Some(r) = marked {
        let dates = date_parse::parse(&r.text, opts);
        if r.date.is_some() && !dates.is_empty() {
            let prob = r.confidence as f64;
            tally(&mut tallies, &[DateVote { text: r.text.clone(), dates, prob, top: prob }], weight);
        }
    }
    let hit = summarize(&tallies, reads, p);
    diag::note(diag::BASIC, || {
        let n = reads.max(1.0);
        let mut v: Vec<&Tally> = tallies.iter().collect();
        v.sort_by(|a, b| b.sum.partial_cmp(&a.sum).unwrap_or(std::cmp::Ordering::Equal));
        let seen: Vec<String> = v
            .iter()
            .take(3)
            .map(|t| format!("{} (avg prob {:.2}, first choice in {:.0}% of cuts)", t.date, t.sum / n, 100.0 * t.tops / n))
            .collect();
        format!(
            "  spot {} turn {}: {} reads; {}; {}",
            diag::rect_text(p.rect),
            p.rotation,
            reads as usize,
            if seen.is_empty() { "the reader saw no date in any cut".to_string() } else { seen.join("; ") },
            if hit.is_some() { "accepted" } else { "NOT accepted (needs avg prob >= 0.08 and first choice in >= 30% of cuts)" }
        )
    });
    hit
}

/// Hard-read every place the remembered spots land on this print. The first convincing one wins;
/// otherwise the best of what was found (or `None`).
pub fn spot_search(img: &RgbImage, print: Rect, opts: &EngineOptions) -> Option<SpotHit> {
    let mut best: Option<SpotHit> = None;
    for p in place(print, &opts.spots) {
        let Some(h) = hammer(img, &p, opts) else { continue };
        let strong = h.strong;
        if best.as_ref().map_or(true, |b| h.reading.confidence > b.reading.confidence) {
            best = Some(h);
        }
        if strong {
            break;
        }
    }
    best
}

// ------------------------------------------------------------------------------------ the log

/// What the engine is about to do with this scan: its size, the settings that matter, which models are
/// bundled, and where the remembered spots land. Written before the analysis so the log reads in order.
fn trace_setup(img: &RgbImage, opts: &EngineOptions) {
    if !diag::enabled(diag::BASIC) {
        return;
    }
    let (w, h) = img.dimensions();
    let print = print_rect(img);
    diag::note(diag::BASIC, || format!("scan {w}x{h}, print area {}", diag::rect_text(print)));
    diag::note(diag::BASIC, || format!("settings: {}", diag::options_text(opts)));
    diag::note(diag::BASIC, || {
        format!(
            "trained reader: {}",
            if stampnet::available() { "bundled" } else { "NOT in this build (the older reader is used, and spots are skipped)" }
        )
    });
    diag::note(diag::BASIC, || {
        if finder::available() {
            "finder: bundled and loaded".to_string()
        } else if let Some(e) = finder::load_error() {
            format!("finder: bundled but could not be loaded: {e}")
        } else {
            "finder: not in this build".to_string()
        }
    });
    if diag::enabled(diag::DETAIL) {
        for win in search_windows(print, opts) {
            diag::note(diag::DETAIL, || format!("corner window {:?} at {} turn {}", win.corner, diag::rect_text(win.rect), win.rotation));
        }
        if finder::available() {
            let started = Instant::now();
            match finder::detect(img) {
                None => diag::note(diag::DETAIL, || "finder: failed on this scan".to_string()),
                Some(d) if d.is_empty() => {
                    diag::note(diag::DETAIL, || format!("finder: found no stamp ({} ms)", started.elapsed().as_millis()))
                }
                Some(d) => {
                    for (i, x) in d.iter().enumerate() {
                        diag::note(diag::DETAIL, || {
                            format!("finder: box {} at {} confidence {:.2} ({} ms)", i + 1, diag::rect_text(x.rect), x.conf, started.elapsed().as_millis())
                        });
                    }
                }
            }
        }
    }
    let on = opts.spots.iter().filter(|s| s.enabled).count();
    diag::note(diag::BASIC, || format!("spots: {} remembered, {} switched on, mode {:?}, effort {:?}", opts.spots.len(), on, opts.spot_mode, opts.spot_effort));
    if on > 0 {
        if opts.spot_mode == SpotMode::Off {
            diag::note(diag::BASIC, || "spots are ignored: the mode is Off".to_string());
        } else if !stampnet::available() {
            diag::note(diag::BASIC, || "spots skipped: they need the trained reader, which is not in this build".to_string());
        } else {
            let placed = place(print, &opts.spots);
            if placed.is_empty() {
                diag::note(diag::BASIC, || {
                    "no spot fits this print's shape (a spot only applies to prints shaped like the one it was marked on)".to_string()
                });
            }
            for p in &placed {
                diag::note(diag::BASIC, || {
                    format!("spot {:?} lands at {} turn {}", opts.spots[p.spot].name, diag::rect_text(p.rect), p.rotation)
                });
            }
        }
    }
}

/// What came out: every candidate, and how big the best box is against the digit-size setting.
fn trace_result(opts: &EngineOptions, a: &Analysis) {
    if !diag::enabled(diag::BASIC) {
        return;
    }
    diag::note(diag::BASIC, || format!("result: status {:?} after {} ms", a.status, a.elapsed_ms));
    for (i, r) in a.candidates.iter().enumerate() {
        diag::note(diag::BASIC, || {
            format!(
                "  {} {:?} -> {} (confidence {:.2}, glow {:.2}) at {} turn {} [{:?}]",
                if i == 0 { "best:" } else { "also:" },
                r.text,
                r.date.as_deref().unwrap_or("no date"),
                r.confidence,
                r.strength,
                diag::rect_text(r.stamp),
                r.rotation,
                r.corner
            )
        });
    }
    if a.candidates.is_empty() {
        diag::note(diag::BASIC, || "  nothing that looks like a stamp was found anywhere".to_string());
    }
    if let Some(b) = a.best.as_ref() {
        let long = a.print_rect.w.max(a.print_rect.h).max(1) as f32;
        let tall = b.stamp.w.min(b.stamp.h) as f32;
        diag::note(diag::BASIC, || {
            format!(
                "  the best box is {:.1}% of the print's long side tall (a loose box reads larger than the digits); the digit-size setting is {:.1}%",
                100.0 * tall / long,
                100.0 * opts.digit_height
            )
        });
    }
}

// ------------------------------------------------------------------------------------ the entry points

/// Analyse a decoded scan: remembered spots first, then the normal search.
pub fn analyze_image(img: &RgbImage, opts: &EngineOptions) -> Analysis {
    diag::begin();
    trace_setup(img, opts);
    let a = analyze_inner(img, opts);
    trace_result(opts, &a);
    a
}

fn analyze_inner(img: &RgbImage, opts: &EngineOptions) -> Analysis {
    let spots_on = opts.spot_mode != SpotMode::Off && opts.spots.iter().any(|s| s.enabled) && stampnet::available();
    if !spots_on {
        return engine::analyze_image(img, opts);
    }
    let start = Instant::now();
    let print = print_rect(img);
    let hit = spot_search(img, print, opts);
    let only = opts.spot_mode == SpotMode::Only;
    diag::note(diag::BASIC, || match &hit {
        Some(h) => format!(
            "spot result: {:?} -> {} (confidence {:.2}, agreement {:.0}%, {} reads) - {}",
            h.reading.text,
            h.reading.date.as_deref().unwrap_or("no date"),
            h.reading.confidence,
            h.agreement * 100.0,
            h.reads,
            if h.strong {
                "strong: the wider search is skipped"
            } else if only {
                "only-my-spots mode: nothing else is searched"
            } else {
                "not strong: searching everywhere too"
            }
        ),
        None => "spot result: nothing convincing".to_string(),
    });
    let strong = hit.as_ref().map_or(false, |h| h.strong);
    if only || strong {
        let reading = hit.map(|h| h.reading);
        let status = if reading.is_some() { Status::Check } else { Status::NoStamp };
        return Analysis {
            width: img.width(),
            height: img.height(),
            print_rect: print,
            windows: search_windows(print, opts),
            best: reading.clone(),
            candidates: reading.into_iter().collect(),
            status,
            elapsed_ms: start.elapsed().as_millis() as u64,
        };
    }
    // Nothing convincing in the spot: search everywhere, as before - and keep what the spot read.
    let mut a = engine::analyze_image(img, opts);
    if let Some(h) = hit {
        if h.reading.date.is_some() {
            let same = a.best.as_ref().and_then(|b| b.date.clone()) == h.reading.date;
            if !same {
                a.candidates.insert(0, h.reading.clone());
                a.candidates.truncate(6);
                a.best = Some(h.reading);
                a.status = Status::Check;
            }
        }
    }
    a.elapsed_ms = start.elapsed().as_millis() as u64;
    a
}

/// Load and analyse a file.
pub fn analyze_path(path: &Path, opts: &EngineOptions) -> Result<Analysis, EngineError> {
    let img = engine::load_rgb(path)?;
    Ok(analyze_image(&img, opts))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn opts() -> EngineOptions {
        EngineOptions::default()
    }

    fn near(a: Rect, b: Rect) -> bool {
        (a.x as i32 - b.x as i32).abs() <= 2
            && (a.y as i32 - b.y as i32).abs() <= 2
            && (a.w as i32 - b.w as i32).abs() <= 2
            && (a.h as i32 - b.h as i32).abs() <= 2
    }

    #[test]
    fn to_turned_inverts_map_back() {
        let print = Rect::new(10, 20, 300, 200);
        let r = Rect::new(40, 50, 60, 30);
        for rot in [0u16, 90, 180, 270] {
            let (ux, uy, uw, uh) = to_turned(print, rot, r);
            let back = map_back(print, rot, ux as u32, uy as u32, uw as u32, uh as u32);
            assert_eq!(back, r, "rotation {rot}");
        }
    }

    #[test]
    fn a_spot_lands_in_the_same_place_on_a_scan_turned_either_way() {
        let print = Rect::new(0, 0, 1800, 1200);
        let marked = Rect::new(1450, 1100, 220, 44); // bottom right of an upright print
        let spot = spot_from_box(print, marked, 0, "t").unwrap();
        let same = place(print, std::slice::from_ref(&spot));
        assert_eq!(same.len(), 2, "{same:?}");
        assert!(same.iter().any(|p| p.rotation == 0 && near(p.rect, marked)), "{same:?}");
        assert!(same.iter().any(|p| p.rotation == 180 && p.rect.x < 400 && p.rect.y < 200), "{same:?}");
        // The same print scanned the other way (portrait): down a long edge, text turned a quarter.
        let portrait = Rect::new(0, 0, 1200, 1800);
        let p = place(portrait, std::slice::from_ref(&spot));
        assert_eq!(p.len(), 2, "{p:?}");
        assert!(p.iter().all(|q| q.rotation == 90 || q.rotation == 270));
        assert!(p.iter().all(|q| q.rect.w < q.rect.h && q.rect.right() <= 1200 && q.rect.bottom() <= 1800));
        // Turned clockwise, the bottom edge is the left one, so the stamp ends up bottom left.
        let left = p.iter().find(|q| q.rotation == 270).unwrap();
        assert!(left.rect.x < 200 && left.rect.y > 1300, "{:?}", left.rect);
    }

    #[test]
    fn a_print_of_another_shape_gets_no_spot() {
        let print = Rect::new(0, 0, 1800, 1200);
        let spot = spot_from_box(print, Rect::new(1450, 1100, 220, 44), 0, "t").unwrap();
        assert!(place(Rect::new(0, 0, 1000, 1000), std::slice::from_ref(&spot)).is_empty());
        let off = StampSpot { enabled: false, ..spot };
        assert!(place(print, std::slice::from_ref(&off)).is_empty());
    }

    #[test]
    fn learning_takes_the_middle_and_ignores_a_stray_one() {
        let print = Rect::new(0, 0, 1800, 1200);
        let mut samples: Vec<Sample> = (0..5u32)
            .map(|i| Sample { print, rect: Rect::new(1450 + i * 4, 1100 - i * 2, 220, 44), rotation: 0 })
            .collect();
        samples.push(Sample { print, rect: Rect::new(100, 100, 220, 44), rotation: 0 });
        let l = learn(&samples).unwrap();
        assert_eq!(l.used, 6);
        assert!((l.spot.x - 0.80).abs() < 0.03 && (l.spot.y - 0.915).abs() < 0.02, "{:?}", l.spot);
        assert!(l.spread < 0.05, "{}", l.spread);
        assert!(learn(&[]).is_none());
    }

    #[test]
    fn the_year_apostrophe_is_filled_in() {
        assert_eq!(canonical("3 9 00"), "3 9 '00");
        assert_eq!(canonical("3 9'00"), "3 9 '00");
        assert_eq!(canonical("3 9 '00"), "3 9 '00");
        assert_eq!(canonical("'00 3 9"), "'00 3 9");
        assert_eq!(canonical("3 9"), "3 9");
    }

    #[test]
    fn readings_that_mean_the_same_date_add_up() {
        let beams = vec![
            ("3 9 00".to_string(), (0.2f64).ln()),
            ("3 9 '00".to_string(), (0.3f64).ln()),
            ("8 9 '00".to_string(), (0.1f64).ln()),
            ("218 '99".to_string(), (0.2f64).ln()), // not three groups: ignored
        ];
        let v = votes_from_beams(&beams, &opts());
        assert_eq!(v.len(), 2, "{v:?}");
        assert_eq!(v[0].dates[0].date.to_string(), "2000-03-09");
        assert!((v[0].prob - 0.5).abs() < 1e-6 && (v[0].top - 0.3).abs() < 1e-6, "{:?}", v[0]);
        assert_eq!(v[0].text, "3 9 '00");
    }

    fn vote(text: &str, prob: f64) -> DateVote {
        DateVote { text: text.to_string(), dates: date_parse::parse(text, &opts()), prob, top: prob }
    }

    fn placed() -> Placed {
        Placed { rect: Rect::new(10, 10, 100, 20), rotation: 0, spot: 0 }
    }

    #[test]
    fn the_date_most_cuts_agree_on_wins() {
        let mut t = Vec::new();
        for _ in 0..7 {
            tally(&mut t, &[vote("3 9 '00", 0.4), vote("8 9 '00", 0.1)], 1.0);
        }
        for _ in 0..3 {
            tally(&mut t, &[vote("8 9 '00", 0.3)], 1.0);
        }
        let h = summarize(&t, 10.0, &placed()).unwrap();
        assert_eq!(h.reading.date.as_deref(), Some("2000-03-09"));
        assert!(h.strong && h.agreement > 0.69, "{h:?}");
        assert_eq!(h.reading.stamp, Rect::new(10, 10, 100, 20));
    }

    /// A spot reading has no brightness measure, however well the cuts agreed: the app treats `strength` 0 as "never ok on its
    /// own" (an AI that reads the same date does not change that - see `services/decide.rs`). The agreement is still reported.
    #[test]
    fn a_spot_reading_has_no_brightness_measure_however_well_the_cuts_agree() {
        let mut t = Vec::new();
        for _ in 0..10 {
            tally(&mut t, &[vote("3 9 '00", 0.9)], 1.0);
        }
        let h = summarize(&t, 10.0, &placed()).unwrap();
        assert!(h.strong && h.agreement > 0.99, "{h:?}");
        assert_eq!(h.reading.strength, 0.0, "a spot date waits for you even when every cut agreed");
        assert!(h.reading.confidence > 0.9, "{}", h.reading.confidence);
    }

    #[test]
    fn scattered_guesses_are_not_offered() {
        let mut t = Vec::new();
        for s in ["1 1 '04", "2 3 '97", "4 30 '97", "6 6 '00", "7 7 '01", "8 8 '02", "9 9 '03", "10 1 '04", "11 2 '05", "12 3 '06"] {
            tally(&mut t, &[vote(s, 0.3)], 1.0);
        }
        assert!(summarize(&t, 10.0, &placed()).is_none());
    }

    #[test]
    fn a_blank_scan_with_a_spot_still_has_no_date() {
        let img = RgbImage::from_pixel(900, 600, image::Rgb([120, 110, 100]));
        let spot = StampSpot { name: "t".into(), x: 0.8, y: 0.9, w: 0.12, h: 0.04, aspect: 1.5, ..Default::default() };
        let o = EngineOptions { spots: vec![spot.clone()], ..Default::default() };
        let a = analyze_image(&img, &o);
        assert!(a.best.as_ref().map_or(true, |b| b.date.is_none()), "{:?}", a.best);
        assert_ne!(a.status, Status::Ok);
        let only = EngineOptions { spots: vec![spot], spot_mode: SpotMode::Only, ..Default::default() };
        let b = analyze_image(&img, &only);
        assert!(b.best.as_ref().map_or(true, |r| r.date.is_none()), "{:?}", b.best);
    }
}
