//! The CTC loss the reader is trained with, and its gradient.
//!
//! The reader gives, for each of 64 image columns, a probability for each of 13 symbols (blank, 0-9, an
//! apostrophe, a space). CTC says how likely a given text is: it adds up every way of lining the text up with
//! the columns. Training makes the right text more likely. The forward-backward pass here also gives, for every
//! column and symbol, how much each score should move (`softmax - occupancy`).
//!
//! `ember_core::constrain::ctc_log_prob` has the forward half of this for reading; this adds the backward half.
//! Tests compare both loss and gradient with numbers worked out by brute force over every alignment.

const NEG: f64 = f64::NEG_INFINITY;

fn lse(a: f64, b: f64) -> f64 {
    if a == NEG {
        return b;
    }
    if b == NEG {
        return a;
    }
    let m = a.max(b);
    m + ((a - m).exp() + (b - m).exp()).ln()
}

/// The loss `-ln P(labels)` for one sample, and its gradient with respect to the raw scores.
///
/// * `logits` - `t x c` scores, time-major (`logits[time * c + class]`).
/// * `labels` - class numbers `1..c` (class 0 is the blank). May be empty: the reader should then say nothing.
/// * `grad`   - receives the gradient, same layout as `logits`.
///
/// `None` when the text cannot be laid out in `t` columns (too long); the sample is then left out.
pub fn loss_grad(logits: &[f32], t: usize, c: usize, labels: &[usize], grad: &mut [f32]) -> Option<f64> {
    if t == 0 || c < 2 || logits.len() < t * c || grad.len() < t * c {
        return None;
    }
    if labels.iter().any(|&l| l == 0 || l >= c) {
        return None;
    }
    // log-softmax
    let mut lp = vec![0f64; t * c];
    for ti in 0..t {
        let row = &logits[ti * c..(ti + 1) * c];
        let mx = row.iter().fold(f32::NEG_INFINITY, |a, b| a.max(*b)) as f64;
        let sum: f64 = row.iter().map(|v| (*v as f64 - mx).exp()).sum();
        let ln = mx + sum.ln();
        for k in 0..c {
            lp[ti * c + k] = row[k] as f64 - ln;
        }
    }
    // blank, label, blank, label, ..., blank
    let s = 2 * labels.len() + 1;
    let ext: Vec<usize> = (0..s).map(|i| if i % 2 == 0 { 0 } else { labels[i / 2] }).collect();
    let mut alpha = vec![NEG; t * s];
    let mut beta = vec![NEG; t * s];
    alpha[0] = lp[ext[0]];
    if s > 1 {
        alpha[1] = lp[ext[1]];
    }
    for ti in 1..t {
        for si in 0..s {
            let mut a = alpha[(ti - 1) * s + si];
            if si >= 1 {
                a = lse(a, alpha[(ti - 1) * s + si - 1]);
            }
            if si >= 2 && ext[si] != 0 && ext[si] != ext[si - 2] {
                a = lse(a, alpha[(ti - 1) * s + si - 2]);
            }
            if a != NEG {
                alpha[ti * s + si] = a + lp[ti * c + ext[si]];
            }
        }
    }
    let last = (t - 1) * s;
    let ll = if s > 1 { lse(alpha[last + s - 1], alpha[last + s - 2]) } else { alpha[last] };
    if ll == NEG || ll.is_nan() {
        return None;
    }
    beta[last + s - 1] = lp[(t - 1) * c + ext[s - 1]];
    if s > 1 {
        beta[last + s - 2] = lp[(t - 1) * c + ext[s - 2]];
    }
    for ti in (0..t - 1).rev() {
        for si in 0..s {
            let mut b = beta[(ti + 1) * s + si];
            if si + 1 < s {
                b = lse(b, beta[(ti + 1) * s + si + 1]);
            }
            if si + 2 < s && ext[si + 2] != 0 && ext[si + 2] != ext[si] {
                b = lse(b, beta[(ti + 1) * s + si + 2]);
            }
            if b != NEG {
                beta[ti * s + si] = b + lp[ti * c + ext[si]];
            }
        }
    }
    for ti in 0..t {
        for k in 0..c {
            let mut acc = NEG;
            for si in 0..s {
                if ext[si] == k {
                    acc = lse(acc, alpha[ti * s + si] + beta[ti * s + si]);
                }
            }
            let occupancy = if acc == NEG { 0.0 } else { (acc - lp[ti * c + k] - ll).exp() };
            grad[ti * c + k] = (lp[ti * c + k].exp() - occupancy) as f32;
        }
    }
    Some(-ll)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn f(n: usize, salt: usize) -> Vec<f32> {
        (0..n).map(|i| (((i * 37 + salt * 11) % 23) as f32 - 11.0) / 7.0).collect()
    }

    fn check(t: usize, c: usize, labels: &[usize], loss: f64, grad: &[f32]) {
        let z = f(t * c, 1);
        let mut g = vec![0f32; t * c];
        let l = loss_grad(&z, t, c, labels, &mut g).expect("a loss");
        assert!((l - loss).abs() < 1e-4, "{labels:?}: loss {l} want {loss}");
        for (i, (a, b)) in g.iter().zip(grad.iter()).enumerate() {
            assert!((a - b).abs() < 2e-4, "{labels:?} grad[{i}]: got {a} want {b}");
        }
    }

    #[test]
    fn loss_and_gradient_match_numpy_brute_force() {
        check(
            5,
            4,
            &[1, 2],
            3.986986,
            &[
                -0.637380, -0.033968, 0.525948, 0.145400, -0.192333, -0.139696, 0.037536, 0.294493, 0.027973, -0.213983, 0.134656, 0.051354, -0.197978, -0.049619, -0.046895,
                0.294493, 0.020304, 0.671946, -0.743605, 0.051354,
            ],
        );
        // a doubled symbol needs a blank between its two copies
        check(
            5,
            4,
            &[2, 2],
            4.715689,
            &[
                -0.044249, 0.071179, -0.172331, 0.145400, -0.381544, 0.144166, -0.057115, 0.294493, -0.243852, 0.671946, -0.479449, 0.051354, -0.381544, 0.144166, -0.057115,
                0.294493, -0.210784, 0.671946, -0.512517, 0.051354,
            ],
        );
        // no text at all (a crop with no stamp): the reader should say nothing
        check(
            5,
            4,
            &[],
            7.454140,
            &[
                -0.742527, 0.071179, 0.525948, 0.145400, -0.478514, 0.144166, 0.039855, 0.294493, -0.909062, 0.671946, 0.185762, 0.051354, -0.478514, 0.144166, 0.039855,
                0.294493, -0.909062, 0.671946, 0.185762, 0.051354,
            ],
        );
        check(
            6,
            5,
            &[3, 1, 3],
            8.484448,
            &[
                -0.294527, 0.034314, 0.253546, -0.511259, 0.517925, -0.233142, -0.162045, 0.253546, -0.376284, 0.517925, -0.129946, -0.298438, 0.505623, -0.115883, 0.038643,
                -0.129946, -0.298438, 0.505623, -0.115883, 0.038643, -0.109740, -0.127930, 0.505623, -0.306597, 0.038643, -0.171124, 0.068429, 0.505623, -0.441571, 0.038643,
            ],
        );
    }

    #[test]
    fn a_text_too_long_for_the_columns_is_left_out_not_guessed() {
        let z = f(3 * 4, 1);
        let mut g = vec![0f32; 12];
        assert!(loss_grad(&z, 3, 4, &[1, 2, 3, 1], &mut g).is_none());
        assert!(loss_grad(&z, 3, 4, &[0], &mut g).is_none(), "the blank is not a label");
        assert!(loss_grad(&z, 3, 4, &[4], &mut g).is_none(), "a class that does not exist");
    }

    #[test]
    fn the_gradient_of_each_column_sums_to_zero() {
        // softmax sums to 1 and the occupancy sums to 1 over classes, so each column's gradient sums to 0.
        let (t, c) = (6usize, 5usize);
        let z = f(t * c, 3);
        let mut g = vec![0f32; t * c];
        loss_grad(&z, t, c, &[3, 1, 3], &mut g).expect("a loss");
        for ti in 0..t {
            let s: f32 = g[ti * c..(ti + 1) * c].iter().sum();
            assert!(s.abs() < 1e-5, "column {ti} sums to {s}");
        }
    }
}
