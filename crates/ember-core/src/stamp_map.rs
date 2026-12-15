//! "How much does this pixel look like date-stamp ink?"
//!
//! Date backs expose the film through an LED, so the stamp is a *glow*: orange-red on most
//! cameras, yellow or yellow-green on some, always much less blue than red/green, and brighter
//! than whatever is right next to it. A plain colour threshold (the usual HSV/LAB approach) also
//! fires on red clothes and walls, so the colour scores are passed through a morphological
//! **top-hat**, which keeps only features about as thin as a digit stroke and drops large areas.

use crate::imageops::{mean_std, otsu, top_hat, Mask, Plane};
use image::RgbImage;
use std::cmp::Ordering;

/// Per-pixel stamp score for an (already upright) crop. `digit_h` is the expected digit height
/// in pixels; it sets the top-hat size.
pub fn score_map(img: &RgbImage, digit_h: f32) -> Plane {
    let (w, h) = (img.width() as usize, img.height() as usize);
    let mut warm = Plane::new(w, h);
    let mut glow = Plane::new(w, h);
    let mut red = Plane::new(w, h);
    for (x, y, p) in img.enumerate_pixels() {
        let (r, g, b) = (p[0] as f32, p[1] as f32, p[2] as f32);
        let i = y as usize * w + x as usize;
        // Yellow/orange/red glow: strong red or green, little blue. White and grey score 0.
        let yel = (r.max(g) - b).max(0.0);
        // Orange-red is the usual colour, but yellow and yellow-green backs are common too. Yellow
        // used to be weighted down to 0.35-0.47 here, which left a yellow stamp scoring well under
        // red stitching or a red jumper's edge in the same corner - so the threshold was set by the
        // red and the yellow digits fell through. Large yellow areas are still removed by the
        // top-hat below, and the date grammar still has to accept what is read.
        let hue = ((r - g) / 60.0 + 0.8).clamp(0.85, 1.2);
        warm.data[i] = yel * hue;
        glow.data[i] = yel;
        red.data[i] = r;
    }
    let k = ((digit_h * 0.9) as usize).max(3) | 1;
    let tw = top_hat(&warm, k);
    let tg = top_hat(&glow, k);
    let tr = top_hat(&red, k);
    let mut out = Plane::new(w, h);
    for i in 0..out.data.len() {
        out.data[i] = 0.7 * tw.data[i] + 0.2 * tg.data[i] + 0.1 * tr.data[i];
    }
    out
}

/// Threshold a score map. The threshold is the largest of Otsu, mean + 3 standard deviations
/// and an absolute floor, so a window with no stamp produces (almost) nothing.
pub fn binarize(score: &Plane) -> (Mask, f32) {
    let t_otsu = otsu(&score.data);
    let (mean, sd) = mean_std(&score.data);
    let thr = t_otsu.max(mean + 3.0 * sd).max(25.0);
    let mut m = Mask::new(score.w, score.h);
    for i in 0..score.data.len() {
        m.data[i] = score.data[i] > thr;
    }
    (m, thr)
}

/// Keep roughly the brightest `frac` of all pixels (never anything below a small floor).
/// For a box you marked: the stamp is known to be there, so a faint one must not be thrown away
/// by the strict [`binarize`] threshold, which is tuned for windows that may hold nothing.
pub fn binarize_top(score: &Plane, frac: f32) -> Mask {
    let mut m = Mask::new(score.w, score.h);
    let mut v: Vec<f32> = score.data.iter().copied().filter(|x| *x > 0.0).collect();
    if v.is_empty() {
        return m;
    }
    // How many pixels to keep. When fewer pixels than that score above zero at all (a clean,
    // faint stamp on plain paper), keep every one above the floor - the old version put the
    // threshold *on* the stamp's own value and then dropped it with a strict `>`.
    let keep = ((score.data.len() as f32 * frac.clamp(0.001, 0.5)) as usize).max(1);
    let thr = if v.len() <= keep {
        0.0
    } else {
        let idx = v.len() - keep;
        v.select_nth_unstable_by(idx, |a, b| a.partial_cmp(b).unwrap_or(Ordering::Equal));
        v[idx]
    }
    .max(6.0);
    for i in 0..score.data.len() {
        m.data[i] = score.data[i] >= thr;
    }
    m
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::Rgb;

    fn stroke_on(colour: [u8; 3], bg: [u8; 3]) -> (bool, bool) {
        let mut img = RgbImage::from_pixel(120, 60, Rgb(bg));
        // a big red blob (a jumper)
        for y in 0..60 {
            for x in 0..50 {
                img.put_pixel(x, y, Rgb([200, 60, 50]));
            }
        }
        // a thin glowing stroke
        for y in 20..40 {
            for x in 80..83 {
                img.put_pixel(x, y, Rgb(colour));
            }
        }
        let s = score_map(&img, 20.0);
        let (m, _) = binarize(&s);
        (m.get(81, 30), m.get(25, 30))
    }

    #[test]
    fn thin_orange_line_scores_high_big_red_area_low() {
        let (stroke, blob) = stroke_on([255, 140, 40], [90, 100, 110]);
        assert!(stroke, "stroke should be on");
        assert!(!blob, "inside of the red blob should be off");
    }

    #[test]
    fn yellow_green_stamp_counts_white_glint_does_not() {
        let (stroke, _) = stroke_on([210, 235, 60], [30, 40, 70]);
        assert!(stroke, "yellow-green stroke should be on");
        let (glint, _) = stroke_on([250, 250, 250], [90, 100, 110]);
        assert!(!glint, "a white glint is not stamp ink");
    }

    #[test]
    fn top_fraction_keeps_a_faint_stroke() {
        let mut img = RgbImage::from_pixel(100, 40, Rgb([110, 105, 100]));
        for y in 10..30 {
            for x in 50..53 {
                img.put_pixel(x, y, Rgb([150, 115, 85])); // faint orange
            }
        }
        let s = score_map(&img, 20.0);
        let m = binarize_top(&s, 0.04);
        assert!(m.get(51, 20));
        assert!(!m.get(10, 20));
    }
}
