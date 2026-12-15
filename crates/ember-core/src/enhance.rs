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
}
