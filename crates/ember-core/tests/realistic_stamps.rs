//! End-to-end check on drawn scans with stamps drawn the way real date backs look: LED dashes
//! with wide gaps (about a fifth of the digit height), orange or yellow-green ink, a slight
//! italic slant - next to thin red "stitching" in the same corner, which glows just like ink.
//! As with `synthetic_scans.rs`, this shows the pipeline handles these cases; it does not measure
//! accuracy on real prints.

use ember_core::{analyze_image, read_marked, EngineOptions, Rect, Status};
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

/// Alpha mask of a slanted LED date with wide dash gaps, `h` pixels high.
fn stamp_alpha(text: &str, h: usize, slant: f32) -> (Vec<f32>, usize, usize) {
    let w = h * 60 / 100;
    let t = (h * 14 / 100).max(2);
    let d = h * 22 / 100;
    let dh = (d * 4 / 10).max(1);
    let pitch = h * 78 / 100;
    let space = h * 70 / 100;
    let total = text.len() * (pitch + space) + h * 2;
    let hh = h + 8;
    let mut a = vec![0.0f32; total * hh];
    let y0 = 4usize;
    let mut fill = |x0: usize, ya: usize, x1: usize, yb: usize| {
        for y in ya..yb.min(hh) {
            let off = (slant * (y0 + h).saturating_sub(y) as f32) as usize;
            for x in (x0 + off)..(x1 + off).min(total) {
                a[y * total + x] = 1.0;
            }
        }
    };
    let mut x = 4usize;
    for ch in text.chars() {
        if ch == ' ' {
            x += space + w - pitch;
            continue;
        }
        if ch == '\'' {
            fill(x, y0, x + t, y0 + h * 28 / 100);
            x += t + h / 5;
            continue;
        }
        let segs = SEGS.iter().find(|(c, _)| *c == ch).map(|(_, s)| *s).unwrap_or("");
        let (mid, y1) = (y0 + h / 2, y0 + h);
        for s in segs.chars() {
            match s {
                'a' => fill(x + dh, y0, x + w - dh, y0 + t),
                'd' => fill(x + dh, y1 - t, x + w - dh, y1),
                'g' => fill(x + dh, mid - t / 2, x + w - dh, mid + t / 2 + 1),
                'f' => fill(x, y0 + d / 2, x + t, mid - d / 2),
                'e' => fill(x, mid + d / 2, x + t, y1 - d / 2),
                'b' => fill(x + w - t, y0 + d / 2, x + w, mid - d / 2),
                'c' => fill(x + w - t, mid + d / 2, x + w, y1 - d / 2),
                _ => {}
            }
        }
        x += pitch;
    }
    (a, total, hh)
}

/// The scan, and where the stamp ended up (with a little margin) after turning.
fn make_scan_at(text: &str, ink: [f32; 3], strength: f32, quarter_turns: u32, seed: u64) -> (RgbImage, Rect) {
    let (w, h) = (1800u32, 1200u32);
    let mut rng = Lcg(seed);
    let fx: Vec<f32> = (0..6).map(|_| rng.next() * 0.02 + 0.002).collect();
    let mut img = RgbImage::from_fn(w, h, |x, y| {
        let (xf, yf) = (x as f32, y as f32);
        let r = 110.0 + 50.0 * (xf * fx[0] + yf * fx[1]).sin();
        let g = 105.0 + 50.0 * (xf * fx[2] - yf * fx[3]).sin();
        let b = 100.0 + 50.0 * (xf * fx[4] + yf * fx[5]).cos();
        Rgb([r.clamp(0.0, 255.0) as u8, g.clamp(0.0, 255.0) as u8, b.clamp(0.0, 255.0) as u8])
    });
    // Red stitching: a line of short, thin, upright red dashes just above the stamp - they glow
    // like ink and look like a row of `1`s.
    let sy = h as usize - 190;
    for k in 0..16usize {
        let sx = w as usize - 760 + k * 30;
        for y in sy..sy + 20 {
            for x in sx..sx + 5 {
                img.put_pixel(x as u32, y as u32, Rgb([210, 45, 40]));
            }
        }
    }
    for p in img.pixels_mut() {
        for c in 0..3 {
            let n = (rng.next() - 0.5) * 14.0;
            p[c] = (p[c] as f32 + n).clamp(0.0, 255.0) as u8;
        }
    }
    let (alpha, aw, ah) = stamp_alpha(text, 36, 0.15);
    let x0 = w as usize - (w as usize * 6 / 100) - aw;
    let y0 = h as usize - (h as usize * 7 / 100) - ah;
    for y in 0..ah {
        for x in 0..aw {
            let a = alpha[y * aw + x] * strength;
            if a <= 0.0 {
                continue;
            }
            let p = img.get_pixel_mut((x0 + x) as u32, (y0 + y) as u32);
            for c in 0..3 {
                p[c] = (p[c] as f32 * (1.0 - a) + ink[c] * a) as u8;
            }
        }
    }
    let m = 20u32;
    let (bx, by, bw, bh) = (x0 as u32 - m, y0 as u32 - m, aw as u32 + 2 * m, ah as u32 + 2 * m);
    match quarter_turns % 4 {
        1 => (image::imageops::rotate90(&img), Rect::new(h - by - bh, bx, bh, bw)),
        2 => (image::imageops::rotate180(&img), Rect::new(w - bx - bw, h - by - bh, bw, bh)),
        3 => (image::imageops::rotate270(&img), Rect::new(by, w - bx - bw, bh, bw)),
        _ => (img, Rect::new(bx, by, bw, bh)),
    }
}

fn make_scan(text: &str, ink: [f32; 3], quarter_turns: u32, seed: u64) -> RgbImage {
    make_scan_at(text, ink, 1.0, quarter_turns, seed).0
}

#[test]
fn reads_wide_gap_orange_and_yellow_stamps_next_to_red_stitching() {
    let cases = [
        ("12 16 '02", "2002-12-16", [255.0, 135.0, 40.0]),
        ("3 9 '00", "2000-03-09", [215.0, 235.0, 60.0]),
    ];
    let opts = EngineOptions::default();
    let (mut right, mut wrong_but_ok) = (0, 0);
    let mut report = Vec::new();
    for (i, (text, want, ink)) in cases.iter().enumerate() {
        for q in 0..4u32 {
            let scan = make_scan(text, *ink, q, 2000 + i as u64 * 11 + q as u64);
            let a = analyze_image(&scan, &opts);
            let got = a.best.as_ref().and_then(|b| b.date.clone()).unwrap_or_default();
            let read = a.best.as_ref().map(|b| b.text.clone()).unwrap_or_default();
            report.push(format!("{text} turn {q}: read {read:?} -> {got:?} ({:?})", a.status));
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

/// Marking the stamp: a faint stamp (ink at half strength) in a box, on a scan turned any way.
/// The box is read facing outward from the nearest edge of the print - the way a stamp is printed -
/// whichever way the scan lies.
#[test]
fn marked_box_reads_a_faint_stamp_whichever_way_the_scan_lies() {
    let opts = EngineOptions::default();
    let mut right = 0;
    let mut report = Vec::new();
    for q in 0..4u32 {
        let (scan, rect) = make_scan_at("7 15 '98", [255.0, 135.0, 40.0], 0.5, q, 3000 + q as u64);
        let r = read_marked(&scan, rect, None, &opts);
        let got = r.as_ref().and_then(|r| r.date.clone()).unwrap_or_default();
        report.push(format!("turn {q}: {:?} -> {got:?} (rot {:?})", r.as_ref().map(|r| r.text.clone()), r.as_ref().map(|r| r.rotation)));
        if got == "1998-07-15" {
            right += 1;
        }
    }
    println!("{}", report.join("\n"));
    assert!(right >= 3, "only {right}/4:\n{}", report.join("\n"));
}

/// A stamp is always printed facing outward from the nearest edge of the print. A box drawn round one
/// that is the wrong way up must not be turned round to read it.
#[test]
fn a_marked_box_never_turns_an_upside_down_stamp_round_to_read_it() {
    let opts = EngineOptions::default();
    let (mut scan, rect) = make_scan_at("7 15 '98", [255.0, 135.0, 40.0], 0.5, 0, 3000);
    // The right way up it reads: this is the same scan the test above reads.
    let upright = read_marked(&scan, rect, None, &opts);
    assert_eq!(upright.and_then(|r| r.date).as_deref(), Some("1998-07-15"));
    // Now turn just the stamp's own box upside down, in place.
    let r = rect.clamp_to(scan.width(), scan.height());
    let patch = image::imageops::crop_imm(&scan, r.x, r.y, r.w, r.h).to_image();
    let patch = image::imageops::rotate180(&patch);
    image::imageops::replace(&mut scan, &patch, r.x as i64, r.y as i64);
    let flipped = read_marked(&scan, rect, None, &opts);
    let date = flipped.and_then(|r| r.date);
    assert_ne!(date.as_deref(), Some("1998-07-15"), "an upside-down stamp was turned round and read");
}

/// What a click on a corner reads, the automatic search must read too. On real scans a stamp that
/// clicking its corner found at once came out of a normal scan as a wrong date, because the automatic
/// second look and the click were two different readers. The one place that can be wrong by one scan is
/// allowed (a window with no stamp can read a stray date), so at most one turn may disagree.
#[test]
fn the_automatic_search_finds_what_a_click_on_the_corner_finds() {
    let opts = EngineOptions::default();
    let (mut clicks_find, mut auto_finds) = (0, 0);
    let mut report = Vec::new();
    for q in 0..4u32 {
        let (scan, _) = make_scan_at("7 15 '98", [255.0, 135.0, 40.0], 0.5, q, 4000 + q as u64);
        let auto = analyze_image(&scan, &opts);
        let auto_date = auto.best.as_ref().and_then(|b| b.date.clone()).unwrap_or_default();
        let clicked: Vec<String> = auto
            .windows
            .iter()
            .filter_map(|w| read_marked(&scan, w.rect, Some(w.rotation), &opts))
            .filter_map(|r| r.date)
            .collect();
        report.push(format!("turn {q}: automatic {auto_date:?} ({:?}), corner clicks {clicked:?}", auto.status));
        if clicked.iter().any(|d| d == "1998-07-15") {
            clicks_find += 1;
            if auto_date == "1998-07-15" {
                auto_finds += 1;
            }
        }
    }
    println!("{}", report.join("\n"));
    assert!(auto_finds + 1 >= clicks_find, "a click found the date on {clicks_find} turn(s) but the automatic search on {auto_finds}:\n{}", report.join("\n"));
}
