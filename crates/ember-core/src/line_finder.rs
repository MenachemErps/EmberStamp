//! Group stamp-coloured marks into a *row* that is shaped like a date stamp.
//!
//! LED date digits are made of separate dashes, so the marks are first closed into glyphs, then
//! smeared sideways so neighbouring glyphs join into one row. A row must be about one digit high
//! and between 2.5 and 14 times as long as it is high. Pieces of the same row that did not quite
//! join (a wide space between month and year) are merged afterwards. Several rows are returned:
//! the engine reads them all and keeps the one that reads best as a date.

use crate::imageops::{close, dilate, label, Mask, Plane};

/// How many rows per window are handed to the reader.
const MAX_ROWS: usize = 6;

#[derive(Debug, Clone, Copy)]
pub struct RowCandidate {
    /// x, y, w, h inside the searched crop.
    pub x: usize,
    pub y: usize,
    pub w: usize,
    pub h: usize,
    /// Sum of the stamp score over the marks in the row.
    pub mass: f32,
}

impl RowCandidate {
    fn right(&self) -> usize {
        self.x + self.w
    }
    fn bottom(&self) -> usize {
        self.y + self.h
    }
}

/// Find stamp-shaped rows in a binarised crop. `digit_h` is the expected digit height in pixels.
pub fn find_rows(mask: &Mask, score: &Plane, digit_h: f32) -> Vec<RowCandidate> {
    let hgt = digit_h.max(4.0);
    let k_glyph = ((hgt * 0.15) as usize).max(1);
    let glyph = close(mask, k_glyph, k_glyph);
    let row = dilate(&glyph, ((hgt * 1.6) as usize).max(3), ((hgt * 0.15) as usize).max(1));
    let (labels, comps) = label(&row);

    let mut pieces: Vec<RowCandidate> = Vec::new();
    for c in &comps {
        // Tight box of the glyph pixels that belong to this row component.
        let (mut x0, mut y0, mut x1, mut y1) = (usize::MAX, usize::MAX, 0usize, 0usize);
        let mut mass = 0.0f32;
        let mut any = false;
        for y in c.min_y..=c.max_y {
            for x in c.min_x..=c.max_x {
                let i = y * row.w + x;
                if labels[i] == c.label && glyph.data[i] {
                    any = true;
                    x0 = x0.min(x);
                    x1 = x1.max(x);
                    y0 = y0.min(y);
                    y1 = y1.max(y);
                    if mask.data[i] {
                        mass += score.data[i];
                    }
                }
            }
        }
        if !any {
            continue;
        }
        let (w, h) = (x1 - x0 + 1, y1 - y0 + 1);
        let hf = h as f32;
        if hf < 0.5 * hgt || hf > 1.8 * hgt {
            continue;
        }
        if (w as f32) < 0.25 * hf || (w as f32) > 14.0 * hf {
            continue;
        }
        pieces.push(RowCandidate { x: x0, y: y0, w, h, mass });
    }

    // Merge pieces of one line.
    pieces.sort_by_key(|p| p.x);
    let mut merged: Vec<RowCandidate> = Vec::new();
    for p in pieces {
        let mut joined = false;
        for m in merged.iter_mut() {
            let overlap = m.bottom().min(p.bottom()) as isize - m.y.max(p.y) as isize;
            let hmin = m.h.min(p.h) as isize;
            let hmax = m.h.max(p.h) as f32;
            let gap = p.x as isize - m.right() as isize;
            if overlap * 2 > hmin && (gap as f32) < 3.0 * hmax {
                let nx0 = m.x.min(p.x);
                let ny0 = m.y.min(p.y);
                let nx1 = m.right().max(p.right());
                let ny1 = m.bottom().max(p.bottom());
                *m = RowCandidate { x: nx0, y: ny0, w: nx1 - nx0, h: ny1 - ny0, mass: m.mass + p.mass };
                joined = true;
                break;
            }
        }
        if !joined {
            merged.push(p);
        }
    }
    merged.retain(|m| {
        let (w, h) = (m.w as f32, m.h as f32);
        w >= 2.5 * h && w <= 14.0 * h && h <= 2.0 * hgt
    });
    merged.sort_by(|a, b| b.mass.partial_cmp(&a.mass).unwrap_or(std::cmp::Ordering::Equal));
    merged.truncate(MAX_ROWS);
    merged
}
