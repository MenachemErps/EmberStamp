//! Where to look. A camera's date back burns the date into one place of the frame, so on a
//! standard 4x6 print the stamp is a short row along a **long** edge close to a **corner**, and
//! it is printed **facing outward** (the bottom of the digits points at that edge), whichever
//! way up the print lay on the scanner.

use crate::model::{Corner, EngineOptions, Rect, SearchWindow};
use image::RgbImage;

/// Find the print inside a scan by trimming flat black or white scanner-bed borders.
/// A scan without such borders is returned whole. Never trims more than a quarter per side.
pub fn print_rect(img: &RgbImage) -> Rect {
    let (w, h) = img.dimensions();
    if w < 8 || h < 8 {
        return Rect::new(0, 0, w, h);
    }
    // Sample every few pixels along a line; a bed line is uniform and very dark or very bright.
    let is_bed = |pixels: &mut dyn Iterator<Item = [u8; 3]>| -> bool {
        let (mut n, mut sum, mut sq) = (0f64, 0f64, 0f64);
        for p in pixels {
            let v = (p[0] as f64 + p[1] as f64 + p[2] as f64) / 3.0;
            n += 1.0;
            sum += v;
            sq += v * v;
        }
        if n == 0.0 {
            return false;
        }
        let mean = sum / n;
        let sd = (sq / n - mean * mean).max(0.0).sqrt();
        sd < 10.0 && (mean < 40.0 || mean > 215.0)
    };
    let step = |len: u32| (len / 400).max(1) as usize;
    let row = |y: u32, x0: u32, x1: u32| -> bool {
        let mut it = (x0..x1).step_by(step(x1 - x0)).map(|x| img.get_pixel(x, y).0);
        is_bed(&mut it)
    };
    let col = |x: u32, y0: u32, y1: u32| -> bool {
        let mut it = (y0..y1).step_by(step(y1 - y0)).map(|y| img.get_pixel(x, y).0);
        is_bed(&mut it)
    };
    let mut top = 0;
    while top < h / 4 && row(top, 0, w) {
        top += 1;
    }
    let mut bottom = h;
    while bottom > h * 3 / 4 && row(bottom - 1, 0, w) {
        bottom -= 1;
    }
    let mut left = 0;
    while left < w / 4 && col(left, top, bottom) {
        left += 1;
    }
    let mut right = w;
    while right > w * 3 / 4 && col(right - 1, top, bottom) {
        right -= 1;
    }
    Rect::new(left, top, right - left, bottom - top)
}

/// The windows to search on a print, best first. The rotation is the clockwise turn that makes a
/// stamp printed facing outward from that edge read normally.
pub fn search_windows(print: Rect, opts: &EngineOptions) -> Vec<SearchWindow> {
    let (l, t, r, b) = (print.x, print.y, print.right(), print.bottom());
    let landscape = print.w >= print.h;
    let (long, short) = if landscape { (print.w, print.h) } else { (print.h, print.w) };
    let len_frac = if opts.print_layout { opts.window_length.clamp(0.1, 1.0) } else { 1.0 };
    let along = ((long as f32) * len_frac).round() as u32;
    let depth = ((short as f32) * opts.window_depth.clamp(0.03, 0.5)).round() as u32;
    let along = along.clamp(1, long);
    let depth = depth.clamp(1, short);
    let win = |corner: Corner, x: u32, y: u32, w: u32, h: u32, rotation: u16| SearchWindow {
        corner,
        rect: Rect::new(x, y, w, h),
        rotation,
    };
    let mut out = if landscape {
        vec![
            // The usual place: bottom right of an upright frame.
            win(Corner::BottomRight, r - along, b - depth, along, depth, 0),
            win(Corner::TopLeft, l, t, along, depth, 180),
            win(Corner::BottomLeft, l, b - depth, along, depth, 0),
            win(Corner::TopRight, r - along, t, along, depth, 180),
        ]
    } else {
        vec![
            // Bottom edge turned to the left (print turned clockwise) or to the right.
            win(Corner::LeftBottom, l, b - along, depth, along, 270),
            win(Corner::RightTop, r - depth, t, depth, along, 90),
            win(Corner::LeftTop, l, t, depth, along, 270),
            win(Corner::RightBottom, r - depth, b - along, depth, along, 90),
        ]
    };
    if !opts.print_layout {
        // Full-length windows: the two ends of each long edge are the same strip; keep one each.
        out.truncate(2);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::Rgb;

    #[test]
    fn trims_white_bed() {
        let mut img = RgbImage::from_pixel(300, 200, Rgb([250, 250, 250]));
        for y in 20..180 {
            for x in 30..270 {
                let v = ((x * 7 + y * 13) % 200) as u8;
                img.put_pixel(x, y, Rgb([v, 255 - v, (v / 2) + 20]));
            }
        }
        let r = print_rect(&img);
        assert_eq!(r, Rect::new(30, 20, 240, 160));
    }

    #[test]
    fn landscape_windows_hug_long_edges() {
        let w = search_windows(Rect::new(0, 0, 1800, 1200), &EngineOptions::default());
        assert_eq!(w.len(), 4);
        assert_eq!(w[0].corner, Corner::BottomRight);
        assert_eq!(w[0].rect.right(), 1800);
        assert_eq!(w[0].rect.bottom(), 1200);
        assert_eq!(w[1].rotation, 180);
    }

    #[test]
    fn portrait_windows_turn_text_upright() {
        let w = search_windows(Rect::new(0, 0, 1200, 1800), &EngineOptions::default());
        assert_eq!(w[0].corner, Corner::LeftBottom);
        assert_eq!(w[0].rotation, 270);
        assert_eq!(w[1].rotation, 90);
        assert!(w.iter().all(|s| s.rect.h > s.rect.w));
    }
}
