//! Making each training picture a little different every time it is used, the way a real scan differs from
//! another: a slight turn, shift and zoom, blur, contrast and brightness, colour balance, grain, a lower
//! resolution. This is what lets a few hundred of your stamps teach the reader instead of being memorised.
//!
//! Not done on purpose: flipping (digits are not mirror images) and JPEG re-compression (grain and the
//! resolution drop cover it without another codec).

use super::rng::Rng;
use image::imageops::{self, FilterType};
use image::RgbImage;

/// The picture turned upside down. The reader must say nothing about it (stamps are only ever read the right
/// way up), so these are used as "no stamp here" examples.
pub fn rot180(img: &RgbImage) -> RgbImage {
    imageops::rotate180(img)
}

fn blur3(buf: &mut [f32], w: usize, h: usize, a: f32) {
    let (k0, k1) = (a, 1.0 - 2.0 * a);
    let mut tmp = buf.to_vec();
    for y in 0..h {
        for x in 0..w {
            for c in 0..3 {
                let l = buf[(y * w + x.saturating_sub(1)) * 3 + c];
                let m = buf[(y * w + x) * 3 + c];
                let r = buf[(y * w + (x + 1).min(w - 1)) * 3 + c];
                tmp[(y * w + x) * 3 + c] = k0 * l + k1 * m + k0 * r;
            }
        }
    }
    for y in 0..h {
        for x in 0..w {
            for c in 0..3 {
                let u = tmp[(y.saturating_sub(1) * w + x) * 3 + c];
                let m = tmp[(y * w + x) * 3 + c];
                let d = tmp[((y + 1).min(h - 1) * w + x) * 3 + c];
                buf[(y * w + x) * 3 + c] = k0 * u + k1 * m + k0 * d;
            }
        }
    }
}

/// A randomly altered copy of `src`, the same size.
pub fn augment(src: &RgbImage, rng: &mut Rng) -> RgbImage {
    let (w, h) = src.dimensions();
    let (wu, hu) = (w as usize, h as usize);
    if wu < 4 || hu < 4 {
        return src.clone();
    }
    let raw = src.as_raw();
    // geometry: a small turn, zoom and shift, sampling with the edge colour continuing outwards
    let theta = if rng.chance(0.5) { rng.range(-2.5, 2.5).to_radians() } else { 0.0 };
    let scale = rng.range(0.93, 1.07);
    let tx = rng.range(-0.05, 0.05) * w as f32;
    let ty = rng.range(-0.08, 0.08) * h as f32;
    let (c, s) = (theta.cos(), theta.sin());
    let cx = (w as f32 - 1.0) / 2.0;
    let cy = (h as f32 - 1.0) / 2.0;
    let mut buf = vec![0f32; wu * hu * 3];
    for y in 0..hu {
        for x in 0..wu {
            let dx = x as f32 - cx;
            let dy = y as f32 - cy;
            let sx = (cx + (dx * c + dy * s) / scale + tx).clamp(0.0, w as f32 - 1.0);
            let sy = (cy + (-dx * s + dy * c) / scale + ty).clamp(0.0, h as f32 - 1.0);
            let x0 = sx.floor() as usize;
            let y0 = sy.floor() as usize;
            let x1 = (x0 + 1).min(wu - 1);
            let y1 = (y0 + 1).min(hu - 1);
            let fx = sx - x0 as f32;
            let fy = sy - y0 as f32;
            for ch in 0..3 {
                let p = |xx: usize, yy: usize| raw[(yy * wu + xx) * 3 + ch] as f32 / 255.0;
                buf[(y * wu + x) * 3 + ch] = p(x0, y0) * (1.0 - fx) * (1.0 - fy) + p(x1, y0) * fx * (1.0 - fy) + p(x0, y1) * (1.0 - fx) * fy + p(x1, y1) * fx * fy;
            }
        }
    }
    if rng.chance(0.4) {
        let a = rng.range(0.1, 0.3);
        blur3(&mut buf, wu, hu, a);
    }
    // light: contrast around the mean, brightness, colour balance, gamma, grain
    let mean = buf.iter().sum::<f32>() / buf.len() as f32;
    let contrast = rng.range(0.75, 1.25);
    let bright = rng.range(0.8, 1.2);
    let gains = [rng.range(0.93, 1.07), rng.range(0.93, 1.07), rng.range(0.93, 1.07)];
    let gamma = rng.range(0.8, 1.25);
    let noise = if rng.chance(0.7) { rng.range(0.0, 0.04) } else { 0.0 };
    for i in 0..buf.len() {
        let ch = i % 3;
        let mut v = ((buf[i] - mean) * contrast + mean) * bright * gains[ch];
        v = v.clamp(0.0, 1.0).powf(gamma);
        if noise > 0.0 {
            v += rng.normal() * noise;
        }
        buf[i] = v.clamp(0.0, 1.0);
    }
    let bytes: Vec<u8> = buf.iter().map(|v| (v * 255.0 + 0.5).clamp(0.0, 255.0) as u8).collect();
    let mut img = match RgbImage::from_raw(w, h, bytes) {
        Some(i) => i,
        None => return src.clone(),
    };
    // a lower-resolution scan
    if rng.chance(0.25) {
        let f = rng.range(0.5, 0.85);
        let nw = ((wu as f32 * f) as u32).max(8);
        let nh = ((hu as f32 * f) as u32).max(8);
        if nw < w && nh < h {
            let small = imageops::resize(&img, nw, nh, FilterType::Triangle);
            img = imageops::resize(&small, w, h, FilterType::Triangle);
        }
    }
    img
}

#[cfg(test)]
mod tests {
    use super::*;

    fn crop() -> RgbImage {
        RgbImage::from_fn(120, 36, |x, y| {
            let on = (x / 6 + y / 6) % 2 == 0;
            if on {
                image::Rgb([240, 120, 40])
            } else {
                image::Rgb([30, 24, 20])
            }
        })
    }

    #[test]
    fn an_augmented_copy_is_the_same_size_and_not_identical() {
        let src = crop();
        let mut rng = Rng::new(5);
        let mut differs = 0;
        for _ in 0..20 {
            let a = augment(&src, &mut rng);
            assert_eq!(a.dimensions(), src.dimensions());
            if a.as_raw() != src.as_raw() {
                differs += 1;
            }
        }
        assert!(differs >= 18, "only {differs} of 20 copies changed");
    }

    #[test]
    fn the_same_seed_gives_the_same_copy() {
        let src = crop();
        let a = augment(&src, &mut Rng::new(9));
        let b = augment(&src, &mut Rng::new(9));
        assert_eq!(a.as_raw(), b.as_raw());
    }

    #[test]
    fn the_picture_stays_recognisable() {
        // brightness, colour and a small shift change the picture, but it is still about half bright squares and
        // half dark ones
        let src = crop();
        let mut rng = Rng::new(3);
        for _ in 0..10 {
            let a = augment(&src, &mut rng);
            let total = (a.width() * a.height()) as f32;
            let bright = a.pixels().filter(|p| p[0] > 130).count() as f32 / total;
            assert!(bright > 0.3 && bright < 0.7, "bright share {bright}");
        }
    }

    #[test]
    fn tiny_pictures_are_returned_as_they_are_and_the_turn_works() {
        let tiny = RgbImage::from_pixel(3, 3, image::Rgb([1, 2, 3]));
        assert_eq!(augment(&tiny, &mut Rng::new(1)).as_raw(), tiny.as_raw());
        let src = crop();
        let turned = rot180(&src);
        assert_eq!(turned.get_pixel(119, 35), src.get_pixel(0, 0));
    }
}
