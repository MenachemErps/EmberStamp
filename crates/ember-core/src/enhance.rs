//! Enhanced read: an OPTIONAL fallback for faint or dotted stamps.
//!
//! Some stamps are faint LED dots on a busy background (a skin-coloured hand, a red object, a pale
//! reflection) and the reader sees nothing. A **brightened copy** of just the stamp box - the background
//! flattened and the stamp's own colour boosted - is sometimes much easier to read. This module makes
//! those copies ("variants") and reads them with the same trained reader.
//!
//! It is only ever a fallback, never the first try, and never trusted on its own: whoever calls it
//! (see [`crate::boost`]) only does so when the setting is on and the normal read could not finish, and a
//! date that came only from a brightened copy is always offered for review (`Status::Check`), never
//! accepted. The brightened pixels are only ever shown to the reader; they are never saved anywhere.
//!
//! Everything here is pure (no I/O) and works on the small stamp box only.
//!
//! The trained reader reads **colour** pixels and was trained on warm stamps on varied backgrounds, so a
//! variant is drawn as orange on near-black ([`Render::OrangeOnDark`]) rather than as a grey picture it
//! has never seen. That this suits the reader is a hypothesis: `examples/enhance_eval.rs` compares it
//! with [`Render::Gray`] on real crops.
//!
//! **Two sizes of fallback.** [`read_box`] tries the four copies above (at most 120 ms) and is what the scan uses.
//! [`read_box_thorough`] is for the "Try brightened read" button, where you are waiting for one answer and a few
//! seconds are fine: it also tries a "lab" of about 78 recipes - the stamp's colour as black and white or white on
//! black, hue and saturation maps, a flat-field (the local background taken away), local contrast, hard black and white
//! masks (thin and thick), the dots smeared together, brighter and darker curves, the stamp redrawn in yellow or
//! red, and colour pictures with their levels stretched - and the same recipes again with a tighter and a wider margin
//! round the box. Every one is a HYPOTHESIS about what the reader finds easy; nobody has measured which help on real
//! stamps. The answer is the date most recipes agree on, the number that agree is reported, and a date found this way
//! always waits for you to check it.

use crate::diag;
use crate::engine::upright_crop;
use crate::imageops::{top_hat, Plane};
use crate::model::{norm_rotation, Corner, EngineOptions, Reading, Rect};
use crate::stampnet;
use image::{imageops::FilterType, RgbImage};
use std::cmp::Ordering;
use std::time::Instant;

/// The brightened copies, in the order they are tried. The order is provisional: it follows the brief and
/// has not been checked against real crops yet (see `examples/enhance_eval.rs`).
pub const VARIANTS: [Variant; 4] = [Variant::InkAxis, Variant::InkAxisTophat, Variant::RedMinusBlue, Variant::Red];

/// How a variant is drawn for the reader.
pub const RENDER: Render = Render::OrangeOnDark;

/// A box this small in either direction has nothing to enhance.
const MIN_SIDE: usize = 4;
/// A flat box (the stretched range is under this, on a 0-255 scale) has nothing to enhance.
const MIN_SPREAD: f32 = 8.0;
/// The stamp colour must differ from the background by at least this much (0-255 scale).
const MIN_AXIS: f32 = 12.0;
/// Boxes bigger than this are shrunk first. The reader squeezes every crop to 32 pixels high anyway, so
/// this changes nothing it sees, and it keeps the work small on a 1200 dpi scan.
const MAX_H: u32 = 96;
const MAX_W: u32 = 768;
/// Hard cap on the time spent on one box: no further variant is started after this many milliseconds.
const MAX_BOX_MS: u128 = 120;
/// The reading's confidence is never reported above this: a brightened read is never a sure one.
const CONFIDENCE_CAP: f32 = 0.5;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Variant {
    /// The box's own stamp colour direction (works for red, orange, yellow or green stamps).
    InkAxis,
    /// [`Variant::InkAxis`], then only the thin dotted strokes kept (drops big pale or coloured shapes).
    InkAxisTophat,
    /// Red minus blue. Good for red, orange and yellow LEDs; useless for green ones.
    RedMinusBlue,
    /// The red channel.
    Red,
}

impl Variant {
    pub fn name(self) -> &'static str {
        match self {
            Variant::InkAxis => "ink_axis",
            Variant::InkAxisTophat => "ink_axis_tophat",
            Variant::RedMinusBlue => "red_minus_blue",
            Variant::Red => "red",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Render {
    /// Orange on near-black: what the reader was trained on.
    OrangeOnDark,
    /// Plain grey.
    Gray,
}

// ------------------------------------------------------------------------------------------ the maps

fn sorted_copy(x: &[f32]) -> Vec<f32> {
    let mut v = x.to_vec();
    v.sort_by(|a, b| a.partial_cmp(b).unwrap_or(Ordering::Equal));
    v
}

fn percentile_sorted(sorted: &[f32], p: f32) -> f32 {
    let n = sorted.len();
    if n == 0 {
        return 0.0;
    }
    let i = (((n - 1) as f32) * p).round() as usize;
    sorted[i.min(n - 1)]
}

/// Robust percentile stretch to 0..1 (p2 to p99.5). `None` for a flat map: nothing to enhance.
fn stretch(x: &[f32]) -> Option<Vec<f32>> {
    if x.is_empty() || x.iter().any(|v| !v.is_finite()) {
        return None;
    }
    let s = sorted_copy(x);
    let lo = percentile_sorted(&s, 0.02);
    let hi = percentile_sorted(&s, 0.995);
    if hi - lo < MIN_SPREAD {
        return None;
    }
    Some(x.iter().map(|v| ((v - lo) / (hi - lo)).clamp(0.0, 1.0)).collect())
}

/// Top-hat size: about a quarter of the digit height (the box height), odd, at least 3.
fn kernel(box_h: usize) -> usize {
    (((box_h as f32) / 4.0).round() as usize).max(3) | 1
}

/// [`kernel`], but never bigger than the crop itself (a narrow crop must not be asked for a window wider
/// than it is), and still odd.
fn kernel_for(w: usize, h: usize) -> usize {
    let mut k = kernel(h).min(w).min(h);
    if k % 2 == 0 {
        k -= 1;
    }
    k.max(1)
}

fn luminance(img: &RgbImage) -> Plane {
    let (w, h) = (img.width() as usize, img.height() as usize);
    let mut l = Plane::new(w, h);
    for (i, p) in img.as_raw().chunks_exact(3).enumerate() {
        l.data[i] = 0.299 * p[0] as f32 + 0.587 * p[1] as f32 + 0.114 * p[2] as f32;
    }
    l
}

/// Each pixel's position along this box's own "stamp colour minus background colour" direction.
/// The stamp is taken to be the top 4% of the luminance top-hat (the thin bright things), the background
/// the pixels under its median. `None` when the box has no thin bright things or the two colours are
/// too alike.
fn ink_axis_raw(img: &RgbImage) -> Option<Vec<f32>> {
    let (w, h) = (img.width() as usize, img.height() as usize);
    let n = w * h;
    let t = top_hat(&luminance(img), kernel_for(w, h));
    let sorted = sorted_copy(&t.data);
    let thr = percentile_sorted(&sorted, 0.96);
    if !(thr > 0.0) {
        return None;
    }
    let med = percentile_sorted(&sorted, 0.5);
    let raw = img.as_raw();
    let mean = |pred: &dyn Fn(f32) -> bool| -> Option<[f64; 3]> {
        let (mut s, mut c) = ([0f64; 3], 0usize);
        for i in 0..n {
            if pred(t.data[i]) {
                for k in 0..3 {
                    s[k] += raw[i * 3 + k] as f64;
                }
                c += 1;
            }
        }
        if c == 0 {
            None
        } else {
            Some([s[0] / c as f64, s[1] / c as f64, s[2] / c as f64])
        }
    };
    let ink = mean(&|v| v >= thr)?;
    let bg = mean(&|v| v < med).or_else(|| mean(&|v| v <= med))?;
    let d = [ink[0] - bg[0], ink[1] - bg[1], ink[2] - bg[2]];
    let norm = (d[0] * d[0] + d[1] * d[1] + d[2] * d[2]).sqrt();
    if !(norm >= MIN_AXIS as f64) {
        return None;
    }
    let u = [d[0] / norm, d[1] / norm, d[2] / norm];
    let mut x = Vec::with_capacity(n);
    for i in 0..n {
        let mut v = 0f64;
        for k in 0..3 {
            v += (raw[i * 3 + k] as f64 - bg[k]) * u[k];
        }
        x.push(v as f32);
    }
    Some(x)
}

/// The stretched 0..1 map of a variant (1 = most stamp-like), one value per pixel, row by row.
pub fn variant_map(v: Variant, img: &RgbImage) -> Option<Vec<f32>> {
    let (w, h) = (img.width() as usize, img.height() as usize);
    if w < MIN_SIDE || h < MIN_SIDE {
        return None;
    }
    match v {
        Variant::InkAxis => stretch(&ink_axis_raw(img)?),
        Variant::InkAxisTophat => {
            let x = ink_axis_raw(img)?;
            let lowest = x.iter().copied().fold(f32::INFINITY, f32::min);
            let mut p = Plane::new(w, h);
            for i in 0..x.len() {
                p.data[i] = x[i] - lowest;
            }
            stretch(&top_hat(&p, kernel_for(w, h)).data)
        }
        Variant::RedMinusBlue => {
            let x: Vec<f32> = img.as_raw().chunks_exact(3).map(|p| p[0] as f32 - p[2] as f32).collect();
            stretch(&x)
        }
        Variant::Red => {
            let x: Vec<f32> = img.as_raw().chunks_exact(3).map(|p| p[0] as f32).collect();
            stretch(&x)
        }
    }
}

/// Draw a 0..1 map as a picture. Orange on near-black has a small floor so the background is not pure black.
fn render_map(v: &[f32], w: u32, h: u32, render: Render) -> RgbImage {
    RgbImage::from_fn(w, h, |x, y| {
        let m = v[y as usize * w as usize + x as usize].clamp(0.0, 1.0);
        let c = |k: f32, floor: f32| (k * m + floor).round().clamp(0.0, 255.0) as u8;
        match render {
            Render::OrangeOnDark => image::Rgb([c(255.0, 6.0), c(150.0, 6.0), c(45.0, 6.0)]),
            Render::Gray => {
                let g = c(255.0, 0.0);
                image::Rgb([g, g, g])
            }
        }
    })
}

/// One brightened copy of an upright crop: same size as the crop. `None` when the variant can do nothing
/// useful (flat, empty, too small).
pub fn apply(variant: Variant, img: &RgbImage, render: Render) -> Option<RgbImage> {
    let m = variant_map(variant, img)?;
    Some(render_map(&m, img.width(), img.height(), render))
}

// ------------------------------------------------------------------------------------------ reading

/// What the reader made of one brightened copy.
#[derive(Debug, Clone)]
pub struct VariantRead {
    pub variant: Variant,
    pub text: String,
    /// `YYYY-MM-DD`, only when the text is a valid date inside the year range.
    pub date: Option<String>,
    pub order: Option<String>,
    pub alternatives: Vec<String>,
    pub confidence: f32,
}

fn year_ok(date: &str, opts: &EngineOptions) -> bool {
    date.get(0..4).and_then(|y| y.parse::<i32>().ok()).map_or(false, |y| y >= opts.min_year && y <= opts.max_year)
}

/// Read every variant of an upright crop (stopping early if the time cap is reached).
pub fn read_variants(img: &RgbImage, opts: &EngineOptions, render: Render) -> Vec<VariantRead> {
    read_variants_with(img, opts, render, Some(MAX_BOX_MS))
}

/// [`read_variants`] with the time cap chosen by the caller (`None` = no cap, for the evaluation example,
/// which must read every variant). Variants that cannot be made, or that the reader returns nothing for,
/// are left out.
pub fn read_variants_with(img: &RgbImage, opts: &EngineOptions, render: Render, cap_ms: Option<u128>) -> Vec<VariantRead> {
    let started = Instant::now();
    let mut out = Vec::new();
    for v in VARIANTS {
        if cap_ms.map_or(false, |cap| started.elapsed().as_millis() > cap) {
            break;
        }
        let Some(e) = apply(v, img, render) else { continue };
        let Some(nr) = stampnet::read(&e, opts) else { continue };
        let first = nr.dates.first();
        let date = first.map(|d| d.date.format("%Y-%m-%d").to_string()).filter(|d| year_ok(d, opts));
        let (order, alternatives) = match (&date, first) {
            (Some(_), Some(f)) => (
                Some(f.order.to_string()),
                nr.dates.iter().skip(1).take(3).map(|d| d.date.format("%Y-%m-%d").to_string()).collect(),
            ),
            _ => (None, Vec::new()),
        };
        out.push(VariantRead { variant: v, text: nr.text.clone(), date, order, alternatives, confidence: nr.confidence });
    }
    out
}

/// The date most variants agree on; on a tie, the one the reader was surest of. Only valid dates vote.
pub fn vote(reads: &[VariantRead]) -> Option<VariantRead> {
    let mut winner: Option<(usize, f32, usize)> = None;
    for (i, r) in reads.iter().enumerate() {
        let Some(d) = r.date.as_deref() else { continue };
        let (mut count, mut top) = (0usize, i);
        for (j, o) in reads.iter().enumerate() {
            if o.date.as_deref() == Some(d) {
                count += 1;
                if o.confidence > reads[top].confidence {
                    top = j;
                }
            }
        }
        let conf = reads[top].confidence;
        let better = match winner {
            None => true,
            Some((c, cf, _)) => count > c || (count == c && conf > cf),
        };
        if better {
            winner = Some((count, conf, top));
        }
    }
    winner.map(|(_, _, i)| reads[i].clone())
}

/// Shrink a box that is bigger than it needs to be (the reader squeezes everything to 32 pixels high).
fn capped(img: RgbImage) -> RgbImage {
    let (w, h) = img.dimensions();
    if w == 0 || h == 0 {
        return img;
    }
    let s = (MAX_H as f32 / h as f32).min(MAX_W as f32 / w as f32);
    if s >= 1.0 {
        return img;
    }
    let nw = ((w as f32 * s).round() as u32).max(1);
    let nh = ((h as f32 * s).round() as u32).max(1);
    image::imageops::resize(&img, nw, nh, FilterType::Triangle)
}

/// Read a brightened copy of the stamp box `stamp` (full-scan pixels; the box the reader found or you
/// drew) turned `rotation` to be upright. The copy gets a small margin round the box, like a normal read.
///
/// Returns the reading (confidence capped at 0.5, `corner` = `Custom` for the caller to change) and the
/// name of the variant that won the vote. `None` when the trained reader is not bundled or no variant gave
/// a valid date. It runs whatever the setting says: the callers decide when it may be used.
pub fn read_box(img: &RgbImage, stamp: Rect, rotation: u16, opts: &EngineOptions) -> Option<(Reading, &'static str)> {
    if !stampnet::available() {
        return None;
    }
    let started = Instant::now();
    let stamp = stamp.clamp_to(img.width(), img.height());
    if stamp.w < 8 || stamp.h < 8 {
        return None;
    }
    // Half a digit height each side, whichever way the box is turned.
    let pad = ((stamp.w.min(stamp.h) as f32) * 0.5).round() as u32;
    let padded = Rect::new(stamp.x.saturating_sub(pad), stamp.y.saturating_sub(pad), stamp.w + 2 * pad, stamp.h + 2 * pad)
        .clamp_to(img.width(), img.height());
    let crop = capped(upright_crop(img, padded, rotation));
    let reads = read_variants(&crop, opts, RENDER);
    let tried = reads.len();
    let win = vote(&reads);
    diag::note(diag::BASIC, || {
        let per: Vec<String> = reads
            .iter()
            .map(|r| format!("{} {:?} -> {}", r.variant.name(), r.text, r.date.as_deref().unwrap_or("no date")))
            .collect();
        format!(
            "  brightened read of box {} ({} variants read, {} ms): {}",
            diag::rect_text(stamp),
            tried,
            started.elapsed().as_millis(),
            if per.is_empty() { "no variant could be made".to_string() } else { per.join("; ") }
        )
    });
    let win = win?;
    let date = win.date.clone()?;
    let reading = Reading {
        text: win.text.clone(),
        date: Some(date),
        order: win.order.clone(),
        alternatives: win.alternatives.clone(),
        confidence: win.confidence.min(CONFIDENCE_CAP),
        strength: 0.0,
        corner: Corner::Custom,
        stamp,
        rotation: norm_rotation(rotation as i32),
    };
    Some((reading, win.variant.name()))
}

// ------------------------------------------------------------------------------------------ the lab
//
// More ways to make the box easy to read, for the explicit "Try brightened read" button. A recipe is a SOURCE (what
// is taken from the box: a colour map, the local contrast, ...) then a POST step (a curve, a blur, a hard mask) then a
// LOOK (how it is drawn for the reader: orange on dark like the reader's training stamps, white on black, black on
// white, yellow, red); or a COLOUR picture (the box itself with its levels stretched). None of these has been measured on
// real stamps: they are hypotheses, tried together, and the date most of them agree on wins.

/// What is taken from the box.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Source {
    /// One of the four copies the scan uses.
    Existing(Variant),
    /// How colourful each pixel is, relative to its brightness (a faint orange on grey stands out).
    Saturation,
    /// Brightest channel minus darkest channel.
    Chroma,
    /// How close the hue is to red-orange-yellow, times how colourful and bright it is.
    WarmHue,
    /// (red + green) / 2 minus blue: yellow and orange up, grey and blue down.
    YellowMinusBlue,
    /// 255 minus the blue channel: warm stamps are dark in blue.
    InvBlue,
    /// The brightness minus its own blurred background: dots on any background, whatever its shade.
    FlatField,
    /// The brightness as a score against its neighbourhood (mean and spread): local contrast.
    LocalNorm,
}

impl Source {
    fn name(self) -> &'static str {
        match self {
            Source::Existing(v) => v.name(),
            Source::Saturation => "saturation",
            Source::Chroma => "chroma",
            Source::WarmHue => "warm_hue",
            Source::YellowMinusBlue => "yellow_minus_blue",
            Source::InvBlue => "inverted_blue",
            Source::FlatField => "flat_field",
            Source::LocalNorm => "local_norm",
        }
    }
}

/// What is done to the 0..1 map before it is drawn.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Post {
    Plain,
    /// Square root: faint things come up.
    Brighter,
    /// Squared: only the strong things stay.
    Darker,
    /// A one-pixel blur, then stretched again: separate dots run together into strokes.
    Merge,
    /// Hard black and white at the level that best separates the two (Otsu's method).
    Mask,
    /// The mask with every white pixel grown by one: thin strokes thicker.
    MaskThick,
}

impl Post {
    fn name(self) -> &'static str {
        match self {
            Post::Plain => "plain",
            Post::Brighter => "brighter",
            Post::Darker => "darker",
            Post::Merge => "merged_dots",
            Post::Mask => "mask",
            Post::MaskThick => "thick_mask",
        }
    }
}

/// How a map is drawn for the reader.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Look {
    /// Orange on near-black: what the reader's training stamps look like.
    Orange,
    Yellow,
    Red,
    /// Plain black and white, the stamp white.
    WhiteOnBlack,
    /// Plain black and white, the stamp black (like printed text).
    BlackOnWhite,
}

impl Look {
    fn name(self) -> &'static str {
        match self {
            Look::Orange => "orange",
            Look::Yellow => "yellow",
            Look::Red => "red",
            Look::WhiteOnBlack => "white_on_black",
            Look::BlackOnWhite => "black_on_white",
        }
    }
}

/// A colour picture of the box itself, with its levels changed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Colour {
    /// Each colour channel stretched on its own to the full range.
    AutoLevels,
    /// The same, then a curve that lifts the dark parts.
    AutoLevelsBright,
    /// Colours pushed away from grey more than twice, then stretched.
    Saturated,
    /// Each channel minus its own blurred background, then stretched.
    FlatFieldColour,
}

impl Colour {
    fn name(self) -> &'static str {
        match self {
            Colour::AutoLevels => "auto_levels",
            Colour::AutoLevelsBright => "auto_levels_bright",
            Colour::Saturated => "saturated",
            Colour::FlatFieldColour => "flat_field_colour",
        }
    }
}

/// One way to make a copy of the box.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Recipe {
    Map(Source, Post, Look),
    Colour(Colour),
}

impl Recipe {
    pub fn name(self) -> String {
        match self {
            Recipe::Map(s, p, l) => format!("{}+{}+{}", s.name(), p.name(), l.name()),
            Recipe::Colour(c) => format!("colour:{}", c.name()),
        }
    }
}

/// The recipes, most likely first (the first four are exactly the copies the scan uses). The first
/// [`OTHER_MARGIN_RECIPES`] are also tried with a tighter and a wider margin round the box.
pub fn thorough_recipes() -> Vec<Recipe> {
    let four = [
        Source::Existing(Variant::InkAxis),
        Source::Existing(Variant::InkAxisTophat),
        Source::Existing(Variant::RedMinusBlue),
        Source::Existing(Variant::Red),
    ];
    let all = [
        four[0],
        four[1],
        four[2],
        four[3],
        Source::Saturation,
        Source::Chroma,
        Source::WarmHue,
        Source::YellowMinusBlue,
        Source::InvBlue,
        Source::FlatField,
        Source::LocalNorm,
    ];
    let core = [four[0], four[1], four[2], Source::WarmHue, Source::FlatField];
    let mut r: Vec<Recipe> = Vec::new();
    // the four copies the scan uses
    for s in four {
        r.push(Recipe::Map(s, Post::Plain, Look::Orange));
    }
    // every other source, drawn the same way
    for s in all.iter().skip(4) {
        r.push(Recipe::Map(*s, Post::Plain, Look::Orange));
    }
    // black and white
    for s in all {
        r.push(Recipe::Map(s, Post::Plain, Look::WhiteOnBlack));
    }
    // dark stamp on white
    for s in [four[0], four[1], Source::WarmHue, Source::FlatField, Source::LocalNorm, Source::Saturation] {
        r.push(Recipe::Map(s, Post::Plain, Look::BlackOnWhite));
    }
    // dots run together, hard masks, thick masks - in orange and in black and white
    for p in [Post::Merge, Post::Mask, Post::MaskThick] {
        for l in [Look::Orange, Look::WhiteOnBlack] {
            for s in core {
                r.push(Recipe::Map(s, p, l));
            }
        }
    }
    // brighter and darker curves
    for p in [Post::Brighter, Post::Darker] {
        for s in [four[0], four[1], four[2], Source::WarmHue] {
            r.push(Recipe::Map(s, p, Look::Orange));
        }
    }
    // the stamp redrawn in other colours the reader was taught
    for l in [Look::Yellow, Look::Red] {
        for s in [four[0], four[1], four[2], Source::WarmHue] {
            r.push(Recipe::Map(s, Post::Plain, l));
        }
    }
    // colour pictures
    for c in [Colour::AutoLevels, Colour::AutoLevelsBright, Colour::Saturated, Colour::FlatFieldColour] {
        r.push(Recipe::Colour(c));
    }
    r
}

// ---- small image tools (own copies, so nothing here depends on code that is not in this file)

/// One pass of a box blur, along rows or down columns, with the edges repeated.
fn blur_1d(src: &[f32], w: usize, h: usize, r: usize, along_rows: bool) -> Vec<f32> {
    let mut out = vec![0f32; src.len()];
    if w == 0 || h == 0 {
        return out;
    }
    if along_rows {
        for y in 0..h {
            for x in 0..w {
                let lo = x.saturating_sub(r);
                let hi = (x + r).min(w - 1);
                let mut s = 0f32;
                for xx in lo..=hi {
                    s += src[y * w + xx];
                }
                out[y * w + x] = s / (hi - lo + 1) as f32;
            }
        }
    } else {
        for y in 0..h {
            let lo = y.saturating_sub(r);
            let hi = (y + r).min(h - 1);
            for x in 0..w {
                let mut s = 0f32;
                for yy in lo..=hi {
                    s += src[yy * w + x];
                }
                out[y * w + x] = s / (hi - lo + 1) as f32;
            }
        }
    }
    out
}

/// A square box blur of radius `r` (r = 0 leaves it as it is).
fn box_blur(src: &[f32], w: usize, h: usize, r: usize) -> Vec<f32> {
    if r == 0 || w == 0 || h == 0 {
        return src.to_vec();
    }
    let across = blur_1d(src, w, h, r, true);
    blur_1d(&across, w, h, r, false)
}

/// Every pixel becomes the largest of itself and its eight neighbours.
fn dilate(m: &[f32], w: usize, h: usize) -> Vec<f32> {
    let mut out = m.to_vec();
    for y in 0..h {
        for x in 0..w {
            let mut best = 0f32;
            for yy in y.saturating_sub(1)..(y + 2).min(h) {
                for xx in x.saturating_sub(1)..(x + 2).min(w) {
                    best = best.max(m[yy * w + xx]);
                }
            }
            out[y * w + x] = best;
        }
    }
    out
}

/// The level (0..1) that best splits a 0..1 map into dark and bright (Otsu's method). A value above it is "ink".
fn otsu(m: &[f32]) -> f32 {
    let mut hist = [0f64; 256];
    for v in m {
        hist[(v.clamp(0.0, 1.0) * 255.0).round() as usize] += 1.0;
    }
    let total = m.len() as f64;
    if total == 0.0 {
        return 0.5;
    }
    let sum_all: f64 = hist.iter().enumerate().map(|(i, c)| i as f64 * c).sum();
    let (mut sum_b, mut w_b, mut best, mut best_t) = (0f64, 0f64, -1f64, 128usize);
    for t in 0..256 {
        w_b += hist[t];
        if w_b == 0.0 {
            continue;
        }
        let w_f = total - w_b;
        if w_f == 0.0 {
            break;
        }
        sum_b += t as f64 * hist[t];
        let m_b = sum_b / w_b;
        let m_f = (sum_all - sum_b) / w_f;
        let between = w_b * w_f * (m_b - m_f) * (m_b - m_f);
        if between > best {
            best = between;
            best_t = t;
        }
    }
    (best_t as f32 + 0.5) / 255.0
}

/// Hue in degrees (0..360), saturation and value (0..1) of a pixel given as 0..255 channels.
fn hsv(r: f32, g: f32, b: f32) -> (f32, f32, f32) {
    let (r, g, b) = (r / 255.0, g / 255.0, b / 255.0);
    let mx = r.max(g).max(b);
    let mn = r.min(g).min(b);
    let d = mx - mn;
    let h = if d <= 1e-6 {
        0.0
    } else if mx == r {
        60.0 * ((g - b) / d).rem_euclid(6.0)
    } else if mx == g {
        60.0 * ((b - r) / d + 2.0)
    } else {
        60.0 * ((r - g) / d + 4.0)
    };
    let s = if mx <= 1e-6 { 0.0 } else { d / mx };
    (h, s, mx)
}

/// The stretched 0..1 map of a source (1 = most stamp-like). `None` when there is nothing to show.
fn source_map(src: Source, img: &RgbImage) -> Option<Vec<f32>> {
    let (w, h) = (img.width() as usize, img.height() as usize);
    if w < MIN_SIDE || h < MIN_SIDE {
        return None;
    }
    let px = img.as_raw();
    match src {
        Source::Existing(v) => variant_map(v, img),
        Source::Saturation => {
            let x: Vec<f32> = px.chunks_exact(3).map(|p| hsv(p[0] as f32, p[1] as f32, p[2] as f32).1 * 255.0).collect();
            stretch(&x)
        }
        Source::Chroma => {
            let x: Vec<f32> = px.chunks_exact(3).map(|p| (p[0].max(p[1]).max(p[2]) - p[0].min(p[1]).min(p[2])) as f32).collect();
            stretch(&x)
        }
        Source::WarmHue => {
            let x: Vec<f32> = px
                .chunks_exact(3)
                .map(|p| {
                    let (hue, s, v) = hsv(p[0] as f32, p[1] as f32, p[2] as f32);
                    let mut d = (hue - 25.0).abs();
                    if d > 180.0 {
                        d = 360.0 - d;
                    }
                    let member = (1.0 - d / 50.0).clamp(0.0, 1.0);
                    member * s * v * 255.0
                })
                .collect();
            stretch(&x)
        }
        Source::YellowMinusBlue => {
            let x: Vec<f32> = px.chunks_exact(3).map(|p| (p[0] as f32 + p[1] as f32) / 2.0 - p[2] as f32).collect();
            stretch(&x)
        }
        Source::InvBlue => {
            let x: Vec<f32> = px.chunks_exact(3).map(|p| 255.0 - p[2] as f32).collect();
            stretch(&x)
        }
        Source::FlatField => {
            let l = luminance(img).data;
            let blurred = box_blur(&l, w, h, (h / 3).max(3));
            let x: Vec<f32> = l.iter().zip(blurred.iter()).map(|(a, bl)| a - bl).collect();
            stretch(&x)
        }
        Source::LocalNorm => {
            let l = luminance(img).data;
            let r = (h / 3).max(3);
            let mean = box_blur(&l, w, h, r);
            let sq: Vec<f32> = l.iter().map(|v| v * v).collect();
            let mean_sq = box_blur(&sq, w, h, r);
            // a score of about -3..+5, scaled up so that it has a real range on the 0-255 scale `stretch` expects
            let x: Vec<f32> = (0..l.len())
                .map(|i| {
                    let var = (mean_sq[i] - mean[i] * mean[i]).max(0.0);
                    (l[i] - mean[i]) / (var.sqrt() + 4.0) * 40.0
                })
                .collect();
            stretch(&x)
        }
    }
}

/// The post step of a recipe on a stretched map.
fn post(p: Post, m: Vec<f32>, w: usize, h: usize) -> Vec<f32> {
    match p {
        Post::Plain => m,
        Post::Brighter => m.iter().map(|v| v.max(0.0).sqrt()).collect(),
        Post::Darker => m.iter().map(|v| v * v).collect(),
        Post::Merge => {
            let blurred = box_blur(&m, w, h, 1);
            // `stretch` works on the 0-255 scale (it gives up on anything flatter than MIN_SPREAD levels), so a 0..1 map has to be
            // scaled up first. Without that it always gave up and the unblurred map was kept: "merged dots" was the same
            // picture as "plain".
            let scaled: Vec<f32> = blurred.iter().map(|v| v * 255.0).collect();
            stretch(&scaled).unwrap_or(m)
        }
        Post::Mask => {
            let t = otsu(&m);
            m.iter().map(|&v| if v > t { 1.0 } else { 0.0 }).collect()
        }
        Post::MaskThick => {
            let t = otsu(&m);
            let mask: Vec<f32> = m.iter().map(|&v| if v > t { 1.0 } else { 0.0 }).collect();
            dilate(&mask, w, h)
        }
    }
}

/// Draw a 0..1 map the way a look says.
fn render_look(v: &[f32], w: u32, h: u32, look: Look) -> RgbImage {
    let (peak, floor, invert) = match look {
        Look::Orange => ([255.0f32, 150.0, 45.0], 6.0f32, false),
        Look::Yellow => ([255.0, 215.0, 60.0], 6.0, false),
        Look::Red => ([255.0, 60.0, 40.0], 6.0, false),
        Look::WhiteOnBlack => ([255.0, 255.0, 255.0], 0.0, false),
        Look::BlackOnWhite => ([255.0, 255.0, 255.0], 0.0, true),
    };
    RgbImage::from_fn(w, h, |x, y| {
        let mut m = v[y as usize * w as usize + x as usize].clamp(0.0, 1.0);
        if invert {
            m = 1.0 - m;
        }
        let c = |k: f32| (k * m + floor).round().clamp(0.0, 255.0) as u8;
        image::Rgb([c(peak[0]), c(peak[1]), c(peak[2])])
    })
}

/// Three channels (0..255, or differences) stretched on their own and put together; `gamma` below 1 lifts the dark parts.
fn levels_to_image(ch: [Vec<f32>; 3], w: u32, h: u32, gamma: f32) -> RgbImage {
    let mut planes: Vec<Vec<f32>> = Vec::new();
    for c in ch.iter() {
        planes.push(stretch(c).unwrap_or_else(|| c.iter().map(|v| (v / 255.0).clamp(0.0, 1.0)).collect()));
    }
    RgbImage::from_fn(w, h, |x, y| {
        let i = y as usize * w as usize + x as usize;
        let px = |k: usize| (planes[k][i].clamp(0.0, 1.0).powf(gamma) * 255.0).round() as u8;
        image::Rgb([px(0), px(1), px(2)])
    })
}

/// A colour picture of the box with its levels changed. `None` when the box is too small.
fn colour_image(c: Colour, img: &RgbImage) -> Option<RgbImage> {
    let (w, h) = (img.width() as usize, img.height() as usize);
    if w < MIN_SIDE || h < MIN_SIDE {
        return None;
    }
    let n = w * h;
    let mut ch = [vec![0f32; n], vec![0f32; n], vec![0f32; n]];
    for (i, p) in img.as_raw().chunks_exact(3).enumerate() {
        for k in 0..3 {
            ch[k][i] = p[k] as f32;
        }
    }
    match c {
        Colour::AutoLevels | Colour::AutoLevelsBright => {}
        Colour::Saturated => {
            for i in 0..n {
                let l = 0.299 * ch[0][i] + 0.587 * ch[1][i] + 0.114 * ch[2][i];
                for k in 0..3 {
                    ch[k][i] = (l + 2.2 * (ch[k][i] - l)).clamp(0.0, 255.0);
                }
            }
        }
        Colour::FlatFieldColour => {
            let r = (h / 3).max(3);
            for k in 0..3 {
                let blurred = box_blur(&ch[k], w, h, r);
                for i in 0..n {
                    ch[k][i] -= blurred[i];
                }
            }
        }
    }
    let gamma = if c == Colour::AutoLevelsBright { 0.6 } else { 1.0 };
    Some(levels_to_image(ch, img.width(), img.height(), gamma))
}

/// One copy of an upright crop made the way a recipe says: same size as the crop. `None` when the recipe has nothing
/// to show on this crop (flat, empty, too small).
pub fn apply_recipe(r: Recipe, img: &RgbImage) -> Option<RgbImage> {
    match r {
        Recipe::Colour(c) => colour_image(c, img),
        Recipe::Map(s, p, l) => {
            let (w, h) = (img.width() as usize, img.height() as usize);
            let m = source_map(s, img)?;
            let m = post(p, m, w, h);
            Some(render_look(&m, img.width(), img.height(), l))
        }
    }
}

// ---- reading with the lab

/// What the reader made of one recipe's copy.
#[derive(Debug, Clone)]
struct LabRead {
    name: String,
    text: String,
    date: Option<String>,
    order: Option<String>,
    alternatives: Vec<String>,
    confidence: f32,
}

/// The date most copies agree on, as (index of the surest read of it, how many copies agree); a tie goes to the surest
/// reading. Only valid dates vote.
fn lab_vote(reads: &[LabRead]) -> Option<(usize, usize)> {
    let mut winner: Option<(usize, f32, usize)> = None;
    for (i, r) in reads.iter().enumerate() {
        let Some(d) = r.date.as_deref() else { continue };
        let (mut count, mut top) = (0usize, i);
        for (j, o) in reads.iter().enumerate() {
            if o.date.as_deref() == Some(d) {
                count += 1;
                if o.confidence > reads[top].confidence {
                    top = j;
                }
            }
        }
        let conf = reads[top].confidence;
        let better = match winner {
            None => true,
            Some((c, cf, _)) => count > c || (count == c && conf > cf),
        };
        if better {
            winner = Some((count, conf, top));
        }
    }
    winner.map(|(c, _, i)| (i, c))
}

/// No further copy is started after this long (the button waits for the answer, so a few seconds are fine).
const THOROUGH_MS: u128 = 8000;
/// Margins round the box, in digit heights: the normal one first, then tighter and wider.
const MARGINS: [f32; 3] = [0.5, 0.2, 1.0];
/// Only this many of the first recipes are tried with the other margins.
pub const OTHER_MARGIN_RECIPES: usize = 12;
/// Stop as soon as this many copies agree on one date.
const STOP_AT_AGREE: usize = 5;

/// What the lab found.
#[derive(Debug, Clone, Default)]
pub struct Thorough {
    /// The reading (confidence capped at 0.5, `corner` = `Custom`) and the name of the recipe that read it best.
    pub found: Option<(Reading, String)>,
    /// How many copies agreed on that date.
    pub agree: usize,
    /// How many copies were made and read.
    pub tried: usize,
    /// When nothing gave a date: the surest few different texts the reader saw, as (recipe, text, confidence).
    pub closest: Vec<(String, String, f32)>,
}

/// [`read_box`] for the "Try brightened read" button: the same box, but every recipe of the lab, with three margins, until
/// [`STOP_AT_AGREE`] copies agree or the time is up. Never changes anything: the caller decides what to do with the answer,
/// and a date found this way always waits for a check.
pub fn read_box_thorough(img: &RgbImage, stamp: Rect, rotation: u16, opts: &EngineOptions) -> Thorough {
    let mut out = Thorough::default();
    if !stampnet::available() {
        return out;
    }
    let started = Instant::now();
    let stamp = stamp.clamp_to(img.width(), img.height());
    if stamp.w < 8 || stamp.h < 8 {
        return out;
    }
    let recipes = thorough_recipes();
    let mut reads: Vec<LabRead> = Vec::new();
    'margins: for (mi, margin) in MARGINS.iter().enumerate() {
        let pad = ((stamp.w.min(stamp.h) as f32) * margin).round() as u32;
        let padded = Rect::new(stamp.x.saturating_sub(pad), stamp.y.saturating_sub(pad), stamp.w + 2 * pad, stamp.h + 2 * pad)
            .clamp_to(img.width(), img.height());
        let crop = capped(upright_crop(img, padded, rotation));
        let limit = if mi == 0 { recipes.len() } else { OTHER_MARGIN_RECIPES.min(recipes.len()) };
        for r in recipes.iter().take(limit) {
            if started.elapsed().as_millis() > THOROUGH_MS {
                break 'margins;
            }
            let Some(e) = apply_recipe(*r, &crop) else { continue };
            out.tried += 1;
            let Some(nr) = stampnet::read(&e, opts) else { continue };
            let first = nr.dates.first();
            let date = first.map(|d| d.date.format("%Y-%m-%d").to_string()).filter(|d| year_ok(d, opts));
            let (order, alternatives) = match (&date, first) {
                (Some(_), Some(f)) => (
                    Some(f.order.to_string()),
                    nr.dates.iter().skip(1).take(3).map(|d| d.date.format("%Y-%m-%d").to_string()).collect::<Vec<String>>(),
                ),
                _ => (None, Vec::new()),
            };
            let name = if mi == 0 { r.name() } else { format!("{} (margin {:.1})", r.name(), margin) };
            reads.push(LabRead { name, text: nr.text.clone(), date, order, alternatives, confidence: nr.confidence });
            if let Some((_, agree)) = lab_vote(&reads) {
                if agree >= STOP_AT_AGREE {
                    break 'margins;
                }
            }
        }
    }
    // what the reader saw, surest first, each different text once (for the message when nothing gave a date)
    let mut sorted: Vec<&LabRead> = reads.iter().filter(|r| !r.text.trim().is_empty()).collect();
    sorted.sort_by(|a, b| b.confidence.partial_cmp(&a.confidence).unwrap_or(Ordering::Equal));
    let mut seen: Vec<String> = Vec::new();
    for r in sorted {
        if seen.contains(&r.text) {
            continue;
        }
        seen.push(r.text.clone());
        out.closest.push((r.name.clone(), r.text.clone(), r.confidence));
        if out.closest.len() >= 3 {
            break;
        }
    }
    let win = lab_vote(&reads);
    diag::note(diag::BASIC, || {
        let per: Vec<String> = reads
            .iter()
            .map(|r| format!("{} {:?} -> {}", r.name, r.text, r.date.as_deref().unwrap_or("no date")))
            .collect();
        format!(
            "  thorough brightened read of box {} ({} copies made, {} read, {} ms; {}): {}",
            diag::rect_text(stamp),
            out.tried,
            reads.len(),
            started.elapsed().as_millis(),
            match win {
                Some((_, n)) => format!("{n} agree"),
                None => "no date".to_string(),
            },
            if per.is_empty() { "no copy could be made".to_string() } else { per.join("; ") }
        )
    });
    if let Some((i, agree)) = win {
        let w = &reads[i];
        if let Some(date) = w.date.clone() {
            out.agree = agree;
            out.found = Some((
                Reading {
                    text: w.text.clone(),
                    date: Some(date),
                    order: w.order.clone(),
                    alternatives: w.alternatives.clone(),
                    confidence: w.confidence.min(CONFIDENCE_CAP),
                    strength: 0.0,
                    corner: Corner::Custom,
                    stamp,
                    rotation: norm_rotation(rotation as i32),
                },
                w.name.clone(),
            ));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    const W: usize = 120;
    const H: usize = 40;

    /// A small deterministic noise source, so the scenes are the same on every machine.
    struct Lcg(u32);
    impl Lcg {
        fn noise(&mut self) -> f32 {
            self.0 = self.0.wrapping_mul(1664525).wrapping_add(1013904223);
            (((self.0 >> 16) & 0xFF) as f32) / 255.0 - 0.5
        }
    }

    struct Scene {
        img: RgbImage,
        dots: Vec<bool>,
        bg: Vec<bool>,
        tri: Vec<bool>,
    }

    /// Faint dots (6 glyphs of 3 x 5 dots) on a warm brown background, with a big pale triangle and a red
    /// block beside them.
    fn scene(dot: [f32; 3], seed: u32) -> Scene {
        let (bg_c, tri_c, blk_c) = ([150.0f32, 110.0, 90.0], [205.0f32, 195.0, 185.0], [200.0f32, 60.0, 50.0]);
        let mut rng = Lcg(seed);
        let mut px = vec![[0f32; 3]; W * H];
        for p in px.iter_mut() {
            for c in 0..3 {
                p[c] = bg_c[c] + 8.0 * rng.noise();
            }
        }
        let (mut tri, mut blk, mut dots) = (vec![false; W * H], vec![false; W * H], vec![false; W * H]);
        for y in 6..34 {
            for x in 4..32 {
                if (x - 4) + (y - 6) <= 27 {
                    tri[y * W + x] = true;
                    px[y * W + x] = tri_c;
                }
            }
        }
        for y in 12..28 {
            for x in 40..54 {
                blk[y * W + x] = true;
                px[y * W + x] = blk_c;
            }
        }
        for gl in 0..6 {
            for cx in 0..3 {
                for cy in 0..5 {
                    let (x0, y0) = (62 + gl * 9 + cx * 3, 12 + cy * 4);
                    for dy in 0..2 {
                        for dx in 0..2 {
                            dots[(y0 + dy) * W + x0 + dx] = true;
                            px[(y0 + dy) * W + x0 + dx] = dot;
                        }
                    }
                }
            }
        }
        // Background = further than 2 pixels from every shape.
        let mut bg = vec![true; W * H];
        for y in 0..H {
            for x in 0..W {
                'near: for yy in y.saturating_sub(2)..(y + 3).min(H) {
                    for xx in x.saturating_sub(2)..(x + 3).min(W) {
                        let i = yy * W + xx;
                        if tri[i] || blk[i] || dots[i] {
                            bg[y * W + x] = false;
                            break 'near;
                        }
                    }
                }
            }
        }
        let mut raw = Vec::with_capacity(W * H * 3);
        for p in &px {
            for c in 0..3 {
                raw.push(p[c].round().clamp(0.0, 255.0) as u8);
            }
        }
        let img = RgbImage::from_raw(W as u32, H as u32, raw).expect("a W x H x 3 buffer");
        Scene { img, dots, bg, tri }
    }

    /// (mean(ink) - mean(background)) / std(background)
    fn contrast(x: &[f32], ink: &[bool], bg: &[bool]) -> f32 {
        let mean = |m: &[bool]| {
            let (s, c) = x.iter().zip(m).filter(|(_, k)| **k).fold((0f32, 0usize), |(s, c), (v, _)| (s + v, c + 1));
            s / c.max(1) as f32
        };
        let mb = mean(bg);
        let nb = bg.iter().filter(|k| **k).count().max(1) as f32;
        let var = x.iter().zip(bg).filter(|(_, k)| **k).map(|(v, _)| (v - mb) * (v - mb)).sum::<f32>() / nb;
        (mean(ink) - mb) / var.sqrt().max(1e-6)
    }

    fn mean_over(x: &[f32], m: &[bool]) -> f32 {
        let (s, c) = x.iter().zip(m).filter(|(_, k)| **k).fold((0f32, 0usize), |(s, c), (v, _)| (s + v, c + 1));
        s / c.max(1) as f32
    }

    #[test]
    fn ink_axis_tophat_raises_the_dots_contrast_and_suppresses_the_pale_triangle() {
        let s = scene([235.0, 120.0, 70.0], 7);
        let lum: Vec<f32> = luminance(&s.img).data;
        let input = contrast(&lum, &s.dots, &s.bg);
        let plain = variant_map(Variant::InkAxis, &s.img).expect("ink_axis");
        let tophat = variant_map(Variant::InkAxisTophat, &s.img).expect("ink_axis_tophat");
        let after = contrast(&tophat, &s.dots, &s.bg);
        assert!(after > input + 2.0, "contrast {input} -> {after}");
        // The triangle shares the stamp's pale direction, so the plain axis lights it right up; the
        // top-hat keeps only thin strokes.
        let (tri_plain, tri_hat) = (mean_over(&plain, &s.tri), mean_over(&tophat, &s.tri));
        assert!(tri_plain > 0.8, "plain axis should light the triangle: {tri_plain}");
        assert!(tri_hat < 0.5 && tri_hat < 0.5 * tri_plain, "triangle {tri_plain} -> {tri_hat}");
    }

    #[test]
    fn a_green_stamp_is_helped_by_ink_axis_but_not_by_red_minus_blue() {
        let s = scene([70.0, 215.0, 90.0], 7);
        let axis = contrast(&variant_map(Variant::InkAxis, &s.img).expect("ink_axis"), &s.dots, &s.bg);
        let rmb = contrast(&variant_map(Variant::RedMinusBlue, &s.img).expect("red_minus_blue"), &s.dots, &s.bg);
        assert!(axis > 10.0, "ink_axis contrast {axis}");
        assert!(rmb < 0.0, "red_minus_blue should not help a green stamp: {rmb}");
    }

    #[test]
    fn a_flat_image_gives_nothing_for_every_variant() {
        let flat = RgbImage::from_pixel(120, 40, image::Rgb([120, 110, 100]));
        for v in VARIANTS {
            assert!(variant_map(v, &flat).is_none(), "{}", v.name());
            assert!(apply(v, &flat, RENDER).is_none(), "{}", v.name());
        }
    }

    #[test]
    fn tiny_and_extreme_crops_do_not_panic() {
        let mut rng = Lcg(3);
        for (w, h) in [(1u32, 1u32), (2, 2), (3, 3), (400, 3), (3, 400), (400, 8), (8, 400), (16, 5)] {
            let img = RgbImage::from_fn(w, h, |_, _| {
                let v = (128.0 + 60.0 * rng.noise()) as u8;
                image::Rgb([v, v, v])
            });
            for v in VARIANTS {
                for render in [Render::OrangeOnDark, Render::Gray] {
                    if let Some(out) = apply(v, &img, render) {
                        assert_eq!(out.dimensions(), (w, h), "{} {}x{}", v.name(), w, h);
                    }
                }
            }
        }
    }

    #[test]
    fn the_output_is_the_same_size_as_the_input_in_both_renders() {
        let s = scene([235.0, 120.0, 70.0], 1);
        for v in VARIANTS {
            for render in [Render::OrangeOnDark, Render::Gray] {
                let out = apply(v, &s.img, render).unwrap_or_else(|| panic!("{} gave nothing", v.name()));
                assert_eq!(out.dimensions(), s.img.dimensions());
            }
        }
    }

    #[test]
    fn orange_on_dark_has_a_floor_and_a_warm_top() {
        let img = render_map(&[0.0, 1.0], 2, 1, Render::OrangeOnDark);
        assert_eq!(img.get_pixel(0, 0).0, [6, 6, 6]);
        assert_eq!(img.get_pixel(1, 0).0, [255, 156, 51]);
        let grey = render_map(&[0.0, 1.0], 2, 1, Render::Gray);
        assert_eq!(grey.get_pixel(0, 0).0, [0, 0, 0]);
        assert_eq!(grey.get_pixel(1, 0).0, [255, 255, 255]);
    }

    #[test]
    fn stretch_needs_a_real_range_and_stays_between_zero_and_one() {
        assert!(stretch(&vec![50.0; 1000]).is_none());
        assert!(stretch(&[]).is_none());
        assert!(stretch(&[1.0, f32::NAN, 3.0]).is_none());
        let ramp: Vec<f32> = (0..1000).map(|i| i as f32 * 0.255).collect();
        let s = stretch(&ramp).expect("a ramp has a range");
        assert!(s.iter().all(|v| (0.0..=1.0).contains(v)));
        assert!(s[0] == 0.0 && s[999] == 1.0);
    }

    #[test]
    fn the_top_hat_is_a_quarter_of_the_box_height_odd_and_at_least_three() {
        assert_eq!(kernel(40), 11);
        assert_eq!(kernel(4), 3);
        assert_eq!(kernel(1), 3);
        assert!(kernel(97) % 2 == 1);
    }

    #[test]
    fn the_window_is_never_wider_than_the_crop() {
        assert_eq!(kernel_for(8, 400), 7);
        assert_eq!(kernel_for(400, 8), 3);
        assert_eq!(kernel_for(200, 40), 11);
        assert!(kernel_for(4, 4) % 2 == 1);
    }

    #[test]
    fn a_big_box_is_shrunk_and_a_small_one_is_left_alone() {
        let big = RgbImage::new(2000, 500);
        let c = capped(big);
        assert!(c.height() <= MAX_H && c.width() <= MAX_W, "{:?}", c.dimensions());
        let small = RgbImage::new(300, 60);
        assert_eq!(capped(small).dimensions(), (300, 60));
    }

    fn read(v: Variant, date: Option<&str>, conf: f32) -> VariantRead {
        VariantRead {
            variant: v,
            text: "x".into(),
            date: date.map(String::from),
            order: None,
            alternatives: vec![],
            confidence: conf,
        }
    }

    #[test]
    fn the_vote_goes_to_the_date_most_variants_agree_on() {
        let reads = [
            read(Variant::InkAxis, Some("1998-07-15"), 0.4),
            read(Variant::InkAxisTophat, Some("1998-07-16"), 0.9),
            read(Variant::RedMinusBlue, Some("1998-07-15"), 0.3),
            read(Variant::Red, None, 0.95),
        ];
        let w = vote(&reads).expect("a winner");
        assert_eq!(w.date.as_deref(), Some("1998-07-15"));
        // The most confident of the agreeing variants names the win.
        assert_eq!(w.variant, Variant::InkAxis);
    }

    #[test]
    fn a_tie_goes_to_the_surest_reading_and_no_date_means_no_winner() {
        let tie = [read(Variant::InkAxis, Some("1998-07-15"), 0.4), read(Variant::Red, Some("1998-07-16"), 0.6)];
        assert_eq!(vote(&tie).expect("winner").date.as_deref(), Some("1998-07-16"));
        let none = [read(Variant::InkAxis, None, 0.9), read(Variant::Red, None, 0.8)];
        assert!(vote(&none).is_none());
        assert!(vote(&[]).is_none());
    }

    #[test]
    fn only_dates_inside_the_year_range_count() {
        let opts = EngineOptions::default();
        assert!(year_ok("1998-07-15", &opts));
        assert!(!year_ok("2099-07-15", &opts));
        assert!(!year_ok("1900-01-01", &opts));
        assert!(!year_ok("98", &opts));
    }

    // ---- the lab

    #[test]
    fn the_lab_starts_with_the_four_old_copies_and_has_no_repeats() {
        let all = thorough_recipes();
        assert!(all.len() >= 60, "{}", all.len());
        for (i, v) in VARIANTS.iter().enumerate() {
            assert_eq!(all[i], Recipe::Map(Source::Existing(*v), Post::Plain, Look::Orange), "recipe {i}");
        }
        let names: std::collections::HashSet<String> = all.iter().map(|r| r.name()).collect();
        assert_eq!(names.len(), all.len(), "two recipes have the same name");
        assert!(OTHER_MARGIN_RECIPES <= all.len());
    }

    #[test]
    fn most_lab_copies_can_be_made_from_a_faint_orange_stamp_and_all_keep_the_size() {
        let s = scene([235.0, 120.0, 70.0], 5);
        let all = thorough_recipes();
        let mut made = 0;
        for r in &all {
            if let Some(img) = apply_recipe(*r, &s.img) {
                assert_eq!(img.dimensions(), s.img.dimensions(), "{}", r.name());
                made += 1;
            }
        }
        assert!(made * 2 >= all.len(), "only {made} of {} could be made", all.len());
    }

    #[test]
    fn the_lab_does_not_panic_on_tiny_or_extreme_crops_or_a_flat_one() {
        let mut rng = Lcg(11);
        for (w, h) in [(1u32, 1u32), (2, 2), (3, 3), (4, 4), (5, 5), (400, 3), (3, 400), (400, 8), (8, 400), (16, 5), (97, 31)] {
            let img = RgbImage::from_fn(w, h, |_, _| {
                let v = (128.0 + 60.0 * rng.noise()) as u8;
                image::Rgb([v, v, v])
            });
            for r in thorough_recipes() {
                if let Some(out) = apply_recipe(r, &img) {
                    assert_eq!(out.dimensions(), (w, h), "{} {}x{}", r.name(), w, h);
                }
            }
        }
        let flat = RgbImage::from_pixel(120, 40, image::Rgb([120, 110, 100]));
        for r in thorough_recipes() {
            if let Some(out) = apply_recipe(r, &flat) {
                assert_eq!(out.dimensions(), (120, 40), "{}", r.name());
            }
        }
    }

    #[test]
    fn the_warm_hue_picture_lights_an_orange_stamp_but_not_a_green_one() {
        let orange = scene([235.0, 120.0, 70.0], 7);
        let green = scene([70.0, 215.0, 90.0], 7);
        let o = contrast(&source_map(Source::WarmHue, &orange.img).expect("warm hue"), &orange.dots, &orange.bg);
        let g = match source_map(Source::WarmHue, &green.img) {
            Some(m) => contrast(&m, &green.dots, &green.bg),
            None => -1.0,
        };
        assert!(o > 3.0, "orange {o}");
        assert!(g < 0.0, "green {g}");
    }

    #[test]
    fn the_flat_field_takes_a_shaded_background_away() {
        // the same dots on a background that gets brighter from left to right
        let s = scene([235.0, 120.0, 70.0], 9);
        let mut shaded = s.img.clone();
        for y in 0..H {
            for x in 0..W {
                let add = (x as f32 / W as f32 * 40.0) as u8;
                let p = shaded.get_pixel_mut(x as u32, y as u32);
                for k in 0..3 {
                    p.0[k] = p.0[k].saturating_add(add);
                }
            }
        }
        let m = source_map(Source::FlatField, &shaded).expect("flat field");
        assert!(contrast(&m, &s.dots, &s.bg) > 2.0);
    }

    #[test]
    fn a_mask_is_only_zeros_and_ones_and_the_thick_mask_has_at_least_as_many_ones() {
        let s = scene([235.0, 120.0, 70.0], 3);
        let m = source_map(Source::Existing(Variant::InkAxisTophat), &s.img).expect("map");
        let thin = post(Post::Mask, m.clone(), W, H);
        let thick = post(Post::MaskThick, m, W, H);
        assert!(thin.iter().all(|v| *v == 0.0 || *v == 1.0));
        let ones = |x: &Vec<f32>| x.iter().filter(|v| **v == 1.0).count();
        assert!(ones(&thin) > 0, "the mask is empty");
        assert!(ones(&thick) >= ones(&thin));
    }

    /// "Dots smeared together" used to do nothing: the blurred 0..1 map was handed to `stretch`, which works on a 0-255 scale and
    /// gave up, so the unblurred map came back unchanged and the recipe was a copy of "plain".
    #[test]
    fn merging_dots_really_blurs_them() {
        let s = scene([235.0, 120.0, 70.0], 3);
        let m = source_map(Source::WarmHue, &s.img).expect("warm hue map");
        let merged = post(Post::Merge, m.clone(), W, H);
        let changed = merged.iter().zip(m.iter()).filter(|(a, b)| (**a - **b).abs() > 1e-3).count();
        assert!(changed > 100, "the blur was thrown away: only {changed} pixels differ");
        assert!(merged.iter().all(|v| (0.0..=1.0).contains(v)));
    }

    #[test]
    fn otsu_puts_its_level_between_two_clusters() {
        let mut m = vec![0.1f32; 50];
        m.extend(vec![0.9f32; 50]);
        let t = otsu(&m);
        assert!(t > 0.1 && t < 0.9, "{t}");
        assert_eq!(otsu(&[]), 0.5);
    }

    #[test]
    fn a_blur_keeps_a_flat_picture_flat_and_a_dilation_grows_one_pixel_to_nine() {
        let flat = vec![5.0f32; 30 * 20];
        let b = box_blur(&flat, 30, 20, 3);
        assert!(b.iter().all(|v| (v - 5.0).abs() < 1e-4));
        assert_eq!(box_blur(&flat, 30, 20, 0), flat);
        let mut m = vec![0.0f32; 7 * 7];
        m[3 * 7 + 3] = 1.0;
        let d = dilate(&m, 7, 7);
        assert_eq!(d.iter().filter(|v| **v == 1.0).count(), 9);
    }

    #[test]
    fn the_hue_of_orange_is_about_twenty_degrees_and_grey_has_none() {
        let (h, s, v) = hsv(235.0, 120.0, 70.0);
        assert!((h - 18.2).abs() < 1.0 && s > 0.6 && v > 0.9, "{h} {s} {v}");
        let (_, s_grey, _) = hsv(100.0, 100.0, 100.0);
        assert_eq!(s_grey, 0.0);
        let (h_green, _, _) = hsv(70.0, 215.0, 90.0);
        assert!(h_green > 110.0 && h_green < 140.0, "{h_green}");
    }

    #[test]
    fn auto_levels_stretches_a_dim_picture_to_the_full_range() {
        let img = RgbImage::from_fn(60, 20, |x, y| image::Rgb([(40 + x % 50) as u8, (30 + y) as u8, (60 + x % 20) as u8]));
        let out = colour_image(Colour::AutoLevels, &img).expect("a picture");
        let top = out.pixels().map(|p| p.0[0]).max().unwrap_or(0);
        assert!(top >= 240, "{top}");
    }

    #[test]
    fn black_on_white_is_the_opposite_of_white_on_black() {
        let white = render_look(&[0.0, 1.0], 2, 1, Look::WhiteOnBlack);
        let black = render_look(&[0.0, 1.0], 2, 1, Look::BlackOnWhite);
        assert_eq!(white.get_pixel(0, 0).0, [0, 0, 0]);
        assert_eq!(white.get_pixel(1, 0).0, [255, 255, 255]);
        assert_eq!(black.get_pixel(0, 0).0, [255, 255, 255]);
        assert_eq!(black.get_pixel(1, 0).0, [0, 0, 0]);
        assert_eq!(render_look(&[1.0], 1, 1, Look::Orange).get_pixel(0, 0).0, [255, 156, 51]);
    }

    fn lab(name: &str, date: Option<&str>, conf: f32) -> LabRead {
        LabRead { name: name.into(), text: "x".into(), date: date.map(String::from), order: None, alternatives: vec![], confidence: conf }
    }

    #[test]
    fn the_lab_vote_says_how_many_copies_agree() {
        let reads = [
            lab("a", Some("1998-07-15"), 0.4),
            lab("b", Some("1998-07-16"), 0.9),
            lab("c", Some("1998-07-15"), 0.3),
            lab("d", None, 0.95),
        ];
        let (i, n) = lab_vote(&reads).expect("a winner");
        assert_eq!(n, 2);
        assert_eq!(reads[i].name, "a", "the surest of the two that agree");
        assert!(lab_vote(&[]).is_none());
        assert!(lab_vote(&[lab("e", None, 0.9)]).is_none());
        // a tie goes to the surest reading
        let tie = [lab("f", Some("1998-07-15"), 0.4), lab("g", Some("1998-07-16"), 0.6)];
        assert_eq!(lab_vote(&tie), Some((1, 1)));
    }
}
