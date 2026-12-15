//! End-to-end check on drawn scans: a photo-like background, red distractors, a scanner-bed
//! border and an orange dashed LED date in the bottom-right corner of the frame, scanned in all
//! four orientations. This proves the pipeline works on the kind of picture it is built for; it
//! is not a measure of accuracy on real prints.

use ember_core::{analyze_image, EngineOptions, Status};
use image::{Rgb, RgbImage};

struct Lcg(u64);
impl Lcg {
    fn next(&mut self) -> f32 {
        self.0 = self.0.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
        ((self.0 >> 33) as f32) / (u32::MAX >> 1) as f32
    }
}

const SEGS: [(char, &str); 10] = [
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

/// Alpha mask (0-1) of a dashed seven-segment date, `h` pixels high.
fn stamp_alpha(text: &str, h: usize) -> (Vec<f32>, usize, usize) {
    let w = h * 55 / 100;
    let t = (h * 14 / 100).max(2);
    let gap = h * 3 / 10;
    let space = h * 7 / 10;
    let total = text.len() * (w + gap + space) + 4;
    let hh = h + 4;
    let mut a = vec![0.0f32; total * hh];
    let mut fill = |x0: usize, y0: usize, x1: usize, y1: usize| {
        for y in y0..y1.min(hh) {
            for x in x0..x1.min(total) {
                a[y * total + x] = 1.0;
            }
        }
    };
    let mut x = 2usize;
    for ch in text.chars() {
        if ch == ' ' {
            x += space;
            continue;
        }
        if ch == '\'' {
            fill(x, 2, x + t, 2 + h * 3 / 10);
            x += t + gap;
            continue;
        }
        let segs = SEGS.iter().find(|(c, _)| *c == ch).map(|(_, s)| *s).unwrap_or("");
        let ox = if ch == '1' { 0 } else { w - t };
        let d = t * 6 / 10;
        let (y0, mid, y1) = (2, 2 + h / 2, 2 + h);
        for s in segs.chars() {
            match s {
                'a' => fill(x + d, y0, x + w - d, y0 + t),
                'd' => fill(x + d, y1 - t, x + w - d, y1),
                'g' => fill(x + d, mid - t / 2, x + w - d, mid + t / 2 + 1),
                'f' => fill(x, y0 + d, x + t, mid - d),
                'e' => fill(x, mid + d, x + t, y1 - d),
                'b' => fill(x + ox, y0 + d, x + ox + t, mid - d),
                'c' => fill(x + ox, mid + d, x + ox + t, y1 - d),
                _ => {}
            }
        }
        x += if ch == '1' { t + gap } else { w + gap };
    }
    // soft edges + glow
    let mut soft = a.clone();
    for _ in 0..2 {
        let src = soft.clone();
        for y in 1..hh - 1 {
            for xx in 1..total - 1 {
                let mut s = 0.0;
                for dy in 0..3 {
                    for dx in 0..3 {
                        s += src[(y + dy - 1) * total + xx + dx - 1];
                    }
                }
                soft[y * total + xx] = s / 9.0;
            }
        }
    }
    for i in 0..a.len() {
        a[i] = (a[i] * 0.6 + soft[i] * 0.7).min(1.0);
    }
    (a, total, hh)
}

fn make_scan(text: &str, quarter_turns: u32, seed: u64) -> RgbImage {
    let (w, h) = (1800u32, 1200u32);
    let mut rng = Lcg(seed);
    let fx: Vec<f32> = (0..9).map(|_| rng.next() * 0.02 + 0.002).collect();
    let mut img = RgbImage::from_fn(w, h, |x, y| {
        let (xf, yf) = (x as f32, y as f32);
        let r = 120.0 + 60.0 * (xf * fx[0] + yf * fx[1]).sin() + 30.0 * (yf * fx[2]).cos();
        let g = 110.0 + 60.0 * (xf * fx[3] - yf * fx[4]).sin() + 30.0 * (xf * fx[5]).cos();
        let b = 100.0 + 60.0 * (xf * fx[6] + yf * fx[7]).cos() + 30.0 * (yf * fx[8]).sin();
        Rgb([r.clamp(0.0, 255.0) as u8, g.clamp(0.0, 255.0) as u8, b.clamp(0.0, 255.0) as u8])
    });
    // red/orange distractors: a jumper, a wall
    for _ in 0..4 {
        let (cx, cy, rad) = (rng.next() * w as f32, rng.next() * h as f32, 60.0 + rng.next() * 160.0);
        for y in 0..h {
            for x in 0..w {
                let (dx, dy) = (x as f32 - cx, y as f32 - cy);
                if dx * dx + dy * dy < rad * rad {
                    let p = img.get_pixel_mut(x, y);
                    *p = Rgb([(p[0] as f32 * 0.3 + 140.0) as u8, (p[1] as f32 * 0.3 + 63.0) as u8, (p[2] as f32 * 0.3 + 35.0) as u8]);
                }
            }
        }
    }
    // noise
    for p in img.pixels_mut() {
        for c in 0..3 {
            let n = (rng.next() - 0.5) * 16.0;
            p[c] = (p[c] as f32 + n).clamp(0.0, 255.0) as u8;
        }
    }
    // the stamp, bottom right of the frame
    let (alpha, aw, ah) = stamp_alpha(text, 36);
    let x0 = w as usize - (w as usize * 6 / 100) - aw;
    let y0 = h as usize - (h as usize * 7 / 100) - ah;
    for y in 0..ah {
        for x in 0..aw {
            let a = alpha[y * aw + x];
            if a <= 0.0 {
                continue;
            }
            let p = img.get_pixel_mut((x0 + x) as u32, (y0 + y) as u32);
            let ink = [255.0, 135.0, 40.0];
            for c in 0..3 {
                p[c] = (p[c] as f32 * (1.0 - a) + ink[c] * a) as u8;
            }
        }
    }
    let turned = match quarter_turns % 4 {
        1 => image::imageops::rotate90(&img),
        2 => image::imageops::rotate180(&img),
        3 => image::imageops::rotate270(&img),
        _ => img,
    };
    // white scanner bed around the print
    let b = 40;
    let mut bed = RgbImage::from_pixel(turned.width() + 2 * b, turned.height() + 2 * b + 30, Rgb([246, 246, 246]));
    image::imageops::replace(&mut bed, &turned, b as i64, b as i64);
    bed
}

#[test]
fn reads_stamps_in_every_orientation() {
    let cases = [("'98 7 15", "1998-07-15"), ("12 25 '03", "2003-12-25")];
    let opts = EngineOptions::default();
    let mut right = 0;
    let mut wrong_but_ok = 0;
    let mut report = Vec::new();
    for (i, (text, want)) in cases.iter().enumerate() {
        for q in 0..4u32 {
            let scan = make_scan(text, q, 1000 + i as u64 * 7 + q as u64);
            let a = analyze_image(&scan, &opts);
            let got = a.best.as_ref().and_then(|b| b.date.clone()).unwrap_or_default();
            let read = a.best.as_ref().map(|b| b.text.clone()).unwrap_or_default();
            report.push(format!("{text} turn {q}: read {read:?} -> {got:?} ({:?}, {} ms)", a.status, a.elapsed_ms));
            if got == *want {
                right += 1;
            } else if a.status == Status::Ok {
                wrong_but_ok += 1;
            }
        }
    }
    println!("{}", report.join("\n"));
    assert_eq!(wrong_but_ok, 0, "a wrong date was marked ok:\n{}", report.join("\n"));
    assert!(right >= 6, "only {right}/8 read correctly:\n{}", report.join("\n"));
}

#[test]
fn blank_print_has_no_stamp() {
    let mut scan = make_scan("1", 0, 5);
    // paint over the lone '1' so there is nothing at all
    for y in 1000..1240 {
        for x in 1500..1880 {
            if x < scan.width() && y < scan.height() {
                scan.put_pixel(x, y, Rgb([90, 100, 110]));
            }
        }
    }
    let a = analyze_image(&scan, &EngineOptions::default());
    assert_ne!(a.status, Status::Ok);
}
