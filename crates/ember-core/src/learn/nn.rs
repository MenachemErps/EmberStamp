//! The few layers the reader is made of, each with a forward and a backward pass, written by hand.
//!
//! The reader is small (257,037 numbers), so a deep-learning library would be far more machinery than it
//! needs; these loops are the same ones `stampnet.rs` uses to read, plus their gradients. The tests check
//! them against values worked out independently (numpy, by finite differences), so a mistake here cannot
//! hide.
//!
//! Layout: images are `channels x height x width`, sequences are `channels x time`, convolution weights
//! are `[out][in][ky][kx]` / `[out][in][k]` - the same as the reader's file.

/// Dot product with eight independent running sums, so the compiler can use SIMD.
pub fn dot(a: &[f32], b: &[f32]) -> f32 {
    let n = a.len().min(b.len());
    let (a, b) = (&a[..n], &b[..n]);
    let mut acc = [0f32; 8];
    let mut ca = a.chunks_exact(8);
    let mut cb = b.chunks_exact(8);
    for (x, y) in (&mut ca).zip(&mut cb) {
        for k in 0..8 {
            acc[k] += x[k] * y[k];
        }
    }
    let mut s: f32 = acc.iter().sum();
    for (x, y) in ca.remainder().iter().zip(cb.remainder().iter()) {
        s += x * y;
    }
    s
}

/// y += a * x
pub fn axpy(a: f32, x: &[f32], y: &mut [f32]) {
    for (d, s) in y.iter_mut().zip(x.iter()) {
        *d += a * *s;
    }
}

pub fn relu_inplace(x: &mut [f32]) {
    for v in x.iter_mut() {
        if *v < 0.0 {
            *v = 0.0;
        }
    }
}

/// The gradient through a ReLU: zero wherever the layer's output (`act`) was not positive.
pub fn relu_back(dx: &mut [f32], act: &[f32]) {
    for (g, a) in dx.iter_mut().zip(act.iter()) {
        if *a <= 0.0 {
            *g = 0.0;
        }
    }
}

/// The columns a 3x3 kernel column `kx` can reach without leaving the row (padding 1).
fn span(kx: usize, w: usize) -> (usize, usize) {
    match kx {
        0 => (1, w),
        2 => (0, w - 1),
        _ => (0, w),
    }
}

/// 3x3 convolution, padding 1 (no ReLU). `x` is `cin x h x w`, `out` is `cout x h x w`.
pub fn conv3x3_fwd(x: &[f32], cin: usize, h: usize, w: usize, wt: &[f32], b: &[f32], cout: usize, out: &mut [f32]) {
    let hw = h * w;
    for o in 0..cout {
        let plane = &mut out[o * hw..(o + 1) * hw];
        for v in plane.iter_mut() {
            *v = b[o];
        }
        for i in 0..cin {
            let src = &x[i * hw..(i + 1) * hw];
            for ky in 0..3usize {
                for kx in 0..3usize {
                    let wv = wt[((o * cin + i) * 3 + ky) * 3 + kx];
                    if wv == 0.0 {
                        continue;
                    }
                    let (x0, x1) = span(kx, w);
                    for y in 0..h {
                        let sy = y as isize + ky as isize - 1;
                        if sy < 0 || sy >= h as isize {
                            continue;
                        }
                        let s0 = sy as usize * w;
                        axpy(wv, &src[s0 + x0 + kx - 1..s0 + x1 + kx - 1], &mut plane[y * w + x0..y * w + x1]);
                    }
                }
            }
        }
    }
}

/// Gradient of a 3x3 convolution with respect to its weights and bias (added to `dw` and `db`).
pub fn conv3x3_grad_w(x: &[f32], cin: usize, h: usize, w: usize, dout: &[f32], cout: usize, dw: &mut [f32], db: &mut [f32]) {
    let hw = h * w;
    for o in 0..cout {
        let g = &dout[o * hw..(o + 1) * hw];
        db[o] += g.iter().sum::<f32>();
        for i in 0..cin {
            let src = &x[i * hw..(i + 1) * hw];
            for ky in 0..3usize {
                for kx in 0..3usize {
                    let (x0, x1) = span(kx, w);
                    let mut acc = 0f32;
                    for y in 0..h {
                        let sy = y as isize + ky as isize - 1;
                        if sy < 0 || sy >= h as isize {
                            continue;
                        }
                        let s0 = sy as usize * w;
                        acc += dot(&g[y * w + x0..y * w + x1], &src[s0 + x0 + kx - 1..s0 + x1 + kx - 1]);
                    }
                    dw[((o * cin + i) * 3 + ky) * 3 + kx] += acc;
                }
            }
        }
    }
}

/// Gradient of a 3x3 convolution with respect to its input (`dx` is overwritten).
pub fn conv3x3_grad_x(wt: &[f32], cin: usize, h: usize, w: usize, dout: &[f32], cout: usize, dx: &mut [f32]) {
    let hw = h * w;
    for v in dx.iter_mut() {
        *v = 0.0;
    }
    for o in 0..cout {
        let g = &dout[o * hw..(o + 1) * hw];
        for i in 0..cin {
            for ky in 0..3usize {
                for kx in 0..3usize {
                    let wv = wt[((o * cin + i) * 3 + ky) * 3 + kx];
                    if wv == 0.0 {
                        continue;
                    }
                    let (x0, x1) = span(kx, w);
                    for y in 0..h {
                        let sy = y as isize + ky as isize - 1;
                        if sy < 0 || sy >= h as isize {
                            continue;
                        }
                        let d0 = i * hw + sy as usize * w;
                        axpy(wv, &g[y * w + x0..y * w + x1], &mut dx[d0 + x0 + kx - 1..d0 + x1 + kx - 1]);
                    }
                }
            }
        }
    }
}

/// Max pooling over `ph x pw` blocks. Remembers which input each output came from (`idx`) so the gradient
/// can be sent back. Returns the output height and width.
pub fn maxpool_fwd(x: &[f32], c: usize, h: usize, w: usize, ph: usize, pw: usize, out: &mut [f32], idx: &mut [u32]) -> (usize, usize) {
    let (oh, ow) = (h / ph, w / pw);
    let n = c * oh * ow;
    for v in out[..n].iter_mut() {
        *v = f32::NEG_INFINITY;
    }
    for v in idx[..n].iter_mut() {
        *v = 0;
    }
    for ch in 0..c {
        for y in 0..oh * ph {
            for xx in 0..ow * pw {
                let src = ch * h * w + y * w + xx;
                let v = x[src];
                let o = ch * oh * ow + (y / ph) * ow + xx / pw;
                if v > out[o] {
                    out[o] = v;
                    idx[o] = src as u32;
                }
            }
        }
    }
    (oh, ow)
}

/// The gradient through max pooling: each output's gradient goes to the input it came from.
pub fn maxpool_back(dout: &[f32], idx: &[u32], dx: &mut [f32]) {
    for v in dx.iter_mut() {
        *v = 0.0;
    }
    for (o, ix) in idx.iter().enumerate().take(dout.len()) {
        dx[*ix as usize] += dout[o];
    }
}

/// The time steps `t` for which `t + off` is inside `0..len`, and where that source range starts.
fn tspan(len: usize, off: isize) -> (usize, usize, usize) {
    let lo = if off < 0 { (-off) as usize } else { 0 };
    let hi = if off > 0 { len.saturating_sub(off as usize) } else { len };
    let s_lo = (lo as isize + off).max(0) as usize;
    (lo, hi, s_lo)
}

/// 1-D convolution over `t` steps, kernel `k`, dilation `dil` (no ReLU). `x` is `cin x t`.
pub fn conv1d_fwd(x: &[f32], cin: usize, t: usize, wt: &[f32], b: &[f32], cout: usize, k: usize, dil: usize, out: &mut [f32]) {
    for o in 0..cout {
        let row = &mut out[o * t..(o + 1) * t];
        for v in row.iter_mut() {
            *v = b[o];
        }
        for i in 0..cin {
            let src = &x[i * t..(i + 1) * t];
            for kk in 0..k {
                let wv = wt[(o * cin + i) * k + kk];
                if wv == 0.0 {
                    continue;
                }
                let off = (kk as isize - (k as isize) / 2) * dil as isize;
                let (lo, hi, s_lo) = tspan(t, off);
                if lo >= hi {
                    continue;
                }
                axpy(wv, &src[s_lo..s_lo + (hi - lo)], &mut row[lo..hi]);
            }
        }
    }
}

/// Gradient of a 1-D convolution with respect to its weights and bias (added to `dw` and `db`).
pub fn conv1d_grad_w(x: &[f32], cin: usize, t: usize, dout: &[f32], cout: usize, k: usize, dil: usize, dw: &mut [f32], db: &mut [f32]) {
    for o in 0..cout {
        let g = &dout[o * t..(o + 1) * t];
        db[o] += g.iter().sum::<f32>();
        for i in 0..cin {
            let src = &x[i * t..(i + 1) * t];
            for kk in 0..k {
                let off = (kk as isize - (k as isize) / 2) * dil as isize;
                let (lo, hi, s_lo) = tspan(t, off);
                if lo >= hi {
                    continue;
                }
                dw[(o * cin + i) * k + kk] += dot(&g[lo..hi], &src[s_lo..s_lo + (hi - lo)]);
            }
        }
    }
}

/// Gradient of a 1-D convolution with respect to its input (`dx` is overwritten).
pub fn conv1d_grad_x(wt: &[f32], cin: usize, t: usize, dout: &[f32], cout: usize, k: usize, dil: usize, dx: &mut [f32]) {
    for v in dx.iter_mut() {
        *v = 0.0;
    }
    for o in 0..cout {
        let g = &dout[o * t..(o + 1) * t];
        for i in 0..cin {
            for kk in 0..k {
                let wv = wt[(o * cin + i) * k + kk];
                if wv == 0.0 {
                    continue;
                }
                let off = (kk as isize - (k as isize) / 2) * dil as isize;
                let (lo, hi, s_lo) = tspan(t, off);
                if lo >= hi {
                    continue;
                }
                axpy(wv, &g[lo..hi], &mut dx[i * t + s_lo..i * t + s_lo + (hi - lo)]);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The same simple formula the numpy reference used to make its inputs.
    fn f(n: usize, salt: usize) -> Vec<f32> {
        (0..n).map(|i| (((i * 37 + salt * 11) % 23) as f32 - 11.0) / 7.0).collect()
    }

    fn close(name: &str, got: &[f32], want: &[f32]) {
        assert_eq!(got.len(), want.len(), "{name}: length");
        for (i, (g, w)) in got.iter().zip(want.iter()).enumerate() {
            assert!((g - w).abs() < 2e-4, "{name}[{i}]: got {g}, want {w}");
        }
    }

    #[test]
    fn dot_and_axpy_are_right_for_every_length() {
        for n in [0usize, 1, 7, 8, 9, 23, 64] {
            let a = f(n, 1);
            let b = f(n, 2);
            let want: f32 = a.iter().zip(b.iter()).map(|(x, y)| x * y).sum();
            assert!((dot(&a, &b) - want).abs() < 1e-3, "n={n}");
            let mut y = b.clone();
            axpy(0.5, &a, &mut y);
            for i in 0..n {
                assert!((y[i] - (b[i] + 0.5 * a[i])).abs() < 1e-6);
            }
        }
    }

    #[test]
    fn the_3x3_convolution_and_its_gradients_match_numpy() {
        let (cin, h, w, cout) = (2usize, 3usize, 4usize, 3usize);
        let x = f(cin * h * w, 2);
        let wt = f(cout * cin * 9, 3);
        let b = f(cout, 4);
        let d = f(cout * h * w, 5);
        let mut out = vec![0f32; cout * h * w];
        conv3x3_fwd(&x, cin, h, w, &wt, &b, cout, &mut out);
        close(
            "out",
            &out,
            &[
                5.18367, 0.71429, 0.38776, 3.08163, -0.89796, -1.69388, 8.57143, 0.26531, 5.00000, 0.24490, 1.42857, 5.36735, 3.79592, -0.79592, -0.79592, 1.81633,
                -2.38776, -3.04082, 7.24490, -1.04082, 3.85714, -0.89796, 0.14286, 3.87755, 2.40816, -2.30612, -1.97959, 0.55102, 1.28571, -3.44898, 2.63265, 0.93878,
                1.77551, -7.20408, 0.26531, -0.42857,
            ],
        );
        let mut dw = vec![0f32; wt.len()];
        let mut db = vec![0f32; cout];
        conv3x3_grad_w(&x, cin, h, w, &d, cout, &mut dw, &mut db);
        close(
            "dw",
            &dw,
            &[
                -2.12245, 3.04082, 0.71429, 4.34694, -5.12245, -0.44898, -1.36735, 7.16327, -1.36735, -2.65306, -3.16327, 5.55102, 2.28571, -1.87755, -3.14286, -3.89796,
                1.26531, -3.22449, -1.75510, 2.61224, -3.34694, -0.40816, -4.00000, 6.69388, -3.22449, 1.26531, -3.89796, -2.85714, 2.06122, -2.36735, 7.46939, -5.18367,
                3.14286, -3.04082, 7.59184, -3.04082, 0.95918, -3.44898, 1.04082, -2.34694, 6.51020, -3.53061, 1.02041, -2.75510, 5.77551, 3.51020, -1.63265, -1.83673,
                -5.18367, 1.83673, -3.71429, 4.85714, -4.85714, 2.77551,
            ],
        );
        close("db", &db, &[-2.85714, 2.57143, -1.85714]);
        let mut dx = vec![9f32; x.len()];
        conv3x3_grad_x(&wt, cin, h, w, &d, cout, &mut dx);
        close(
            "dx",
            &dx,
            &[
                0.38776, -5.75510, 3.89796, -5.00000, 5.20408, -1.04082, -5.04082, 4.61224, 1.93878, 2.14286, -1.73469, 0.59184, -1.22449, -1.24490, -0.26531, 2.63265,
                1.16327, -0.81633, -3.51020, -2.22449, 0.04082, 1.53061, 1.18367, -2.85714,
            ],
        );
    }

    #[test]
    fn the_1d_convolution_with_dilation_and_its_gradients_match_numpy() {
        let (cin, t, cout) = (3usize, 7usize, 2usize);
        let x = f(cin * t, 6);
        let d = f(cout * t, 9);
        let b = f(cout, 8);
        // kernel 3, dilation 2
        let wt = f(cout * cin * 3, 7);
        let mut out = vec![0f32; cout * t];
        conv1d_fwd(&x, cin, t, &wt, &b, cout, 3, 2, &mut out);
        close("out", &out, &[1.28571, 1.81633, -1.30612, 5.89796, 2.30612, 1.79592, -0.08163, 2.44898, 1.65306, 2.61224, -3.20408, -3.38776, 2.26531, 0.46939]);
        let mut dw = vec![0f32; wt.len()];
        let mut db = vec![0f32; cout];
        conv1d_grad_w(&x, cin, t, &d, cout, 3, 2, &mut dw, &mut db);
        close(
            "dw",
            &dw,
            &[-2.12245, -2.61224, 0.16327, -1.73469, 2.26531, 4.53061, 4.28571, -2.24490, -2.36735, 4.10204, 0.26531, -2.28571, -0.28571, -3.79592, -2.69388, -1.85714, 1.53061, 4.40816],
        );
        close("db", &db, &[1.85714, -2.00000]);
        let mut dx = vec![9f32; x.len()];
        conv1d_grad_x(&wt, cin, t, &d, cout, 3, 2, &mut dx);
        close(
            "dx",
            &dx,
            &[
                0.14286, 2.55102, -2.65306, 0.75510, -1.46939, -0.65306, 5.08163, -0.34694, 3.12245, -1.79592, -1.95918, 1.16327, -0.77551, -0.08163, -0.83673, 3.69388,
                -1.87755, -1.38776, 0.51020, 0.04082, -0.08163,
            ],
        );
        // kernel 1, dilation 1 (the reader's last layer)
        let wt = f(cout * cin, 7);
        let mut out = vec![0f32; cout * t];
        conv1d_fwd(&x, cin, t, &wt, &b, cout, 1, 1, &mut out);
        close("k1 out", &out, &[-1.28571, 2.04082, 1.14286, 3.06122, 2.16327, -1.08163, 2.24490, -2.48980, 1.16327, 0.59184, 0.95918, 0.38776, -2.53061, 1.12245]);
        let mut dw = vec![0f32; wt.len()];
        let mut db = vec![0f32; cout];
        conv1d_grad_w(&x, cin, t, &d, cout, 1, 1, &mut dw, &mut db);
        close("k1 dw", &dw, &[-2.61224, 2.26531, -2.24490, 0.26531, -3.79592, 1.53061]);
        let mut dx = vec![9f32; x.len()];
        conv1d_grad_x(&wt, cin, t, &d, cout, 1, 1, &mut dx);
        close(
            "k1 dx",
            &dx,
            &[
                -0.04082, 0.38776, -1.06122, 0.77551, 1.20408, -0.24490, 0.18367, -0.61224, 1.24490, 1.22449, -2.08163, -0.22449, -0.24490, 1.61224, -0.24490, 0.69388,
                -0.24490, -0.24490, 0.69388, -0.24490, 0.69388,
            ],
        );
    }

    #[test]
    fn max_pooling_and_its_gradient_match_numpy() {
        let (c, h, w) = (2usize, 4usize, 3usize);
        let x = f(c * h * w, 10);
        let mut out = vec![0f32; c * (h / 2) * w];
        let mut idx = vec![0u32; out.len()];
        let (oh, ow) = maxpool_fwd(&x, c, h, w, 2, 1, &mut out, &mut idx);
        assert_eq!((oh, ow), (2, 3));
        close("pool", &out, &[1.00000, -0.28571, 1.14286, -0.14286, 1.28571, 0.57143, 1.42857, 0.71429, -0.57143, 0.85714, -0.42857, 1.57143]);
        let d = f(out.len(), 11);
        let mut dx = vec![9f32; x.len()];
        maxpool_back(&d, &idx, &mut dx);
        close(
            "pool dx",
            &dx,
            &[
                -0.71429, 1.28571, 0.0, 0.0, 0.0, 0.0, -1.28571, 0.0, -0.57143, 0.0, 0.71429, 0.0, 0.0, 0.14286, -1.14286, 1.42857, 0.0, 0.0, 0.85714, -0.42857, 1.57143, 0.0,
                0.0, 0.0,
            ],
        );
    }

    #[test]
    fn relu_and_its_gradient() {
        let mut v = vec![-1.0f32, 0.0, 2.0, -0.5, 3.0];
        relu_inplace(&mut v);
        assert_eq!(v, vec![0.0, 0.0, 2.0, 0.0, 3.0]);
        let mut g = vec![1.0f32; 5];
        relu_back(&mut g, &v);
        assert_eq!(g, vec![0.0, 0.0, 1.0, 0.0, 1.0]);
    }
}
