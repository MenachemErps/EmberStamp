//! Rows made of separate dots or dashes.
//!
//! The row finder in [`crate::line_finder`] smears the thresholded marks sideways until they join, and
//! keeps the six rows with the most ink. That suits a bold stamp, and it fails the way a faint dot-matrix
//! stamp is most likely to fail: the dots score under the strict threshold, so there is little to smear;
//! anything warm in the same band (a red sleeve, stitching) joins the stamp into one component that is
//! too tall and is dropped whole; and a bright patch outranks a faint stamp when only six rows are kept.
//!
//! This finder does not look at how much ink there is. It looks at how the ink is *built*:
//!
//! 1. The threshold comes from the window's own noise (median + a few robust standard deviations of the
//!    stamp score), not from a fixed floor, so a faint stamp on plain paper still stands out.
//! 2. Every small blob (a dot or a dash - not a big area, not a long thin line) is kept.
//! 3. A stamp is many such blobs of about the same size lying in one band about a digit high, so bands
//!    are scored by how many blobs they hold and how alike those blobs are; a patch of fabric is a few
//!    blobs of very different sizes.
//!
//! It only ever *proposes* rows; whoever reads them (the trained reader) decides whether they hold a date.
//! The rows are in the coordinates of the score plane given.

use crate::imageops::{label, Mask, Plane};
use crate::line_finder::RowCandidate;
use std::cmp::Ordering;

/// Standard deviations above the window's median a pixel must score to count as ink.
const K_SIGMA: f32 = 3.5;
/// The noise estimate is never taken to be smaller than this (a clean window has almost no spread).
const SIGMA_FLOOR: f32 = 2.5;
/// ...and nothing scoring under this is ink, however quiet the window.
const SCORE_FLOOR: f32 = 6.0;
/// Fewest blobs in a row. Dot-matrix digits make dozens; solid ones make about one per digit.
const MIN_BLOBS: usize = 4;
/// Most blobs looked at in a window (the brightest by mass) - a busy texture must not cost seconds.
const MAX_BLOBS: usize = 400;
/// Most rows proposed per call.
const MAX_ROWS: usize = 4;

#[derive(Debug, Clone, Copy)]
struct Blob {
    x0: usize,
    /// Exclusive.
    x1: usize,
    y0: usize,
    /// Exclusive.
    y1: usize,
    area: usize,
    mass: f32,
}

impl Blob {
    fn cx(&self) -> f32 {
        (self.x0 + self.x1) as f32 / 2.0
    }
}

/// A proposed row, and what it came from.
#[derive(Debug, Clone, Copy)]
pub struct DotRow {
    pub row: RowCandidate,
    /// The score above which a pixel was counted as ink (use it to cut the row's own mask).
    pub thr: f32,
    pub blobs: usize,
}

fn median(v: &mut [f32]) -> f32 {
    if v.is_empty() {
        return 0.0;
    }
    let mid = v.len() / 2;
    let (_, m, _) = v.select_nth_unstable_by(mid, |a, b| a.partial_cmp(b).unwrap_or(Ordering::Equal));
    *m
}

/// Median and robust spread (1.4826 x the median absolute deviation) of the score plane.
fn noise(score: &Plane) -> (f32, f32) {
    let mut v: Vec<f32> = score.data.iter().step_by(3).copied().collect();
    let med = median(&mut v);
    let mut dev: Vec<f32> = v.iter().map(|x| (x - med).abs()).collect();
    let mad = median(&mut dev) * 1.4826;
    (med, mad)
}

/// Dots and dashes: small blobs that are not long thin lines (frame edges, folds, scanner streaks).
fn blobs(score: &Plane, hgt: f32) -> (Vec<Blob>, f32) {
    let (med, mad) = noise(score);
    let thr = SCORE_FLOOR.max(med + K_SIGMA * mad.max(SIGMA_FLOOR));
    let mut mask = Mask::new(score.w, score.h);
    for (i, v) in score.data.iter().enumerate() {
        mask.data[i] = *v > thr;
    }
    let (labels, comps) = label(&mask);
    let mut mass = vec![0.0f32; comps.len() + 1];
    for (i, l) in labels.iter().enumerate() {
        if *l != 0 {
            mass[*l as usize] += score.data[i];
        }
    }
    let mut out: Vec<Blob> = Vec::new();
    for c in &comps {
        let (w, h) = (c.width(), c.height());
        let long = w.max(h) as f32;
        let short = w.min(h).max(1) as f32;
        if c.area < 3 || long > 1.3 * hgt || long < 0.04 * hgt || long > 4.5 * short {
            continue;
        }
        out.push(Blob { x0: c.min_x, x1: c.max_x + 1, y0: c.min_y, y1: c.max_y + 1, area: c.area, mass: mass[c.label as usize] });
    }
    if out.len() > MAX_BLOBS {
        out.sort_by(|a, b| b.mass.partial_cmp(&a.mass).unwrap_or(Ordering::Equal));
        out.truncate(MAX_BLOBS);
    }
    (out, thr)
}

/// Drop blobs stranded at either end of a chain (a speck far from the rest of the row).
fn trim(bl: &[Blob], mut ch: Vec<usize>, bh: f32) -> Vec<usize> {
    ch.sort_by(|a, b| bl[*a].cx().partial_cmp(&bl[*b].cx()).unwrap_or(Ordering::Equal));
    while ch.len() >= 2 && (bl[ch[1]].x0 as f32 - bl[ch[0]].x1 as f32) > 2.0 * bh {
        ch.remove(0);
    }
    while ch.len() >= 2 {
        let n = ch.len();
        if (bl[ch[n - 1]].x0 as f32 - bl[ch[n - 2]].x1 as f32) > 2.0 * bh {
            ch.pop();
        } else {
            break;
        }
    }
    ch
}

fn inside_most(a: &RowCandidate, b: &RowCandidate) -> bool {
    let x0 = a.x.max(b.x);
    let y0 = a.y.max(b.y);
    let x1 = (a.x + a.w).min(b.x + b.w);
    let y1 = (a.y + a.h).min(b.y + b.h);
    if x1 <= x0 || y1 <= y0 {
        return false;
    }
    let inter = ((x1 - x0) * (y1 - y0)) as f32;
    let smaller = (a.w * a.h).min(b.w * b.h) as f32;
    smaller > 0.0 && inter > 0.4 * smaller
}

/// Propose rows of dots or dashes in `score` for digits about `hgt` pixels high (best first, at most 4).
pub fn find_rows(score: &Plane, hgt: f32) -> Vec<DotRow> {
    if hgt < 4.0 || score.w < 16 || score.h < 6 {
        return Vec::new();
    }
    let (bl, thr) = blobs(score, hgt);
    if bl.len() < MIN_BLOBS {
        return Vec::new();
    }
    let mut ys: Vec<usize> = bl.iter().map(|b| b.y0).collect();
    ys.sort_unstable();
    ys.dedup();
    let mut found: Vec<(f32, DotRow)> = Vec::new();
    for bh in [0.8 * hgt, 1.2 * hgt, 1.7 * hgt] {
        for &y in &ys {
            let top = y as f32 - 0.1 * bh;
            let bottom = y as f32 + 1.1 * bh;
            let mut inside: Vec<usize> =
                (0..bl.len()).filter(|&j| (bl[j].y0 as f32) >= top && (bl[j].y1 as f32) <= bottom).collect();
            if inside.len() < MIN_BLOBS {
                continue;
            }
            inside.sort_by(|a, b| bl[*a].cx().partial_cmp(&bl[*b].cx()).unwrap_or(Ordering::Equal));
            // Chains along the band: a gap wider than a few digit heights ends one.
            let mut chains: Vec<Vec<usize>> = Vec::new();
            let mut cur: Vec<usize> = vec![inside[0]];
            let mut right = bl[inside[0]].x1;
            for &j in &inside[1..] {
                if (bl[j].x0 as f32 - right as f32) <= 3.5 * bh {
                    cur.push(j);
                    right = right.max(bl[j].x1);
                } else {
                    chains.push(std::mem::take(&mut cur));
                    cur.push(j);
                    right = bl[j].x1;
                }
            }
            chains.push(cur);
            for ch in chains {
                let ch = trim(&bl, ch, bh);
                if ch.len() < MIN_BLOBS {
                    continue;
                }
                let x0 = ch.iter().map(|&j| bl[j].x0).min().unwrap_or(0);
                let x1 = ch.iter().map(|&j| bl[j].x1).max().unwrap_or(0);
                let y0 = ch.iter().map(|&j| bl[j].y0).min().unwrap_or(0);
                let y1 = ch.iter().map(|&j| bl[j].y1).max().unwrap_or(0);
                let (w, h) = (x1.saturating_sub(x0), y1.saturating_sub(y0));
                let (wf, hf) = (w as f32, h as f32);
                if hf < 0.4 * hgt || hf > 2.0 * hgt || wf < 2.5 * hf || wf > 14.0 * hf {
                    continue;
                }
                let n = ch.len() as f32;
                let mean = ch.iter().map(|&j| bl[j].area as f32).sum::<f32>() / n;
                let var = ch.iter().map(|&j| (bl[j].area as f32 - mean).powi(2)).sum::<f32>() / n;
                let cv = var.sqrt() / mean.max(1.0);
                let quality = n / (1.0 + cv);
                let mass: f32 = ch.iter().map(|&j| bl[j].mass).sum();
                found.push((quality, DotRow { row: RowCandidate { x: x0, y: y0, w, h, mass }, thr, blobs: ch.len() }));
            }
        }
    }
    found.sort_by(|a, b| b.0.partial_cmp(&a.0).unwrap_or(Ordering::Equal));
    let mut keep: Vec<DotRow> = Vec::new();
    for (_, d) in found {
        if keep.iter().any(|k| inside_most(&k.row, &d.row)) {
            continue;
        }
        keep.push(d);
        if keep.len() >= MAX_ROWS {
            break;
        }
    }
    keep
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Six dot-matrix "characters": 5 x 7 dots of 2 x 2 pixels, 5 pixels apart.
    fn dot_matrix(w: usize, h: usize, x0: usize, y0: usize, value: f32) -> Plane {
        let mut p = Plane::new(w, h);
        for ch in 0..6 {
            for cx in 0..5 {
                for cy in 0..7 {
                    let (x, y) = (x0 + ch * 30 + cx * 5, y0 + cy * 5);
                    for dy in 0..2 {
                        for dx in 0..2 {
                            p.set(x + dx, y + dy, value);
                        }
                    }
                }
            }
        }
        p
    }

    #[test]
    fn a_row_of_dot_matrix_digits_is_found() {
        let p = dot_matrix(300, 90, 20, 25, 40.0);
        let rows = find_rows(&p, 30.0);
        assert!(!rows.is_empty(), "no row found");
        let r = rows[0].row;
        assert!(r.w >= 150 && r.w <= 190, "{r:?}");
        assert!(r.h >= 28 && r.h <= 36, "{r:?}");
        assert!(r.x >= 15 && r.y >= 20, "{r:?}");
    }

    #[test]
    fn a_faint_row_is_found_too() {
        // Far under the strict stamp threshold used elsewhere (25) but well above this window's noise.
        let p = dot_matrix(300, 90, 20, 25, 12.0);
        assert!(!find_rows(&p, 30.0).is_empty());
    }

    #[test]
    fn a_blank_plane_has_no_rows() {
        assert!(find_rows(&Plane::new(300, 90), 30.0).is_empty());
    }

    #[test]
    fn a_long_thin_line_is_not_a_row() {
        let mut p = Plane::new(300, 90);
        for x in 10..290 {
            p.set(x, 40, 50.0);
            p.set(x, 41, 50.0);
        }
        assert!(find_rows(&p, 30.0).is_empty());
    }

    #[test]
    fn a_few_specks_are_not_a_row() {
        let mut p = Plane::new(300, 90);
        for i in 0..3 {
            for dy in 0..2 {
                for dx in 0..2 {
                    p.set(40 + i * 20 + dx, 30 + dy, 40.0);
                }
            }
        }
        assert!(find_rows(&p, 30.0).is_empty());
    }
}
