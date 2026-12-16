//! The optimiser: AdamW with gradient clipping, over the reader's numbers.

use super::reader::Params;

/// Scale the gradient down when its overall size is above `max_norm`. Returns the size it had.
pub fn clip(g: &mut Params, max_norm: f32) -> f32 {
    let mut sum = 0f64;
    for t in g.w.iter() {
        for v in t.iter() {
            sum += (*v as f64) * (*v as f64);
        }
    }
    let norm = sum.sqrt() as f32;
    if norm.is_finite() && norm > max_norm && norm > 0.0 {
        let s = max_norm / norm;
        for t in g.w.iter_mut() {
            for v in t.iter_mut() {
                *v *= s;
            }
        }
    }
    norm
}

pub struct AdamW {
    m: Params,
    v: Params,
    t: u32,
}

impl AdamW {
    pub fn new() -> AdamW {
        AdamW { m: Params::zeros(), v: Params::zeros(), t: 0 }
    }

    /// One update. `frozen` leading convolution layers (0 to 5) are left exactly as they are (no decay either).
    /// Weight decay is applied to weights, not to biases.
    pub fn step(&mut self, p: &mut Params, g: &Params, lr: f32, wd: f32, frozen: usize) {
        self.t += 1;
        let (b1, b2, eps) = (0.9f32, 0.999f32, 1e-8f32);
        let c1 = 1.0 - b1.powi(self.t as i32);
        let c2 = 1.0 - b2.powi(self.t as i32);
        for i in 0..p.w.len() {
            if i < 10 && i / 2 < frozen {
                continue;
            }
            let decay = if i % 2 == 0 { wd } else { 0.0 };
            for j in 0..p.w[i].len() {
                let gr = g.w[i][j];
                let m = b1 * self.m.w[i][j] + (1.0 - b1) * gr;
                self.m.w[i][j] = m;
                let v = b2 * self.v.w[i][j] + (1.0 - b2) * gr * gr;
                self.v.w[i][j] = v;
                let w = p.w[i][j];
                p.w[i][j] = w - lr * ((m / c1) / ((v / c2).sqrt() + eps) + decay * w);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clipping_only_shrinks_big_gradients() {
        let mut g = Params::zeros();
        g.w[0][0] = 3.0;
        g.w[0][1] = 4.0;
        let n = clip(&mut g, 10.0);
        assert!((n - 5.0).abs() < 1e-5);
        assert_eq!((g.w[0][0], g.w[0][1]), (3.0, 4.0));
        let n = clip(&mut g, 1.0);
        assert!((n - 5.0).abs() < 1e-5);
        assert!((g.w[0][0] - 0.6).abs() < 1e-5 && (g.w[0][1] - 0.8).abs() < 1e-5);
    }

    #[test]
    fn a_step_moves_against_the_gradient_and_frozen_layers_do_not_move() {
        let mut p = Params::zeros();
        let mut g = Params::zeros();
        for t in 0..16 {
            p.w[t][0] = 1.0;
            g.w[t][0] = 0.5;
        }
        let mut opt = AdamW::new();
        opt.step(&mut p, &g, 0.1, 0.0, 2);
        // layers 0 and 1 (tensors 0..4) are frozen
        for t in 0..4 {
            assert_eq!(p.w[t][0], 1.0, "tensor {t}");
        }
        for t in 4..16 {
            assert!(p.w[t][0] < 1.0 && p.w[t][0] > 0.89, "tensor {t}: {}", p.w[t][0]);
        }
        // an untouched entry stays put
        assert_eq!(p.w[5][1], 0.0);
    }
}
