//! Small, dependency-free image primitives: float planes, binary masks, separable min/max
//! filters, Otsu thresholding, connected components and blur. Kept simple and allocation-light
//! because they run on a few corner crops per scan, not on the whole picture.

use std::collections::VecDeque;

/// A single-channel float image.
#[derive(Debug, Clone)]
pub struct Plane {
    pub w: usize,
    pub h: usize,
    pub data: Vec<f32>,
}

impl Plane {
    pub fn new(w: usize, h: usize) -> Self {
        Plane { w, h, data: vec![0.0; w * h] }
    }
    #[inline]
    pub fn get(&self, x: usize, y: usize) -> f32 {
        self.data[y * self.w + x]
    }
    #[inline]
    pub fn set(&mut self, x: usize, y: usize, v: f32) {
        self.data[y * self.w + x] = v;
    }
}

/// A binary image.
#[derive(Debug, Clone)]
pub struct Mask {
    pub w: usize,
    pub h: usize,
    pub data: Vec<bool>,
}

impl Mask {
    pub fn new(w: usize, h: usize) -> Self {
        Mask { w, h, data: vec![false; w * h] }
    }
    #[inline]
    pub fn get(&self, x: usize, y: usize) -> bool {
        self.data[y * self.w + x]
    }
    #[inline]
    pub fn set(&mut self, x: usize, y: usize, v: bool) {
        self.data[y * self.w + x] = v;
    }
    pub fn count(&self) -> usize {
        self.data.iter().filter(|&&b| b).count()
    }
    /// Copy out a sub-rectangle (clipped to the mask).
    pub fn crop(&self, x0: usize, y0: usize, w: usize, h: usize) -> Mask {
        let x0 = x0.min(self.w);
        let y0 = y0.min(self.h);
        let w = w.min(self.w - x0);
        let h = h.min(self.h - y0);
        let mut out = Mask::new(w, h);
        for y in 0..h {
            for x in 0..w {
                out.set(x, y, self.get(x0 + x, y0 + y));
            }
        }
        out
    }
}

/// Running minimum (or maximum) over a centred window of radius `r` along a 1-D slice,
/// using a monotonic deque: O(n) regardless of the radius.
fn running_extreme(src: &[f32], r: usize, out: &mut [f32], want_min: bool) {
    let n = src.len();
    if n == 0 {
        return;
    }
    let mut dq: VecDeque<usize> = VecDeque::with_capacity(2 * r + 2);
    let mut next = 0usize;
    for i in 0..n {
        let hi = (i + r).min(n - 1);
        while next <= hi {
            let v = src[next];
            while let Some(&b) = dq.back() {
                let worse = if want_min { src[b] >= v } else { src[b] <= v };
                if worse {
                    dq.pop_back();
                } else {
                    break;
                }
            }
            dq.push_back(next);
            next += 1;
        }
        let lo = i.saturating_sub(r);
        while let Some(&f) = dq.front() {
            if f < lo {
                dq.pop_front();
            } else {
                break;
            }
        }
        out[i] = src[*dq.front().expect("deque never empty here")];
    }
}

/// Separable square min or max filter with side `k` (rounded to an odd number).
fn extreme_filter(p: &Plane, k: usize, want_min: bool) -> Plane {
    let r = k / 2;
    let mut tmp = Plane::new(p.w, p.h);
    let mut row_out = vec![0.0f32; p.w];
    for y in 0..p.h {
        let row = &p.data[y * p.w..(y + 1) * p.w];
        running_extreme(row, r, &mut row_out, want_min);
        tmp.data[y * p.w..(y + 1) * p.w].copy_from_slice(&row_out);
    }
    let mut out = Plane::new(p.w, p.h);
    let mut col = vec![0.0f32; p.h];
    let mut col_out = vec![0.0f32; p.h];
    for x in 0..p.w {
        for y in 0..p.h {
            col[y] = tmp.data[y * p.w + x];
        }
        running_extreme(&col, r, &mut col_out, want_min);
        for y in 0..p.h {
            out.data[y * p.w + x] = col_out[y];
        }
    }
    out
}

pub fn min_filter(p: &Plane, k: usize) -> Plane {
    extreme_filter(p, k, true)
}

pub fn max_filter(p: &Plane, k: usize) -> Plane {
    extreme_filter(p, k, false)
}

/// Morphological opening: removes bright features narrower than `k`.
pub fn opening(p: &Plane, k: usize) -> Plane {
    max_filter(&min_filter(p, k), k)
}

/// White top-hat: what remains after the opening, i.e. bright features narrower than `k`.
pub fn top_hat(p: &Plane, k: usize) -> Plane {
    let o = opening(p, k);
    let mut out = Plane::new(p.w, p.h);
    for i in 0..p.data.len() {
        out.data[i] = (p.data[i] - o.data[i]).max(0.0);
    }
    out
}

pub fn mean_std(v: &[f32]) -> (f32, f32) {
    if v.is_empty() {
        return (0.0, 0.0);
    }
    let n = v.len() as f64;
    let mean = v.iter().map(|&x| x as f64).sum::<f64>() / n;
    let var = v.iter().map(|&x| (x as f64 - mean).powi(2)).sum::<f64>() / n;
    (mean as f32, var.sqrt() as f32)
}

/// Otsu's threshold over a 256-bin histogram spanning the value range.
pub fn otsu(v: &[f32]) -> f32 {
    if v.is_empty() {
        return 0.0;
    }
    let (mut lo, mut hi) = (f32::MAX, f32::MIN);
    for &x in v {
        lo = lo.min(x);
        hi = hi.max(x);
    }
    if hi - lo < 1e-6 {
        return hi;
    }
    let scale = 255.0 / (hi - lo);
    let mut hist = [0u64; 256];
    for &x in v {
        let b = (((x - lo) * scale) as usize).min(255);
        hist[b] += 1;
    }
    let total = v.len() as f64;
    let sum_all: f64 = hist.iter().enumerate().map(|(i, &c)| i as f64 * c as f64).sum();
    let (mut w0, mut sum0) = (0.0f64, 0.0f64);
    let (mut best, mut best_t) = (-1.0f64, 0usize);
    for (t, &c) in hist.iter().enumerate() {
        w0 += c as f64;
        if w0 == 0.0 {
            continue;
        }
        let w1 = total - w0;
        if w1 == 0.0 {
            break;
        }
        sum0 += t as f64 * c as f64;
        let m0 = sum0 / w0;
        let m1 = (sum_all - sum0) / w1;
        let between = w0 * w1 * (m0 - m1) * (m0 - m1);
        if between > best {
            best = between;
            best_t = t;
        }
    }
    lo + (best_t as f32 + 1.0) / scale
}

/// Prefix-sum based 1-D "any in window" (dilate) or "all in window" (erode).
fn window_bool(src: &[bool], r: usize, out: &mut [bool], dilate: bool) {
    let n = src.len();
    let mut pre = vec![0u32; n + 1];
    for i in 0..n {
        pre[i + 1] = pre[i] + src[i] as u32;
    }
    for i in 0..n {
        let lo = i.saturating_sub(r);
        let hi = (i + r).min(n - 1);
        let cnt = pre[hi + 1] - pre[lo];
        out[i] = if dilate {
            cnt > 0
        } else {
            // Outside the image counts as "on" so erosion does not eat the borders.
            cnt as usize == hi + 1 - lo
        };
    }
}

fn morph(m: &Mask, kx: usize, ky: usize, dilate: bool) -> Mask {
    let (rx, ry) = (kx / 2, ky / 2);
    let mut tmp = Mask::new(m.w, m.h);
    let mut buf = vec![false; m.w.max(m.h)];
    if rx > 0 {
        for y in 0..m.h {
            let row = &m.data[y * m.w..(y + 1) * m.w];
            window_bool(row, rx, &mut buf[..m.w], dilate);
            tmp.data[y * m.w..(y + 1) * m.w].copy_from_slice(&buf[..m.w]);
        }
    } else {
        tmp.data.copy_from_slice(&m.data);
    }
    if ry == 0 {
        return tmp;
    }
    let mut out = Mask::new(m.w, m.h);
    let mut col = vec![false; m.h];
    for x in 0..m.w {
        for y in 0..m.h {
            col[y] = tmp.data[y * m.w + x];
        }
        window_bool(&col, ry, &mut buf[..m.h], dilate);
        for y in 0..m.h {
            out.data[y * m.w + x] = buf[y];
        }
    }
    out
}

pub fn dilate(m: &Mask, kx: usize, ky: usize) -> Mask {
    morph(m, kx, ky, true)
}

pub fn erode(m: &Mask, kx: usize, ky: usize) -> Mask {
    morph(m, kx, ky, false)
}

/// Closing: bridges gaps smaller than the kernel (joins the dashes of LED digits).
pub fn close(m: &Mask, kx: usize, ky: usize) -> Mask {
    erode(&dilate(m, kx, ky), kx, ky)
}

#[derive(Debug, Clone, Copy)]
pub struct Component {
    pub label: u32,
    pub min_x: usize,
    pub min_y: usize,
    pub max_x: usize,
    pub max_y: usize,
    pub area: usize,
}

impl Component {
    pub fn width(&self) -> usize {
        self.max_x - self.min_x + 1
    }
    pub fn height(&self) -> usize {
        self.max_y - self.min_y + 1
    }
}

/// 8-connected component labelling. Returns the label image (0 = background) and the
/// components (label `i + 1` is `components[i]`).
pub fn label(m: &Mask) -> (Vec<u32>, Vec<Component>) {
    let mut labels = vec![0u32; m.w * m.h];
    let mut comps = Vec::new();
    let mut stack: Vec<usize> = Vec::new();
    for start in 0..m.data.len() {
        if !m.data[start] || labels[start] != 0 {
            continue;
        }
        let id = comps.len() as u32 + 1;
        let mut c = Component {
            label: id,
            min_x: usize::MAX,
            min_y: usize::MAX,
            max_x: 0,
            max_y: 0,
            area: 0,
        };
        labels[start] = id;
        stack.push(start);
        while let Some(i) = stack.pop() {
            let (x, y) = (i % m.w, i / m.w);
            c.min_x = c.min_x.min(x);
            c.max_x = c.max_x.max(x);
            c.min_y = c.min_y.min(y);
            c.max_y = c.max_y.max(y);
            c.area += 1;
            let x0 = x.saturating_sub(1);
            let y0 = y.saturating_sub(1);
            let x1 = (x + 1).min(m.w - 1);
            let y1 = (y + 1).min(m.h - 1);
            for ny in y0..=y1 {
                for nx in x0..=x1 {
                    let j = ny * m.w + nx;
                    if m.data[j] && labels[j] == 0 {
                        labels[j] = id;
                        stack.push(j);
                    }
                }
            }
        }
        comps.push(c);
    }
    (labels, comps)
}

/// Gaussian blur of a small float buffer (`w` x `h`), separable, edges clamped.
pub fn gaussian_blur(src: &[f32], w: usize, h: usize, sigma: f32) -> Vec<f32> {
    let r = (sigma * 3.0).ceil() as isize;
    let kernel: Vec<f32> = (-r..=r)
        .map(|i| (-(i * i) as f32 / (2.0 * sigma * sigma)).exp())
        .collect();
    let ksum: f32 = kernel.iter().sum();
    let mut tmp = vec![0.0f32; w * h];
    for y in 0..h {
        for x in 0..w {
            let mut acc = 0.0;
            for (ki, kv) in kernel.iter().enumerate() {
                let sx = (x as isize + ki as isize - r).clamp(0, w as isize - 1) as usize;
                acc += src[y * w + sx] * kv;
            }
            tmp[y * w + x] = acc / ksum;
        }
    }
    let mut out = vec![0.0f32; w * h];
    for y in 0..h {
        for x in 0..w {
            let mut acc = 0.0;
            for (ki, kv) in kernel.iter().enumerate() {
                let sy = (y as isize + ki as isize - r).clamp(0, h as isize - 1) as usize;
                acc += tmp[sy * w + x] * kv;
            }
            out[y * w + x] = acc / ksum;
        }
    }
    out
}

/// Area-average resample of a mask region into a `w` x `h` float grid (values 0-1).
pub fn resample_mask(m: &Mask, x0: usize, y0: usize, rw: usize, rh: usize, w: usize, h: usize) -> Vec<f32> {
    let mut out = vec![0.0f32; w * h];
    if rw == 0 || rh == 0 {
        return out;
    }
    for j in 0..h {
        let ya = y0 + j * rh / h;
        let yb = (y0 + (j + 1) * rh / h).max(ya + 1).min(m.h);
        for i in 0..w {
            let xa = x0 + i * rw / w;
            let xb = (x0 + (i + 1) * rw / w).max(xa + 1).min(m.w);
            let (mut on, mut tot) = (0u32, 0u32);
            for y in ya.min(m.h)..yb {
                for x in xa.min(m.w)..xb {
                    on += m.get(x, y) as u32;
                    tot += 1;
                }
            }
            out[j * w + i] = if tot > 0 { on as f32 / tot as f32 } else { 0.0 };
        }
    }
    out
}

/// Normalised cross-correlation of two equally sized buffers (-1..1).
pub fn ncc(a: &[f32], b: &[f32]) -> f32 {
    let n = a.len().min(b.len());
    if n == 0 {
        return 0.0;
    }
    let ma = a[..n].iter().sum::<f32>() / n as f32;
    let mb = b[..n].iter().sum::<f32>() / n as f32;
    let (mut num, mut da, mut db) = (0.0f32, 0.0f32, 0.0f32);
    for i in 0..n {
        let x = a[i] - ma;
        let y = b[i] - mb;
        num += x * y;
        da += x * x;
        db += y * y;
    }
    num / ((da * db).sqrt() + 1e-6)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn min_max_filters_match_brute_force() {
        let w = 17;
        let h = 9;
        let mut p = Plane::new(w, h);
        for i in 0..w * h {
            p.data[i] = ((i * 7919) % 101) as f32;
        }
        let k = 5;
        let mn = min_filter(&p, k);
        let mx = max_filter(&p, k);
        for y in 0..h {
            for x in 0..w {
                let (mut a, mut b) = (f32::MAX, f32::MIN);
                for yy in y.saturating_sub(2)..=(y + 2).min(h - 1) {
                    for xx in x.saturating_sub(2)..=(x + 2).min(w - 1) {
                        a = a.min(p.get(xx, yy));
                        b = b.max(p.get(xx, yy));
                    }
                }
                assert_eq!(mn.get(x, y), a);
                assert_eq!(mx.get(x, y), b);
            }
        }
    }

    #[test]
    fn otsu_splits_two_groups() {
        let mut v = vec![10.0f32; 500];
        v.extend(vec![200.0f32; 100]);
        let t = otsu(&v);
        assert!(t > 10.0 && t <= 200.0, "threshold {t}");
    }

    #[test]
    fn labelling_counts_blobs() {
        let mut m = Mask::new(10, 5);
        m.set(1, 1, true);
        m.set(2, 2, true); // diagonal: same blob under 8-connectivity
        m.set(7, 3, true);
        let (_, comps) = label(&m);
        assert_eq!(comps.len(), 2);
        assert_eq!(comps[0].area, 2);
    }

    #[test]
    fn closing_bridges_small_gaps() {
        let mut m = Mask::new(12, 3);
        for x in 0..5 {
            m.set(x, 1, true);
        }
        for x in 7..12 {
            m.set(x, 1, true);
        }
        let c = close(&m, 5, 1);
        assert!(c.get(5, 1) && c.get(6, 1));
    }
}
