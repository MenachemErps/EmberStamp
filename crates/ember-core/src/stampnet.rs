//! The trained stamp reader: a small convolutional network that reads a crop of a stamp row the
//! way a person does - from the pixels, not from a thresholded mask.
//!
//! It was trained (`tools/stampnet/train.py`) on generated date stamps: LED dashes, dot matrix
//! and solid seven-segment digits in orange, red, yellow and yellow-green, slanted, faint or
//! burnt out, on stripes, leaves, red stitching and white walls, blurred and grainy. Crops with
//! no stamp, or an upside-down one, were labelled "nothing", so it learned not to invent dates.
//!
//! Layout (must match `train.py`): the crop is scaled to 32 px high (at most 256 wide), each
//! image is normalised by its own mean and spread, five 3x3 convolutions turn it into 64
//! columns, two 1-D convolutions add context and a CTC head gives, per column, the probability
//! of blank / 0-9 / apostrophe / space. A prefix beam search turns that into the most likely
//! texts with their probabilities; the first one that is a real date wins and its probability
//! (summed over texts meaning the same date) is the confidence.
//!
//! When the most likely text is *not* a usable date (a year outside the range, a stray character), [`read`]
//! does not just take the first usable text further down the list: `constrain` scores a wider set of readings
//! with the reader's own probabilities, and answers "no date" (saying why) rather than a very unlikely guess.
//!
//! Which reader is used: the one built into the program, unless [`install_override`] has switched to another
//! (one the app trained from your own stamps). [`clear_override`] goes back.
//!
//! Pure Rust, no runtime to install: about 80 million multiply-adds per crop.

use crate::constrain;
use crate::date_parse::{self, DateCandidate};
use crate::diag;
use crate::model::EngineOptions;
use image::RgbImage;
use std::collections::HashMap;
use std::sync::{OnceLock, RwLock};

pub const H_IN: usize = 32;
pub const W_IN: usize = 256;
pub const T_OUT: usize = W_IN / 4;
/// Class `i + 1` is `ALPHABET[i]`; class 0 is the CTC blank.
pub const ALPHABET: &[u8] = b"0123456789' ";
pub const CLASSES: usize = 13;

static MODEL_BYTES: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/stampnet.bin"));
#[cfg_attr(not(test), allow(dead_code))]
static CHECK_BYTES: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/stampnet_check.bin"));

struct Layer {
    w: Vec<f32>,
    b: Vec<f32>,
    out_c: usize,
    in_c: usize,
}

pub struct Net {
    convs: Vec<Layer>,
    t1: Layer,
    t2: Layer,
    fc: Layer,
}

struct Reader<'a> {
    b: &'a [u8],
    pos: usize,
}

impl<'a> Reader<'a> {
    fn u32(&mut self) -> Option<u32> {
        let s = self.b.get(self.pos..self.pos + 4)?;
        self.pos += 4;
        Some(u32::from_le_bytes([s[0], s[1], s[2], s[3]]))
    }
    fn f32s(&mut self, n: usize) -> Option<Vec<f32>> {
        let s = self.b.get(self.pos..self.pos + 4 * n)?;
        self.pos += 4 * n;
        Some(s.chunks_exact(4).map(|c| f32::from_le_bytes([c[0], c[1], c[2], c[3]])).collect())
    }
}

/// Read one weight + bias pair, checking the shape is `[out_c, in_c, k...]`.
fn layer(r: &mut Reader, out_c: usize, in_c: usize, kernel: &[usize]) -> Option<Layer> {
    let nd = r.u32()? as usize;
    if nd != 2 + kernel.len() {
        return None;
    }
    let mut dims = Vec::with_capacity(nd);
    for _ in 0..nd {
        dims.push(r.u32()? as usize);
    }
    let mut want = vec![out_c, in_c];
    want.extend_from_slice(kernel);
    if dims != want {
        return None;
    }
    let w = r.f32s(dims.iter().product())?;
    if r.u32()? != 1 || r.u32()? as usize != out_c {
        return None;
    }
    let b = r.f32s(out_c)?;
    Some(Layer { w, b, out_c, in_c })
}

const CONVS: [(usize, usize); 5] = [(3, 24), (24, 48), (48, 64), (64, 64), (64, 96)];

/// Load a reader from an `ESN1` file's bytes. `None` when it is not a valid reader file.
pub fn parse(bytes: &[u8]) -> Option<Net> {
    if bytes.len() < 8 || &bytes[..4] != b"ESN1" {
        return None;
    }
    let mut r = Reader { b: bytes, pos: 4 };
    if r.u32()? != 16 {
        return None;
    }
    let mut convs = Vec::new();
    for (i, o) in CONVS {
        convs.push(layer(&mut r, o, i, &[3, 3])?);
    }
    let t1 = layer(&mut r, 128, 192, &[3])?;
    let t2 = layer(&mut r, 128, 128, &[3])?;
    let fc = layer(&mut r, CLASSES, 128, &[1])?;
    Some(Net { convs, t1, t2, fc })
}

/// The reader built into the program, if this build has one.
fn builtin() -> Option<&'static Net> {
    static NET: OnceLock<Option<Net>> = OnceLock::new();
    NET.get_or_init(|| parse(MODEL_BYTES)).as_ref()
}

/// A reader the app switched to at run time (see [`install_override`]).
static OVERRIDE: RwLock<Option<&'static Net>> = RwLock::new(None);

/// The reader in use: the switched-to one if there is one, else the built-in one.
pub fn net() -> Option<&'static Net> {
    if let Ok(g) = OVERRIDE.read() {
        if let Some(n) = *g {
            return Some(n);
        }
    }
    builtin()
}

/// True when the trained reader is available (built in or switched to).
pub fn available() -> bool {
    net().is_some()
}

/// True when a reader other than the built-in one is in use.
pub fn using_override() -> bool {
    OVERRIDE.read().map(|g| g.is_some()).unwrap_or(false)
}

/// Switch to the reader in `bytes` (an `ESN1` file) for everything read from now on. The file must load and give
/// real numbers for a test picture; otherwise nothing changes. A read already under way finishes with the reader it
/// started with. (The old reader's memory is not freed: switching is rare, and a few megabytes is cheaper than a
/// lock on every read.)
pub fn install_override(bytes: &[u8]) -> Result<(), String> {
    let net = parse(bytes).ok_or_else(|| "that is not a reader file, or it is damaged".to_string())?;
    let probe = vec![0.1f32; 3 * H_IN * W_IN];
    let out = logits(&net, &probe);
    if out.len() != T_OUT * CLASSES || out.iter().any(|v| !v.is_finite()) {
        return Err("that reader file does not give sensible numbers".to_string());
    }
    let leaked: &'static Net = Box::leak(Box::new(net));
    match OVERRIDE.write() {
        Ok(mut g) => {
            *g = Some(leaked);
            Ok(())
        }
        Err(_) => Err("the reader is busy; try again".to_string()),
    }
}

/// Go back to the reader built into the program.
pub fn clear_override() {
    if let Ok(mut g) = OVERRIDE.write() {
        *g = None;
    }
}

/// Crop -> network input (3 x 32 x 256, channel-major). Mirrors `synth.prepare` in Python.
pub fn prepare(rgb: &RgbImage) -> Vec<f32> {
    let (w, h) = (rgb.width().max(1) as f32, rgb.height().max(1) as f32);
    let nw = ((w * H_IN as f32 / h).round() as usize).clamp(8, W_IN);
    let small = image::imageops::resize(rgb, nw as u32, H_IN as u32, image::imageops::FilterType::Triangle);
    let n = (nw * H_IN * 3) as f64;
    let mut sum = 0.0f64;
    let mut sq = 0.0f64;
    for p in small.pixels() {
        for c in 0..3 {
            let v = p[c] as f64 / 255.0;
            sum += v;
            sq += v * v;
        }
    }
    let mean = sum / n;
    let sd = (sq / n - mean * mean).max(0.0).sqrt();
    let scale = 1.0 / (sd + 0.05);
    let mut out = vec![0.0f32; 3 * H_IN * W_IN];
    for (x, y, p) in small.enumerate_pixels() {
        for c in 0..3 {
            let v = (p[c] as f64 / 255.0 - mean) * scale;
            out[c * H_IN * W_IN + y as usize * W_IN + x as usize] = v as f32;
        }
    }
    out
}

/// 3x3 convolution, padding 1, then ReLU. `x` is `in_c x h x w`.
fn conv3x3_relu(x: &[f32], h: usize, w: usize, l: &Layer) -> Vec<f32> {
    let hw = h * w;
    let mut out = vec![0.0f32; l.out_c * hw];
    for o in 0..l.out_c {
        let plane = &mut out[o * hw..(o + 1) * hw];
        plane.fill(l.b[o]);
        for i in 0..l.in_c {
            let src = &x[i * hw..(i + 1) * hw];
            for ky in 0..3usize {
                for kx in 0..3usize {
                    let wv = l.w[((o * l.in_c + i) * 3 + ky) * 3 + kx];
                    if wv == 0.0 {
                        continue;
                    }
                    let (x0, x1) = match kx {
                        0 => (1, w),
                        2 => (0, w - 1),
                        _ => (0, w),
                    };
                    for y in 0..h {
                        let sy = y as isize + ky as isize - 1;
                        if sy < 0 || sy >= h as isize {
                            continue;
                        }
                        let srow = &src[sy as usize * w..(sy as usize + 1) * w];
                        let drow = &mut plane[y * w..(y + 1) * w];
                        for xx in x0..x1 {
                            drow[xx] += wv * srow[xx + kx - 1];
                        }
                    }
                }
            }
        }
        for v in plane.iter_mut() {
            if *v < 0.0 {
                *v = 0.0;
            }
        }
    }
    out
}

fn max_pool(x: &[f32], c: usize, h: usize, w: usize, ph: usize, pw: usize) -> (Vec<f32>, usize, usize) {
    let (oh, ow) = (h / ph, w / pw);
    let mut out = vec![f32::NEG_INFINITY; c * oh * ow];
    for ch in 0..c {
        for y in 0..oh * ph {
            for xx in 0..ow * pw {
                let v = x[ch * h * w + y * w + xx];
                let o = &mut out[ch * oh * ow + (y / ph) * ow + xx / pw];
                if v > *o {
                    *o = v;
                }
            }
        }
    }
    (out, oh, ow)
}

/// 1-D convolution over `t` steps with kernel size `k` (1 or 3) and dilation `dil`.
fn conv1d(x: &[f32], t: usize, l: &Layer, k: usize, dil: usize, relu: bool) -> Vec<f32> {
    let mut out = vec![0.0f32; l.out_c * t];
    for o in 0..l.out_c {
        let row = &mut out[o * t..(o + 1) * t];
        row.fill(l.b[o]);
        for i in 0..l.in_c {
            let src = &x[i * t..(i + 1) * t];
            for kk in 0..k {
                let wv = l.w[(o * l.in_c + i) * k + kk];
                if wv == 0.0 {
                    continue;
                }
                let off = (kk as isize - (k as isize / 2)) * dil as isize;
                for (tt, d) in row.iter_mut().enumerate() {
                    let s = tt as isize + off;
                    if s >= 0 && s < t as isize {
                        *d += wv * src[s as usize];
                    }
                }
            }
        }
        if relu {
            for v in row.iter_mut() {
                if *v < 0.0 {
                    *v = 0.0;
                }
            }
        }
    }
    out
}

/// Raw scores, `T_OUT x CLASSES` (time-major).
pub fn logits(net: &Net, input: &[f32]) -> Vec<f32> {
    let pools: [Option<(usize, usize)>; 5] = [Some((2, 2)), Some((2, 2)), None, Some((2, 1)), Some((2, 1))];
    let (mut x, mut h, mut w) = (input.to_vec(), H_IN, W_IN);
    for (l, pool) in net.convs.iter().zip(pools.iter()) {
        x = conv3x3_relu(&x, h, w, l);
        if let Some((ph, pw)) = pool {
            let (p, nh, nw) = max_pool(&x, l.out_c, h, w, *ph, *pw);
            x = p;
            h = nh;
            w = nw;
        }
    }
    // 96 x 2 x 64 is already laid out as 192 features x 64 steps.
    debug_assert_eq!((h, w), (2, T_OUT));
    let x = conv1d(&x, T_OUT, &net.t1, 3, 1, true);
    let x = conv1d(&x, T_OUT, &net.t2, 3, 2, true);
    let y = conv1d(&x, T_OUT, &net.fc, 1, 1, false);
    let mut out = vec![0.0f32; T_OUT * CLASSES];
    for c in 0..CLASSES {
        for t in 0..T_OUT {
            out[t * CLASSES + c] = y[c * T_OUT + t];
        }
    }
    out
}

/// Log-probabilities per step, `T_OUT x CLASSES`.
pub fn log_probs(net: &Net, input: &[f32]) -> Vec<f32> {
    let mut lp = logits(net, input);
    for row in lp.chunks_mut(CLASSES) {
        let mx = row.iter().copied().fold(f32::NEG_INFINITY, f32::max);
        let lse = mx + row.iter().map(|v| (v - mx).exp()).sum::<f32>().ln();
        for v in row.iter_mut() {
            *v -= lse;
        }
    }
    lp
}

fn lse(a: f64, b: f64) -> f64 {
    if a == f64::NEG_INFINITY {
        return b;
    }
    if b == f64::NEG_INFINITY {
        return a;
    }
    let m = a.max(b);
    m + ((a - m).exp() + (b - m).exp()).ln()
}

/// One spelling for the year's apostrophe: a digit right against it gets a space (`8 8'03` -> `8 8 '03`).
///
/// A stamp prints a small gap before the apostrophe, and the labels the reader was trained on are
/// inconsistent about it (some were typed `8 8 '03`, others `8 17'03`), so the network writes one or
/// the other for the same stamp. `decode` needs three groups, so `8 8'03` would be thrown away.
/// Both mean the same, and beams that differ only by this gap are merged in `beam_search`.
pub fn tidy(text: &str) -> String {
    let mut out = String::with_capacity(text.len() + 2);
    let mut after_digit = false;
    for ch in text.split_whitespace().collect::<Vec<_>>().join(" ").chars() {
        if ch == '\'' && after_digit {
            out.push(' ');
        }
        out.push(ch);
        after_digit = ch.is_ascii_digit();
    }
    out
}

/// CTC prefix beam search. Returns texts (trimmed) with their log-probability, best first.
/// Unlike greedy decoding this keeps doubled digits (`'00`, `11`) apart properly.
pub fn beam_search(lp: &[f32], width: usize) -> Vec<(String, f64)> {
    let steps = lp.len() / CLASSES;
    let neg = f64::NEG_INFINITY;
    // prefix -> (ends in blank, ends in non-blank)
    let mut beams: Vec<(Vec<u8>, f64, f64)> = vec![(Vec::new(), 0.0, neg)];
    for t in 0..steps {
        let row = &lp[t * CLASSES..(t + 1) * CLASSES];
        let mut next: HashMap<Vec<u8>, (f64, f64)> = HashMap::new();
        for (prefix, pb, pnb) in &beams {
            let total = lse(*pb, *pnb);
            let e = next.entry(prefix.clone()).or_insert((neg, neg));
            e.0 = lse(e.0, total + row[0] as f64);
            for c in 1..CLASSES {
                let p = row[c] as f64;
                if p < -14.0 {
                    continue;
                }
                let ch = c as u8;
                let mut np = prefix.clone();
                np.push(ch);
                if prefix.last() == Some(&ch) {
                    // Same character again: only a new one after a blank; otherwise it continues.
                    let e = next.entry(np).or_insert((neg, neg));
                    e.1 = lse(e.1, pb + p);
                    let e = next.entry(prefix.clone()).or_insert((neg, neg));
                    e.1 = lse(e.1, pnb + p);
                } else {
                    let e = next.entry(np).or_insert((neg, neg));
                    e.1 = lse(e.1, total + p);
                }
            }
        }
        let mut v: Vec<(Vec<u8>, f64, f64)> = next.into_iter().map(|(k, (a, b))| (k, a, b)).collect();
        v.sort_by(|a, b| lse(b.1, b.2).partial_cmp(&lse(a.1, a.2)).unwrap_or(std::cmp::Ordering::Equal));
        v.truncate(width);
        beams = v;
    }
    // Texts that differ only by spacing (including the gap before the year's apostrophe) are the same reading.
    let mut merged: Vec<(String, f64)> = Vec::new();
    for (prefix, pb, pnb) in beams {
        let text: String = prefix.iter().map(|&c| ALPHABET[c as usize - 1] as char).collect();
        let text = tidy(&text);
        let p = lse(pb, pnb);
        match merged.iter_mut().find(|(t, _)| *t == text) {
            Some(m) => m.1 = lse(m.1, p),
            None => merged.push((text, p)),
        }
    }
    merged.sort_by(|a, b| b.1.partial_cmp(&a.1).unwrap_or(std::cmp::Ordering::Equal));
    merged
}

#[derive(Debug, Clone)]
pub struct NetRead {
    /// The date as printed, e.g. `2 18 '99`, or the best raw text when no date was read.
    pub text: String,
    /// 0-1: probability the network gives to texts meaning this date (0 when no date).
    pub confidence: f32,
    /// Date interpretations of `text`, most plausible first (empty when no date).
    pub dates: Vec<DateCandidate>,
}

/// Read an upright crop around one stamp row. `None` when no model is bundled.
pub fn read(crop: &RgbImage, opts: &EngineOptions) -> Option<NetRead> {
    read_outcome(crop, opts).map(|(r, _)| r)
}

/// [`read`], and how the reading came about (`constrain::Outcome`): the reader's own reading, one a
/// neighbouring photo's date settled, the closest usable reading when its top text was not a date, or no
/// date at all (with the reason). The detailed log says what happened whenever it is not the plain case.
pub fn read_outcome(crop: &RgbImage, opts: &EngineOptions) -> Option<(NetRead, constrain::Outcome)> {
    let net = net()?;
    read_outcome_with(net, crop, opts)
}

/// [`read_outcome`] with a reader of your choosing (the app uses it to test a reader it has just trained before
/// switching to it).
pub fn read_outcome_with(net: &Net, crop: &RgbImage, opts: &EngineOptions) -> Option<(NetRead, constrain::Outcome)> {
    if crop.width() < 4 || crop.height() < 4 {
        return None;
    }
    let lp = log_probs(net, &prepare(crop));
    let beams = beam_search(&lp, 16);
    let (read, outcome) = constrain::decide(&lp, &beams, opts);
    match &outcome {
        constrain::Outcome::Normal => {}
        constrain::Outcome::Hinted => diag::note(diag::DETAIL, || {
            format!("  reader: {:?} - the neighbouring photos' dates helped (confidence {:.2})", read.text, read.confidence)
        }),
        constrain::Outcome::Constrained => diag::note(diag::DETAIL, || {
            format!(
                "  reader: its top reading {:?} was not a usable date; the closest usable reading is {:?} (confidence {:.2})",
                beams.first().map(|b| b.0.as_str()).unwrap_or(""),
                read.text,
                read.confidence
            )
        }),
        constrain::Outcome::Rejected(why) => diag::note(diag::DETAIL, || {
            let mut s = format!("  reader: no usable date - it saw {:?} (probability {:.2})", why.top_text, why.top_p);
            if let Some(d) = why.out_of_range {
                s.push_str(&format!(": {d} is outside the year range ({}-{})", opts.min_year, opts.max_year));
            } else if let Some((t, p)) = &why.closest {
                s.push_str(&format!("; the closest usable reading {t:?} has probability {p:.3}, too unlikely"));
            }
            s
        }),
    }
    Some((read, outcome))
}

/// Pick the most likely text that is a real date. Only exact three-group readings count: the
/// network sees the spacing, so re-splitting its digits would just be guessing.
pub fn decode(beams: &[(String, f64)], opts: &EngineOptions) -> NetRead {
    let raw = beams.first().map(|b| b.0.clone()).unwrap_or_default();
    let mut best: Option<(String, Vec<DateCandidate>)> = None;
    let mut mass = 0.0f64;
    for (text, lp) in beams {
        if text.split_whitespace().count() != 3 {
            continue;
        }
        let dates = date_parse::parse(text, opts);
        let Some(first) = dates.first() else { continue };
        let same = best.as_ref().map(|(_, bd)| bd[0].date == first.date);
        match same {
            None => {
                mass += lp.exp();
                best = Some((text.clone(), dates));
            }
            Some(true) => mass += lp.exp(),
            Some(false) => {}
        }
    }
    match best {
        Some((text, dates)) => NetRead { text, confidence: (mass as f32).clamp(0.0, 1.0), dates },
        None => NetRead { text: raw, confidence: 0.0, dates: Vec::new() },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Log-probs from a list of (class, probability) per step; the rest goes to blank.
    fn steps(seq: &[(usize, f32)]) -> Vec<f32> {
        let mut lp = Vec::new();
        for &(c, p) in seq {
            let mut row = vec![((1.0 - p) / (CLASSES - 1) as f32).max(1e-6); CLASSES];
            row[c] = p;
            lp.extend(row.iter().map(|v| v.ln()));
        }
        lp
    }

    fn cls(ch: char) -> usize {
        ALPHABET.iter().position(|&a| a as char == ch).unwrap() + 1
    }

    #[test]
    fn beam_keeps_doubled_digits_apart() {
        let z = cls('0');
        // 0, blank, 0  -> "00"
        let lp = steps(&[(z, 0.95), (0, 0.95), (z, 0.95)]);
        assert_eq!(beam_search(&lp, 8)[0].0, "00");
        // 0, 0 -> "0"
        let lp = steps(&[(z, 0.95), (z, 0.95)]);
        assert_eq!(beam_search(&lp, 8)[0].0, "0");
    }

    #[test]
    fn tidy_gives_the_year_apostrophe_its_gap() {
        assert_eq!(tidy("8 8'03"), "8 8 '03");
        assert_eq!(tidy("8 8 '03"), "8 8 '03");
        assert_eq!(tidy("12  22'03"), "12 22 '03");
        assert_eq!(tidy(" 6 17'03 "), "6 17 '03");
        // year first: the apostrophe already starts its group, nothing to add
        assert_eq!(tidy("'03 7 6"), "'03 7 6");
        assert_eq!(tidy("7 6"), "7 6");
        assert_eq!(tidy(""), "");
    }

    #[test]
    fn a_reading_without_the_gap_is_still_three_groups_after_tidy() {
        let opts = EngineOptions::default();
        for raw in ["8 8'03", "6 17'03", "1 21'04"] {
            let r = decode(&[(tidy(raw), 0.0)], &opts);
            assert!(!r.dates.is_empty(), "{raw} should read as a date once the gap is restored");
        }
    }

    #[test]
    fn decode_prefers_a_real_date_and_rejects_resplits() {
        let opts = EngineOptions::default();
        let beams = vec![("2 18 '99".to_string(), (0.7f64).ln()), ("2 16 '99".to_string(), (0.2f64).ln())];
        let r = decode(&beams, &opts);
        assert_eq!(r.text, "2 18 '99");
        assert_eq!(r.dates[0].date.to_string(), "1999-02-18");
        assert!((r.confidence - 0.7).abs() < 1e-3);
        // Two groups are not a date for the network reader, even if the digits could be split.
        let r = decode(&[("218 '99".to_string(), 0.0)], &opts);
        assert!(r.dates.is_empty());
    }

    #[test]
    fn bundled_model_matches_python() {
        let Some(net) = builtin() else {
            eprintln!("no stamp reader bundled in this build; skipping the parity check");
            return;
        };
        assert!(CHECK_BYTES.len() > 8 && &CHECK_BYTES[..4] == b"ESC1", "model without its check file");
        let mut r = Reader { b: CHECK_BYTES, pos: 4 };
        let n_in = r.u32().unwrap() as usize;
        let input = r.f32s(n_in).unwrap();
        let n_out = r.u32().unwrap() as usize;
        let want = r.f32s(n_out).unwrap();
        let got = logits(net, &input);
        assert_eq!(got.len(), want.len());
        let worst = got.iter().zip(want.iter()).map(|(a, b)| (a - b).abs()).fold(0.0f32, f32::max);
        assert!(worst < 2e-3, "Rust and Python disagree by {worst}");
    }

    #[test]
    fn a_file_that_is_not_a_reader_is_refused_and_changes_nothing() {
        assert!(parse(b"nonsense").is_none());
        assert!(install_override(b"nonsense").is_err());
        assert!(install_override(b"ESN1").is_err());
    }
}
