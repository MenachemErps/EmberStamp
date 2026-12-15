//! Read a row of seven-segment date digits.
//!
//! Date backs print each digit as separate dashes (LED) or dots (dot-matrix) with real gaps
//! between them, often slanted. The reader therefore works in four steps:
//!
//! 1. **Straighten**: close the vertical gaps inside each stroke, then pick the shear that makes
//!    the column profile sharpest (vertical strokes stack into the fewest columns).
//! 2. **Characters**: label the marks and join them into characters - marks that overlap
//!    sideways belong together, as do tall strokes that nearly touch - as long as the result
//!    stays about one digit wide. A short mark near the top that is taller than wide and stands
//!    on its own is the year's apostrophe.
//! 3. **Digits by segments**: for each character, measure how much ink lies in each of the seven
//!    segment zones and compare that with the pattern of every digit (the ssocr / PyImageSearch
//!    approach), giving a probability per digit.
//! 4. **Dates only**: instead of reading characters one by one, every way of splitting the digits
//!    into a real camera date layout (`M D 'YY`, `D M 'YY`, `'YY M D`) is scored - digit
//!    probabilities, spacing, where the apostrophe is, stray marks dropped at the ends - and only
//!    valid dates inside the year range are kept. Confidence is the share of the evidence that
//!    agrees with the winning date.

use crate::date_parse::full_year;
use crate::imageops::{close, label, Mask};
use crate::model::{DateOrder, EngineOptions};
use chrono::NaiveDate;

/// Segments lit for each digit: a=top, b=upper right, c=lower right, d=bottom, e=lower left,
/// f=upper left, g=middle.
pub const SEGMENTS: [(char, &str); 10] = [
    ('0', "abcdef"),
    ('1', "bc"),
    ('2', "abdeg"),
    ('3', "abcdg"),
    ('4', "bcfg"),
    ('5', "acdfg"),
    ('6', "acdefg"),
    ('7', "abc"),
    ('8', "abcdefg"),
    ('9', "abcdfg"),
];

/// Where each segment is looked for, as fractions of the character box: (segment, x0, x1, y0, y1).
/// The zones avoid the corners, where horizontal and vertical strokes meet.
const ZONES: [(char, f32, f32, f32, f32); 7] = [
    ('a', 0.30, 0.70, 0.00, 0.17),
    ('d', 0.30, 0.70, 0.83, 1.00),
    ('g', 0.30, 0.70, 0.42, 0.58),
    ('f', 0.00, 0.28, 0.20, 0.40),
    ('b', 0.72, 1.00, 0.20, 0.40),
    ('e', 0.00, 0.28, 0.60, 0.80),
    ('c', 0.72, 1.00, 0.60, 0.80),
];

#[derive(Debug, Clone)]
pub struct CharRead {
    pub ch: char,
    pub confidence: f32,
    /// Runner-up digit (useful when a person checks the reading).
    pub alt: Option<char>,
}

#[derive(Debug, Clone)]
pub struct RowRead {
    /// The date as printed (`12 16 '02`) when one was found, otherwise the raw characters.
    pub text: String,
    /// 0-1: how much of the evidence agrees with this date (0 when no date fits).
    pub confidence: f32,
    pub chars: Vec<CharRead>,
    pub slant: f32,
    /// True when `text` is a valid date layout inside the year range.
    pub is_date: bool,
}

impl RowRead {
    fn empty() -> Self {
        RowRead { text: String::new(), confidence: 0.0, chars: vec![], slant: 0.0, is_date: false }
    }
}

#[derive(Debug, Clone)]
enum Item {
    Digit { x0: usize, x1: usize, probs: [f32; 10] },
    Tick { x0: usize, x1: usize },
}

impl Item {
    fn x0(&self) -> usize {
        match self {
            Item::Digit { x0, .. } | Item::Tick { x0, .. } => *x0,
        }
    }
}

fn pad_mask(m: &Mask, p: usize) -> Mask {
    let mut out = Mask::new(m.w + 2 * p, m.h + 2 * p);
    for y in 0..m.h {
        for x in 0..m.w {
            if m.get(x, y) {
                out.set(x + p, y + p, true);
            }
        }
    }
    out
}

/// Shear the mask horizontally by `s` (pixels per row, measured from the bottom).
fn shear(m: &Mask, s: f32) -> Mask {
    let h = m.h;
    let shifts: Vec<isize> = (0..h).map(|y| (s * (h as f32 - 1.0 - y as f32)).round() as isize).collect();
    let mn = *shifts.iter().min().unwrap_or(&0);
    let mx = *shifts.iter().max().unwrap_or(&0);
    let extra = (mx - mn) as usize;
    let mut out = Mask::new(m.w + extra, h);
    for y in 0..h {
        let off = (shifts[y] - mn) as usize;
        for x in 0..m.w {
            if m.get(x, y) {
                out.set(x + off, y, true);
            }
        }
    }
    out
}

/// Undo italic slant: the shear (-0.4..0.4) that makes the column profile sharpest.
pub fn deslant(m: &Mask) -> (Mask, f32) {
    let mut steps = vec![0.0f32];
    for k in 1..=16 {
        steps.push(0.025 * k as f32);
        steps.push(-0.025 * k as f32);
    }
    let mut best: Option<(f64, f32, Mask)> = None;
    for s in steps {
        let sh = shear(m, s);
        let mut score = 0.0f64;
        for x in 0..sh.w {
            let c = (0..sh.h).filter(|&y| sh.get(x, y)).count() as f64;
            score += c * c;
        }
        let better = match &best {
            None => true,
            Some((b, _, _)) => score > *b * 1.0005,
        };
        if better {
            best = Some((score, s, sh));
        }
    }
    match best {
        Some((_, s, sh)) => (sh, s),
        None => (m.clone(), 0.0),
    }
}

/// The digit band: rows holding at least 12% of the busiest row's ink.
fn band(m: &Mask) -> (usize, usize) {
    let prof: Vec<usize> = (0..m.h).map(|y| (0..m.w).filter(|&x| m.get(x, y)).count()).collect();
    let mx = prof.iter().copied().max().unwrap_or(0);
    if mx == 0 {
        return (0, m.h);
    }
    let lim = 0.12 * mx as f32;
    let on: Vec<usize> = (0..m.h).filter(|&y| prof[y] as f32 >= lim).collect();
    (on[0], on[on.len() - 1] + 1)
}

fn zone_mean(m: &Mask, x0: usize, x1: usize, y0: usize, y1: usize) -> f32 {
    let (x1, y1) = (x1.min(m.w), y1.min(m.h));
    if x0 >= x1 || y0 >= y1 {
        return 0.0;
    }
    let mut on = 0usize;
    for y in y0..y1 {
        for x in x0..x1 {
            on += m.get(x, y) as usize;
        }
    }
    on as f32 / ((x1 - x0) * (y1 - y0)) as f32
}

/// Probability of each digit for the character in columns `x0..x1` of the digit band.
fn digit_probs(m: &Mask, x0: usize, x1: usize, top: usize, bot: usize, hh: f32) -> [f32; 10] {
    let w = x1.saturating_sub(x0);
    if (w as f32) < 0.3 * hh {
        // A narrow full-height mark.
        let mut p = [0.01f32; 10];
        p[1] = 0.9;
        p[7] = 0.04;
        return p;
    }
    let (wf, hf) = (w as f32, (bot - top) as f32);
    let mut fill = [0.0f32; 7];
    for (i, &(_, a, b, c, d)) in ZONES.iter().enumerate() {
        let xa = x0 + (a * wf) as usize;
        let xb = (x0 + (b * wf).ceil() as usize).max(xa + 1);
        let ya = top + (c * hf) as usize;
        let yb = (top + (d * hf).ceil() as usize).max(ya + 1);
        fill[i] = zone_mean(m, xa, xb, ya, yb);
    }
    let mx = fill.iter().copied().fold(0.0f32, f32::max) + 1e-6;
    let v: Vec<f32> = fill.iter().map(|f| (f / (0.55 * mx)).min(1.0)).collect();
    let mut scores = [0.0f32; 10];
    for (di, (_, segs)) in SEGMENTS.iter().enumerate() {
        let mut s = 0.0;
        for (zi, &(seg, ..)) in ZONES.iter().enumerate() {
            s += if segs.contains(seg) { v[zi] } else { 1.0 - v[zi] };
        }
        s /= 7.0;
        if di == 1 && wf > 0.45 * hh {
            s -= 0.15; // a wide character is rarely a 1
        }
        scores[di] = s;
    }
    let mut p = [0.0f32; 10];
    let mut total = 0.0;
    for i in 0..10 {
        p[i] = (18.0 * scores[i]).exp();
        total += p[i];
    }
    for x in p.iter_mut() {
        *x /= total;
    }
    p
}

/// Find the characters (digits and apostrophes) in a row mask.
fn items_of(mask: &Mask) -> (Vec<Item>, f32, f32) {
    let (t0, b0) = band(mask);
    let hh0 = (b0 - t0).max(4) as f32;
    let pad = (hh0 * 0.5) as usize + 2;
    let m = pad_mask(mask, pad);
    let kx = ((0.08 * hh0) as usize).max(1) | 1;
    let ky = ((0.45 * hh0) as usize).max(1) | 1;
    let vc = close(&m, kx, ky);
    let (g, slant) = deslant(&vc);
    let raw = shear(&m, slant);
    let (top, bot) = band(&raw);
    let hh = (bot - top).max(4) as f32;

    let (_, comps) = label(&g);
    let min_area = (0.004 * hh * hh).max(2.0) as usize;
    // (x0, x1, y0, y1) with exclusive ends
    let mut boxes: Vec<[usize; 4]> = comps
        .iter()
        .filter(|c| c.area >= min_area)
        .map(|c| [c.min_x, c.max_x + 1, c.min_y, c.max_y + 1])
        .collect();
    boxes.sort_by_key(|b| b[0]);
    let n = boxes.len();
    let tall: Vec<bool> = boxes.iter().map(|b| (b[3] - b[2]) as f32 >= 0.3 * hh).collect();
    // A short mark taller than wide may be the apostrophe: it only joins what it overlaps.
    let tick: Vec<bool> = boxes
        .iter()
        .zip(tall.iter())
        .map(|(b, &t)| !t && (b[3] - b[2]) as f32 >= 1.4 * (b[1] - b[0]) as f32)
        .collect();
    let mut parent: Vec<usize> = (0..n).collect();
    fn find(parent: &mut [usize], mut i: usize) -> usize {
        while parent[i] != i {
            parent[i] = parent[parent[i]];
            i = parent[i];
        }
        i
    }
    let mut merged: Vec<[usize; 4]> = boxes.clone();
    let tol = 0.2 * hh;
    for i in 0..n {
        for j in (i + 1)..n {
            if boxes[j][0] as f32 > boxes[i][1] as f32 + tol {
                break;
            }
            let (a, b) = (find(&mut parent, i), find(&mut parent, j));
            if a == b {
                continue;
            }
            let (ba, bb) = (merged[a], merged[b]);
            let ov = ba[1].min(bb[1]) as f32 - ba[0].max(bb[0]) as f32;
            let near = if tick[i] || tick[j] {
                ov > 0.0
            } else if tall[i] && tall[j] {
                ov > -0.1 * hh
            } else {
                ov > -0.15 * hh
            };
            let width = (ba[1].max(bb[1]) - ba[0].min(bb[0])) as f32;
            if near && width <= 0.8 * hh {
                parent[b] = a;
                merged[a] = [ba[0].min(bb[0]), ba[1].max(bb[1]), ba[2].min(bb[2]), ba[3].max(bb[3])];
            }
        }
    }
    let mut items = Vec::new();
    for i in 0..n {
        if find(&mut parent, i) != i {
            continue;
        }
        let [x0, x1, y0, y1] = merged[i];
        let (w, eh) = ((x1 - x0) as f32, (y1 - y0) as f32);
        if eh >= 0.4 * hh {
            if w > 1.0 * hh {
                // Two digits that touch: split evenly.
                let k = ((w / (0.72 * hh)).round() as usize).max(2);
                for s in 0..k {
                    let a = x0 + s * (x1 - x0) / k;
                    let b = x0 + (s + 1) * (x1 - x0) / k;
                    items.push(Item::Digit { x0: a, x1: b, probs: digit_probs(&raw, a, b, top, bot, hh) });
                }
            } else {
                items.push(Item::Digit { x0, x1, probs: digit_probs(&raw, x0, x1, top, bot, hh) });
            }
        } else if (y1 as f32) <= top as f32 + 0.5 * hh && w < 0.35 * hh {
            items.push(Item::Tick { x0, x1 });
        }
    }
    items.sort_by_key(|i| i.x0());
    (items, hh, slant)
}

/// Score of the "this row is not a date" alternative (same scale as `Hyp::score`).
const NOT_A_DATE: f32 = -3.0;

#[derive(Debug, Clone)]
struct Hyp {
    score: f32,
    text: String,
    date: NaiveDate,
    chars: Vec<(char, f32)>,
}

#[derive(Clone, Copy, PartialEq)]
enum Layout {
    Mdy,
    Dmy,
    Ymd,
}

/// Every valid date the characters can spell, best first.
fn decode(items: &[Item], hh: f32, opts: &EngineOptions) -> Vec<Hyp> {
    let digs: Vec<(usize, usize, [f32; 10])> = items
        .iter()
        .filter_map(|i| match i {
            Item::Digit { x0, x1, probs } => Some((*x0, *x1, *probs)),
            _ => None,
        })
        .collect();
    let ticks: Vec<(usize, usize)> = items
        .iter()
        .filter_map(|i| match i {
            Item::Tick { x0, x1 } => Some((*x0, *x1)),
            _ => None,
        })
        .collect();
    let n = digs.len();
    let mut out = Vec::new();
    for lo in 0..=n.min(3) {
        let hi_min = lo.max(n.saturating_sub(3));
        for hi in (hi_min..=n).rev() {
            let sub = &digs[lo..hi];
            let m = sub.len();
            if !(4..=6).contains(&m) {
                continue;
            }
            let dropped = (lo + n - hi) as f32;
            // Left edge of each character's cell (a narrow `1` sits at the right of its cell).
            let left: Vec<f32> = sub.iter().map(|d| (d.0 as f32).min(d.1 as f32 - 0.55 * hh)).collect();
            let gaps: Vec<f32> = (0..m - 1).map(|i| left[i + 1] - sub[i].1 as f32).collect();
            // Best three digits for each character.
            let tops: Vec<Vec<(char, f32)>> = sub
                .iter()
                .map(|d| {
                    let mut v: Vec<(char, f32)> = (0..10).map(|k| ((b'0' + k as u8) as char, d.2[k])).collect();
                    v.sort_by(|a, b| b.1.partial_cmp(&a.1).unwrap_or(std::cmp::Ordering::Equal));
                    v.truncate(3);
                    v
                })
                .collect();
            for s0 in 1..=2usize {
                for s1 in 1..=2usize {
                    for s2 in 1..=2usize {
                        if s0 + s1 + s2 != m {
                            continue;
                        }
                        for layout in [Layout::Mdy, Layout::Dmy, Layout::Ymd] {
                            let year_first = layout == Layout::Ymd;
                            if (year_first && s0 != 2) || (!year_first && s2 != 2) {
                                continue;
                            }
                            let (b1, b2) = (s0, s0 + s1);
                            let mut st = 0.0f32;
                            for (gi, &gp) in gaps.iter().enumerate() {
                                let big = gp > 0.42 * hh;
                                let boundary = gi + 1 == b1 || gi + 1 == b2;
                                st += match (boundary, big) {
                                    (true, true) => 0.6,
                                    (true, false) => -0.9,
                                    (false, true) => -1.2,
                                    (false, false) => 0.0,
                                };
                            }
                            let year_x = if year_first { sub[0].0 as f32 } else { sub[b2].0 as f32 };
                            let prev_x = if year_first { f32::MIN } else { sub[b2 - 1].1 as f32 };
                            let fits = |t: &(usize, usize)| prev_x - 2.0 <= t.0 as f32 && t.1 as f32 <= year_x + 2.0;
                            let q_ok = ticks.iter().any(fits);
                            let q_bad = ticks.iter().filter(|t| !fits(*t)).count() as f32;
                            st += if q_ok { 1.0 } else { -0.3 };
                            st -= 0.8 * q_bad + 1.0 * dropped;
                            let order_pen = match (opts.date_order, layout) {
                                (DateOrder::Auto, Layout::Dmy) => 0.35,
                                (DateOrder::Auto, _) => 0.0,
                                (DateOrder::Mdy, Layout::Mdy) | (DateOrder::Dmy, Layout::Dmy) | (DateOrder::Ymd, Layout::Ymd) => 0.0,
                                _ => 0.35,
                            };
                            // All combinations of each character's top three digits.
                            let mut idx = vec![0usize; m];
                            loop {
                                let chars: Vec<(char, f32)> = (0..m).map(|i| tops[i][idx[i]]).collect();
                                let ds: String = chars.iter().map(|c| c.0).collect();
                                let mut lp: f32 = chars.iter().map(|c| (c.1 + 1e-9).ln()).sum();
                                let g = [&ds[..b1], &ds[b1..b2], &ds[b2..]];
                                let (yy, mm, dd) = match layout {
                                    Layout::Ymd => (g[0], g[1], g[2]),
                                    Layout::Mdy => (g[2], g[0], g[1]),
                                    Layout::Dmy => (g[2], g[1], g[0]),
                                };
                                if (mm.len() == 2 && mm.starts_with('0')) || (dd.len() == 2 && dd.starts_with('0')) {
                                    lp -= 0.5;
                                }
                                if let Some(year) = full_year(yy, opts.min_year, opts.max_year) {
                                    let (mo, da) = (mm.parse::<u32>().unwrap_or(0), dd.parse::<u32>().unwrap_or(0));
                                    if let Some(date) = NaiveDate::from_ymd_opt(year, mo, da) {
                                        let text = if year_first {
                                            format!("'{} {} {}", g[0], g[1], g[2])
                                        } else {
                                            format!("{} {} '{}", g[0], g[1], g[2])
                                        };
                                        out.push(Hyp { score: lp + st - order_pen, text, date, chars });
                                    }
                                }
                                // next combination
                                let mut k = 0;
                                while k < m {
                                    idx[k] += 1;
                                    if idx[k] < tops[k].len() {
                                        break;
                                    }
                                    idx[k] = 0;
                                    k += 1;
                                }
                                if k == m {
                                    break;
                                }
                            }
                        }
                    }
                }
            }
        }
    }
    out.sort_by(|a, b| b.score.partial_cmp(&a.score).unwrap_or(std::cmp::Ordering::Equal));
    out
}

/// Read a binarised stamp row, keeping only readings that are real dates under `opts`.
pub fn read_row_opts(mask: &Mask, _row_h: usize, opts: &EngineOptions) -> RowRead {
    if mask.w < 4 || mask.h < 4 || mask.count() == 0 {
        return RowRead::empty();
    }
    let (items, hh, slant) = items_of(mask);
    if items.is_empty() {
        return RowRead::empty();
    }
    let hyps = decode(&items, hh, opts);
    let Some(best) = hyps.first() else {
        // No date fits: report what the characters look like, with no confidence.
        let mut text = String::new();
        let mut chars = Vec::new();
        let mut prev_end: Option<usize> = None;
        for it in &items {
            if let Some(pe) = prev_end {
                if (it.x0() as f32 - pe as f32) > 0.42 * hh && !text.ends_with('\'') {
                    text.push(' ');
                }
            }
            match it {
                Item::Tick { x1, .. } => {
                    text.push('\'');
                    prev_end = Some(*x1);
                }
                Item::Digit { x1, probs, .. } => {
                    let (k, p) = probs
                        .iter()
                        .enumerate()
                        .fold((0usize, 0.0f32), |acc, (i, &p)| if p > acc.1 { (i, p) } else { acc });
                    let ch = (b'0' + k as u8) as char;
                    text.push(ch);
                    chars.push(CharRead { ch, confidence: p, alt: None });
                    prev_end = Some(*x1);
                }
            }
        }
        return RowRead { text, confidence: 0.0, chars, slant, is_date: false };
    };
    // Share of the evidence that agrees with the winning date.
    // "Not a date at all" competes with a fixed score, so a row that fits no layout well (a
    // fence, blinds) gets low confidence even when it can be forced into some date.
    let mx = best.score;
    let (mut total, mut same) = ((NOT_A_DATE - mx).exp(), 0.0f32);
    for h in &hyps {
        let w = (h.score - mx).exp();
        total += w;
        if h.date == best.date {
            same += w;
        }
    }
    let post = if total > 0.0 { same / total } else { 0.0 };
    let chars = best.chars.iter().map(|&(ch, p)| CharRead { ch, confidence: p, alt: None }).collect();
    RowRead { text: best.text.clone(), confidence: post.powf(0.7), chars, slant, is_date: true }
}

/// Read a binarised stamp row with the default year range and date order.
pub fn read_row(mask: &Mask, row_h: usize) -> RowRead {
    read_row_opts(mask, row_h, &EngineOptions::default())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Clone, Copy, PartialEq)]
    enum Style {
        Dash,
        Dot,
    }

    struct Rng(u64);
    impl Rng {
        fn below(&mut self, n: usize) -> usize {
            self.0 = self.0.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
            ((self.0 >> 33) as usize) % n.max(1)
        }
    }

    /// Draw a date the way date backs do: segments as dashes (with a gap of `gapf` x height at
    /// their ends) or as rows of dots, optionally slanted, with a few random specks.
    fn draw(text: &str, h: usize, slant: f32, style: Style, gapf: f32, thick: f32, specks: usize, seed: u64) -> Mask {
        let w = (h as f32 * 0.6) as usize;
        let t = ((h as f32 * thick) as usize).max(2);
        let d = (h as f32 * gapf) as usize;
        let dh = ((d as f32 * 0.4) as usize).max(1);
        let pitch = (h as f32 * 0.78) as usize;
        let sp = (h as f32 * 0.7) as usize;
        let total = text.len() * (pitch + sp) + h * 3;
        let hgt = h + 12;
        let mut m = Mask::new(total, hgt);
        let y0 = 6usize;
        let fill = |m: &mut Mask, x0: usize, ya: usize, x1: usize, yb: usize| {
            for y in ya..yb.min(hgt) {
                let off = (slant * (y0 + h).saturating_sub(y) as f32) as usize;
                for x in (x0 + off)..(x1 + off).min(total) {
                    m.set(x, y, true);
                }
            }
        };
        let seg = |m: &mut Mask, x0: usize, ya: usize, x1: usize, yb: usize, horiz: bool| {
            if style == Style::Dot {
                let r = (t / 2).max(1);
                for k in 0..4 {
                    if horiz {
                        let cx = x0 + r + k * (x1 - x0 - 2 * r) / 3;
                        fill(m, cx - r, ya, cx + r + 1, yb);
                    } else {
                        let cy = ya + r + k * (yb - ya - 2 * r) / 3;
                        fill(m, x0, cy - r, x1, cy + r + 1);
                    }
                }
            } else {
                fill(m, x0, ya, x1, yb);
            }
        };
        let mut x = h / 2;
        for ch in text.chars() {
            if ch == ' ' {
                x += sp + w - pitch;
                continue;
            }
            if ch == '\'' {
                fill(&mut m, x, y0, x + t, y0 + (h as f32 * 0.28) as usize);
                x += t + (h as f32 * 0.2) as usize;
                continue;
            }
            let segs = SEGMENTS.iter().find(|(c, _)| *c == ch).map(|(_, s)| *s).unwrap_or("");
            let (mid, y1) = (y0 + h / 2, y0 + h);
            for s in segs.chars() {
                match s {
                    'a' => seg(&mut m, x + dh, y0, x + w - dh, y0 + t, true),
                    'd' => seg(&mut m, x + dh, y1 - t, x + w - dh, y1, true),
                    'g' => seg(&mut m, x + dh, mid - t / 2, x + w - dh, mid + t / 2 + 1, true),
                    'f' => seg(&mut m, x, y0 + d / 2, x + t, mid - d / 2, false),
                    'e' => seg(&mut m, x, mid + d / 2, x + t, y1 - d / 2, false),
                    'b' => seg(&mut m, x + w - t, y0 + d / 2, x + w, mid - d / 2, false),
                    'c' => seg(&mut m, x + w - t, mid + d / 2, x + w, y1 - d / 2, false),
                    _ => {}
                }
            }
            x += pitch;
        }
        let mut rng = Rng(seed);
        for _ in 0..specks {
            let (sx, sy) = (rng.below(total - 3), rng.below(hgt - 3));
            for yy in sy..sy + 2 {
                for xx in sx..sx + 2 {
                    m.set(xx, yy, true);
                }
            }
        }
        m
    }

    const CASES: [&str; 12] = [
        "12 16 '02", "2 1 '03", "12 29 '02", "3 9 '00", "2 18 '99", "'98 7 15",
        "6 4 '99", "10 30 '00", "'05 2 28", "7 15 '98", "4 27 '87", "9 8 '95",
    ];

    fn sweep(style: Style) -> (usize, usize, Vec<String>) {
        let (mut ok, mut total, mut bad) = (0, 0, Vec::new());
        let mut seed = 1u64;
        for &h in &[28usize, 40, 60] {
            for &gap in &[0.12f32, 0.24] {
                for &slant in &[0.0f32, 0.2] {
                    for text in CASES {
                        seed += 1;
                        let m = draw(text, h, slant, style, gap, 0.14, 3, seed);
                        let r = read_row(&m, m.h);
                        total += 1;
                        if r.text.replace(' ', "") == text.replace(' ', "") {
                            ok += 1;
                        } else {
                            bad.push(format!("h{h} gap{gap} slant{slant} {text:?} -> {:?} ({:.2})", r.text, r.confidence));
                        }
                    }
                }
            }
        }
        (ok, total, bad)
    }

    #[test]
    fn reads_dashed_led_dates() {
        let (ok, total, bad) = sweep(Style::Dash);
        assert!(ok * 100 >= total * 92, "{ok}/{total}\n{}", bad.join("\n"));
    }

    #[test]
    fn reads_dot_matrix_dates() {
        let (ok, total, bad) = sweep(Style::Dot);
        assert!(ok * 100 >= total * 88, "{ok}/{total}\n{}", bad.join("\n"));
    }

    #[test]
    fn stray_marks_do_not_become_apostrophes() {
        let m = draw("12 16 '02", 40, 0.0, Style::Dash, 0.24, 0.14, 5, 99);
        let r = read_row(&m, m.h);
        assert_eq!(r.text, "12 16 '02");
        assert!(r.is_date);
    }

    #[test]
    fn nonsense_is_not_a_date() {
        // A fence: evenly spaced bars.
        let mut m = Mask::new(300, 50);
        for k in 0..12 {
            for y in 5..45 {
                for x in (10 + k * 24)..(14 + k * 24) {
                    m.set(x, y, true);
                }
            }
        }
        let r = read_row(&m, 50);
        assert!(!r.is_date || r.confidence < 0.6, "fence read as {:?} ({})", r.text, r.confidence);
    }

    #[test]
    fn deslant_finds_italic_angle() {
        let m = draw("88 88", 40, 0.2, Style::Dash, 0.0, 0.14, 0, 1);
        let (_, s) = deslant(&m);
        assert!((s + 0.2).abs() <= 0.051, "slant {s}");
    }
}
