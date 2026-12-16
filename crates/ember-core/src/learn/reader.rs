//! The reader network, for training: its numbers (`Params`), a forward pass that keeps what the backward
//! pass needs (`Ws`), the backward pass, and the ESN1 file format.
//!
//! The architecture is exactly `stampnet.rs`'s: five 3x3 convolutions with ReLU (pooling after the first,
//! second, fourth and fifth), two 1-D convolutions, and a 1x1 output layer, with batch normalisation already
//! folded into the weights. Training works on those folded weights directly (no batch norm), so every
//! checkpoint IS a file the engine can load, with no conversion. A test builds random weights, writes them,
//! loads them with the engine, and checks the engine and this forward pass give the same numbers.
//!
//! Tensor order (and what the file holds): 0,1 conv1 weight, bias; 2,3 conv2; 4,5 conv3; 6,7 conv4; 8,9 conv5;
//! 10,11 the first 1-D layer; 12,13 the second (dilation 2); 14,15 the output layer.

use super::nn::*;
use super::rng::Rng;
use crate::stampnet::{CLASSES, H_IN, T_OUT, W_IN};

pub const CONV_CH: [(usize, usize); 5] = [(3, 24), (24, 48), (48, 64), (64, 64), (64, 96)];
pub const N_TENSORS: usize = 16;

/// The shape of each of the 16 tensors, in file order.
pub fn shapes() -> Vec<Vec<usize>> {
    let mut v: Vec<Vec<usize>> = Vec::new();
    for (ci, co) in CONV_CH.iter() {
        v.push(vec![*co, *ci, 3, 3]);
        v.push(vec![*co]);
    }
    v.push(vec![128, 192, 3]);
    v.push(vec![128]);
    v.push(vec![128, 128, 3]);
    v.push(vec![128]);
    v.push(vec![CLASSES, 128, 1]);
    v.push(vec![CLASSES]);
    v
}

/// All the numbers of the network.
#[derive(Clone)]
pub struct Params {
    pub w: Vec<Vec<f32>>,
}

impl Params {
    pub fn zeros() -> Params {
        Params { w: shapes().iter().map(|s| vec![0f32; s.iter().product()]).collect() }
    }

    /// Random numbers of a sensible size (for tests).
    pub fn random(seed: u64) -> Params {
        let mut rng = Rng::new(seed);
        let mut w: Vec<Vec<f32>> = Vec::new();
        for (i, s) in shapes().iter().enumerate() {
            let n: usize = s.iter().product();
            if s.len() == 1 {
                w.push((0..n).map(|_| rng.normal() * 0.01).collect());
            } else {
                let fan_in: usize = s[1..].iter().product();
                let std = if i + 2 >= N_TENSORS { (1.0 / fan_in as f32).sqrt() } else { (2.0 / fan_in as f32).sqrt() };
                w.push((0..n).map(|_| rng.normal() * std).collect());
            }
        }
        Params { w }
    }

    pub fn zero(&mut self) {
        for t in self.w.iter_mut() {
            for v in t.iter_mut() {
                *v = 0.0;
            }
        }
    }

    pub fn add(&mut self, other: &Params) {
        for (a, b) in self.w.iter_mut().zip(other.w.iter()) {
            for (x, y) in a.iter_mut().zip(b.iter()) {
                *x += *y;
            }
        }
    }

    pub fn count(&self) -> usize {
        self.w.iter().map(|t| t.len()).sum()
    }

    /// True when every number is a real number.
    pub fn is_finite(&self) -> bool {
        self.w.iter().all(|t| t.iter().all(|v| v.is_finite()))
    }

    /// Read an `ESN1` reader file (the format `stampnet.rs` loads).
    pub fn from_esn1(b: &[u8]) -> Result<Params, String> {
        if b.len() < 8 || &b[..4] != b"ESN1" {
            return Err("that is not an Emberstamp reader file".to_string());
        }
        let mut pos = 4usize;
        let n = u32_at(b, &mut pos).ok_or_else(|| "the reader file is cut short".to_string())?;
        if n as usize != N_TENSORS {
            return Err(format!("the reader file has {n} tensors, expected {N_TENSORS}"));
        }
        let mut w: Vec<Vec<f32>> = Vec::new();
        for (i, want) in shapes().iter().enumerate() {
            let nd = u32_at(b, &mut pos).ok_or_else(|| "the reader file is cut short".to_string())? as usize;
            if nd != want.len() {
                return Err(format!("tensor {i} has the wrong shape"));
            }
            let mut dims: Vec<usize> = Vec::new();
            for _ in 0..nd {
                dims.push(u32_at(b, &mut pos).ok_or_else(|| "the reader file is cut short".to_string())? as usize);
            }
            if dims != *want {
                return Err(format!("tensor {i} has the wrong shape"));
            }
            let count: usize = dims.iter().product();
            let bytes = b.get(pos..pos + 4 * count).ok_or_else(|| "the reader file is cut short".to_string())?;
            pos += 4 * count;
            w.push(bytes.chunks_exact(4).map(|c| f32::from_le_bytes([c[0], c[1], c[2], c[3]])).collect());
        }
        Ok(Params { w })
    }

    /// Write the numbers as an `ESN1` file.
    pub fn to_esn1(&self) -> Vec<u8> {
        let mut out: Vec<u8> = Vec::with_capacity(8 + 4 * self.count() + 256);
        out.extend_from_slice(b"ESN1");
        out.extend_from_slice(&(N_TENSORS as u32).to_le_bytes());
        for (t, s) in self.w.iter().zip(shapes().iter()) {
            out.extend_from_slice(&(s.len() as u32).to_le_bytes());
            for d in s {
                out.extend_from_slice(&(*d as u32).to_le_bytes());
            }
            for v in t {
                out.extend_from_slice(&v.to_le_bytes());
            }
        }
        out
    }
}

fn u32_at(b: &[u8], pos: &mut usize) -> Option<u32> {
    let s = b.get(*pos..*pos + 4)?;
    *pos += 4;
    Some(u32::from_le_bytes([s[0], s[1], s[2], s[3]]))
}

fn zf(n: usize) -> Vec<f32> {
    vec![0f32; n]
}

/// Everything one image needs while it goes through the network and back (one per worker thread).
pub struct Ws {
    pub x0: Vec<f32>,
    a1: Vec<f32>,
    p1: Vec<f32>,
    i1: Vec<u32>,
    a2: Vec<f32>,
    p2: Vec<f32>,
    i2: Vec<u32>,
    a3: Vec<f32>,
    a4: Vec<f32>,
    p4: Vec<f32>,
    i4: Vec<u32>,
    a5: Vec<f32>,
    p5: Vec<f32>,
    i5: Vec<u32>,
    a6: Vec<f32>,
    a7: Vec<f32>,
    y: Vec<f32>,
    d7: Vec<f32>,
    d6: Vec<f32>,
    dp5: Vec<f32>,
    da5: Vec<f32>,
    dp4: Vec<f32>,
    da4: Vec<f32>,
    da3: Vec<f32>,
    dp2: Vec<f32>,
    da2: Vec<f32>,
    dp1: Vec<f32>,
    da1: Vec<f32>,
}

impl Ws {
    pub fn new() -> Ws {
        Ws {
            x0: zf(3 * H_IN * W_IN),
            a1: zf(24 * 32 * 256),
            p1: zf(24 * 16 * 128),
            i1: vec![0u32; 24 * 16 * 128],
            a2: zf(48 * 16 * 128),
            p2: zf(48 * 8 * 64),
            i2: vec![0u32; 48 * 8 * 64],
            a3: zf(64 * 8 * 64),
            a4: zf(64 * 8 * 64),
            p4: zf(64 * 4 * 64),
            i4: vec![0u32; 64 * 4 * 64],
            a5: zf(96 * 4 * 64),
            p5: zf(96 * 2 * 64),
            i5: vec![0u32; 96 * 2 * 64],
            a6: zf(128 * T_OUT),
            a7: zf(128 * T_OUT),
            y: zf(CLASSES * T_OUT),
            d7: zf(128 * T_OUT),
            d6: zf(128 * T_OUT),
            dp5: zf(192 * T_OUT),
            da5: zf(96 * 4 * 64),
            dp4: zf(64 * 4 * 64),
            da4: zf(64 * 8 * 64),
            da3: zf(64 * 8 * 64),
            dp2: zf(48 * 8 * 64),
            da2: zf(48 * 16 * 128),
            dp1: zf(24 * 16 * 128),
            da1: zf(24 * 32 * 256),
        }
    }
}

/// The network's scores for the image in `ws.x0`. Leaves everything the backward pass needs in `ws`.
pub fn forward(p: &Params, ws: &mut Ws) {
    let t = T_OUT;
    conv3x3_fwd(&ws.x0, 3, 32, 256, &p.w[0], &p.w[1], 24, &mut ws.a1);
    relu_inplace(&mut ws.a1);
    maxpool_fwd(&ws.a1, 24, 32, 256, 2, 2, &mut ws.p1, &mut ws.i1);
    conv3x3_fwd(&ws.p1, 24, 16, 128, &p.w[2], &p.w[3], 48, &mut ws.a2);
    relu_inplace(&mut ws.a2);
    maxpool_fwd(&ws.a2, 48, 16, 128, 2, 2, &mut ws.p2, &mut ws.i2);
    conv3x3_fwd(&ws.p2, 48, 8, 64, &p.w[4], &p.w[5], 64, &mut ws.a3);
    relu_inplace(&mut ws.a3);
    conv3x3_fwd(&ws.a3, 64, 8, 64, &p.w[6], &p.w[7], 64, &mut ws.a4);
    relu_inplace(&mut ws.a4);
    maxpool_fwd(&ws.a4, 64, 8, 64, 2, 1, &mut ws.p4, &mut ws.i4);
    conv3x3_fwd(&ws.p4, 64, 4, 64, &p.w[8], &p.w[9], 96, &mut ws.a5);
    relu_inplace(&mut ws.a5);
    maxpool_fwd(&ws.a5, 96, 4, 64, 2, 1, &mut ws.p5, &mut ws.i5);
    conv1d_fwd(&ws.p5, 192, t, &p.w[10], &p.w[11], 128, 3, 1, &mut ws.a6);
    relu_inplace(&mut ws.a6);
    conv1d_fwd(&ws.a6, 128, t, &p.w[12], &p.w[13], 128, 3, 2, &mut ws.a7);
    relu_inplace(&mut ws.a7);
    conv1d_fwd(&ws.a7, 128, t, &p.w[14], &p.w[15], CLASSES, 1, 1, &mut ws.y);
}

/// The scores after `forward`, time-major (`out[time * CLASSES + class]`), as the engine gives them.
pub fn logits_time_major(ws: &Ws) -> Vec<f32> {
    let mut out = vec![0f32; T_OUT * CLASSES];
    for c in 0..CLASSES {
        for t in 0..T_OUT {
            out[t * CLASSES + c] = ws.y[c * T_OUT + t];
        }
    }
    out
}

/// A time-major gradient as the channel-major array `backward` wants, multiplied by `scale`.
pub fn to_channel_major(g_time_major: &[f32], scale: f32) -> Vec<f32> {
    let mut out = vec![0f32; T_OUT * CLASSES];
    for t in 0..T_OUT {
        for c in 0..CLASSES {
            out[c * T_OUT + t] = g_time_major[t * CLASSES + c] * scale;
        }
    }
    out
}

/// The weight and bias tensors that start at `i` (a weight index), borrowed together.
fn wb(v: &mut [Vec<f32>], i: usize) -> (&mut [f32], &mut [f32]) {
    let (l, r) = v.split_at_mut(i + 1);
    (&mut l[i][..], &mut r[0][..])
}

/// Add the gradient of the loss to `g`, given `dy`, the gradient with respect to the scores (channel-major),
/// after a `forward` on the same `ws`. The first `frozen` convolution layers (0 to 5) are not trained: their
/// gradients are not computed, and the backward pass stops as soon as nothing below needs it.
pub fn backward(p: &Params, ws: &mut Ws, dy: &[f32], g: &mut Params, frozen: usize) {
    let t = T_OUT;
    // output layer
    {
        let (gw, gb) = wb(&mut g.w, 14);
        conv1d_grad_w(&ws.a7, 128, t, dy, CLASSES, 1, 1, gw, gb);
    }
    conv1d_grad_x(&p.w[14], 128, t, dy, CLASSES, 1, 1, &mut ws.d7);
    relu_back(&mut ws.d7, &ws.a7);
    // second 1-D layer
    {
        let (gw, gb) = wb(&mut g.w, 12);
        conv1d_grad_w(&ws.a6, 128, t, &ws.d7, 128, 3, 2, gw, gb);
    }
    conv1d_grad_x(&p.w[12], 128, t, &ws.d7, 128, 3, 2, &mut ws.d6);
    relu_back(&mut ws.d6, &ws.a6);
    // first 1-D layer
    {
        let (gw, gb) = wb(&mut g.w, 10);
        conv1d_grad_w(&ws.p5, 192, t, &ws.d6, 128, 3, 1, gw, gb);
    }
    conv1d_grad_x(&p.w[10], 192, t, &ws.d6, 128, 3, 1, &mut ws.dp5);
    // conv5
    if frozen >= 5 {
        return;
    }
    maxpool_back(&ws.dp5, &ws.i5, &mut ws.da5);
    relu_back(&mut ws.da5, &ws.a5);
    {
        let (gw, gb) = wb(&mut g.w, 8);
        conv3x3_grad_w(&ws.p4, 64, 4, 64, &ws.da5, 96, gw, gb);
    }
    if frozen >= 4 {
        return;
    }
    conv3x3_grad_x(&p.w[8], 64, 4, 64, &ws.da5, 96, &mut ws.dp4);
    // conv4
    maxpool_back(&ws.dp4, &ws.i4, &mut ws.da4);
    relu_back(&mut ws.da4, &ws.a4);
    {
        let (gw, gb) = wb(&mut g.w, 6);
        conv3x3_grad_w(&ws.a3, 64, 8, 64, &ws.da4, 64, gw, gb);
    }
    if frozen >= 3 {
        return;
    }
    conv3x3_grad_x(&p.w[6], 64, 8, 64, &ws.da4, 64, &mut ws.da3);
    // conv3
    relu_back(&mut ws.da3, &ws.a3);
    {
        let (gw, gb) = wb(&mut g.w, 4);
        conv3x3_grad_w(&ws.p2, 48, 8, 64, &ws.da3, 64, gw, gb);
    }
    if frozen >= 2 {
        return;
    }
    conv3x3_grad_x(&p.w[4], 48, 8, 64, &ws.da3, 64, &mut ws.dp2);
    // conv2
    maxpool_back(&ws.dp2, &ws.i2, &mut ws.da2);
    relu_back(&mut ws.da2, &ws.a2);
    {
        let (gw, gb) = wb(&mut g.w, 2);
        conv3x3_grad_w(&ws.p1, 24, 16, 128, &ws.da2, 48, gw, gb);
    }
    if frozen >= 1 {
        return;
    }
    conv3x3_grad_x(&p.w[2], 24, 16, 128, &ws.da2, 48, &mut ws.dp1);
    // conv1
    maxpool_back(&ws.dp1, &ws.i1, &mut ws.da1);
    relu_back(&mut ws.da1, &ws.a1);
    {
        let (gw, gb) = wb(&mut g.w, 0);
        conv3x3_grad_w(&ws.x0, 3, 32, 256, &ws.da1, 24, gw, gb);
    }
}

#[cfg(test)]
mod tests {
    use super::super::ctc;
    use super::super::optim::AdamW;
    use super::*;

    fn random_input(seed: u64) -> Vec<f32> {
        let mut rng = Rng::new(seed);
        (0..3 * H_IN * W_IN).map(|_| rng.normal()).collect()
    }

    /// loss and the gradient for one input/label pair
    fn loss_and_grads(p: &Params, input: &[f32], labels: &[usize], frozen: usize) -> (f64, Params) {
        let mut ws = Ws::new();
        ws.x0.copy_from_slice(input);
        forward(p, &mut ws);
        let lg = logits_time_major(&ws);
        let mut g = vec![0f32; T_OUT * CLASSES];
        let loss = ctc::loss_grad(&lg, T_OUT, CLASSES, labels, &mut g).expect("a loss");
        let dy = to_channel_major(&g, 1.0);
        let mut grads = Params::zeros();
        backward(p, &mut ws, &dy, &mut grads, frozen);
        (loss, grads)
    }

    #[test]
    fn the_file_round_trips_byte_for_byte() {
        let p = Params::random(3);
        let bytes = p.to_esn1();
        let back = Params::from_esn1(&bytes).expect("reads back");
        assert_eq!(back.to_esn1(), bytes);
        // The reader the engine loads has no batch-norm numbers (they are folded into the convolutions):
        // 255,933 numbers. The 257,037 in `stampnet.txt` counts the training copy, whose batch norms add
        // 2 x 552 = 1,104 (a scale and a shift for each of the 552 channels they cover).
        assert_eq!(p.count(), 255_933, "the reader has 255,933 numbers");
        // A file of that many numbers is exactly the size of the bundled stampnet.bin: 8 bytes of header,
        // 212 bytes of tensor headers, and 4 bytes for each number.
        assert_eq!(bytes.len(), 1_023_952, "the file is the size of the bundled reader");
        assert!(Params::from_esn1(&bytes[..bytes.len() - 5]).is_err());
        assert!(Params::from_esn1(b"nope").is_err());
        let mut bad = bytes.clone();
        bad[0] = b'X';
        assert!(Params::from_esn1(&bad).is_err());
    }

    #[test]
    fn the_trainers_forward_pass_equals_the_engines() {
        let p = Params::random(7);
        let bytes = p.to_esn1();
        let net = crate::stampnet::parse(&bytes).expect("the file the trainer writes must load in the engine");
        let input = random_input(3);
        let want = crate::stampnet::logits(&net, &input);
        let mut ws = Ws::new();
        ws.x0.copy_from_slice(&input);
        forward(&p, &mut ws);
        let got = logits_time_major(&ws);
        assert_eq!(got.len(), want.len());
        let worst = got.iter().zip(want.iter()).map(|(a, b)| (a - b).abs() / (1.0 + b.abs())).fold(0f32, f32::max);
        assert!(worst < 1e-3, "the trainer and the engine disagree by {worst}");
    }

    #[test]
    fn gradients_match_finite_differences_through_the_whole_network() {
        let mut p = Params::random(11);
        let input = random_input(5);
        let labels = vec![3usize, 5, 12, 2, 2, 12, 11, 1, 4];
        let (_, grads) = loss_and_grads(&p, &input, &labels, 0);
        let mut rng = Rng::new(99);
        let mut analytic: Vec<f64> = Vec::new();
        let mut numeric: Vec<f64> = Vec::new();
        for ti in [0usize, 1, 2, 4, 6, 8, 9, 10, 12, 14, 15] {
            for _ in 0..3 {
                let j = rng.below(p.w[ti].len());
                let eps = 1e-2f32;
                let old = p.w[ti][j];
                p.w[ti][j] = old + eps;
                let lp = loss_and_grads(&p, &input, &labels, 5).0;
                p.w[ti][j] = old - eps;
                let lm = loss_and_grads(&p, &input, &labels, 5).0;
                p.w[ti][j] = old;
                numeric.push((lp - lm) / (2.0 * eps as f64));
                analytic.push(grads.w[ti][j] as f64);
            }
        }
        let dotp: f64 = analytic.iter().zip(numeric.iter()).map(|(a, n)| a * n).sum();
        let na: f64 = analytic.iter().map(|a| a * a).sum::<f64>().sqrt();
        let nn: f64 = numeric.iter().map(|a| a * a).sum::<f64>().sqrt();
        assert!(na > 0.0 && nn > 0.0, "the gradients are all zero");
        let cos = dotp / (na * nn);
        assert!(cos > 0.95, "the analytic and numeric gradients disagree: cosine {cos}");
        assert!((na / nn - 1.0).abs() < 0.2, "their sizes differ: {na} vs {nn}");
    }

    #[test]
    fn frozen_layers_get_no_gradient_and_the_rest_do() {
        let p = Params::random(2);
        let input = random_input(4);
        let (_, g) = loss_and_grads(&p, &input, &[3, 5, 12, 2], 3);
        for ti in 0..6 {
            assert!(g.w[ti].iter().all(|v| *v == 0.0), "tensor {ti} is frozen");
        }
        for ti in 6..16 {
            assert!(g.w[ti].iter().any(|v| *v != 0.0), "tensor {ti} should have a gradient");
        }
        // frozen = 0 matches the unfrozen numbers where both exist
        let (_, full) = loss_and_grads(&p, &input, &[3, 5, 12, 2], 0);
        for ti in 6..16 {
            let worst = g.w[ti].iter().zip(full.w[ti].iter()).map(|(a, b)| (a - b).abs()).fold(0f32, f32::max);
            assert!(worst < 1e-4, "tensor {ti}: freezing the first layers must not change the later gradients ({worst})");
        }
    }

    #[test]
    fn a_few_steps_on_two_images_cut_the_loss_by_more_than_half() {
        let mut p = Params::random(2);
        let xs = [random_input(21), random_input(22)];
        let labs: [Vec<usize>; 2] = [vec![3, 5, 12, 2, 2, 12, 11, 1, 4], vec![7, 12, 8, 12, 11, 2, 1]];
        let mut opt = AdamW::new();
        let mut first = 0f64;
        let mut last = 0f64;
        for step in 0..30 {
            let mut total = Params::zeros();
            let mut loss = 0f64;
            for (x, l) in xs.iter().zip(labs.iter()) {
                let mut ws = Ws::new();
                ws.x0.copy_from_slice(x);
                forward(&p, &mut ws);
                let lg = logits_time_major(&ws);
                let mut g = vec![0f32; T_OUT * CLASSES];
                let ls = ctc::loss_grad(&lg, T_OUT, CLASSES, l, &mut g).expect("a loss");
                loss += ls / l.len() as f64;
                let dy = to_channel_major(&g, 1.0 / (l.len() as f32 * xs.len() as f32));
                backward(&p, &mut ws, &dy, &mut total, 0);
            }
            loss /= xs.len() as f64;
            if step == 0 {
                first = loss;
            }
            last = loss;
            super::super::optim::clip(&mut total, 5.0);
            opt.step(&mut p, &total, 2e-3, 1e-4, 0);
        }
        assert!(p.is_finite());
        assert!(last < 0.5 * first, "the loss went from {first} to {last}");
    }
}
