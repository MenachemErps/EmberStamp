//! The trainer: teaches the reader from your stamps, tests it on stamps it has not seen, and says whether it
//! got better.
//!
//! How it works, and why:
//! * It starts from the reader you have now, not from nothing, and trains gently (a small learning rate; by
//!   default the first three convolution layers, which find strokes and edges, are left alone). That keeps what
//!   the reader already knows and is much faster than starting over.
//! * Every picture is altered a little each time it is used (`augment`), so a few hundred stamps go a long way.
//!   About one in twenty-five is turned upside down and given no text at all, so the reader keeps learning to
//!   say nothing about things that are not stamps.
//! * Stamps it still gets wrong are practised more (a running average of each stamp's loss steers the picks).
//! * Every so often it is tested on the stamps kept aside, the way the app reads (same decoder and all). The best
//!   result is kept; it stops early when there has been no progress for a while. If the first attempt does not
//!   beat the reader you have, a second, gentler attempt is made.
//! * A new reader is only worth switching to if it gets clearly more of the kept-aside stamps right than it breaks,
//!   and does not start reading dates in upside-down stamps (`gate`).
//!
//! Work is spread over threads (one image per thread at a time); nothing here touches the disk or the UI.

use super::augment::{augment, rot180};
use super::ctc;
use super::data::{Loaded, Sample};
use super::optim::{clip, AdamW};
use super::reader::{backward, forward, logits_time_major, to_channel_major, Params, Ws};
use super::rng::Rng;
use crate::model::EngineOptions;
use crate::stampnet::{self, Net, CLASSES, T_OUT};
use image::RgbImage;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Instant;

/// Fewest kept-aside stamps a result can be judged on.
pub const MIN_HELD: usize = 12;
/// Fewest stamps worth learning from at all.
pub const MIN_TRAIN: usize = 40;

#[derive(Clone, Debug)]
pub struct Config {
    /// Learning rates to try, in order; the next is only tried if the best so far is no better than the start.
    pub lrs: Vec<f32>,
    pub max_steps: usize,
    pub max_minutes: f32,
    pub eval_every: usize,
    /// Stop an attempt after this many tests in a row without progress.
    pub patience: usize,
    pub batch: usize,
    /// How many leading convolution layers are left alone (0 to 5).
    pub frozen: usize,
    pub threads: usize,
    pub seed: u64,
}

/// A sensible number of worker threads: all but one of the cores, so the window stays smooth.
pub fn default_threads() -> usize {
    std::thread::available_parallelism().map(|n| n.get()).unwrap_or(2).saturating_sub(1).max(1)
}

impl Config {
    /// The usual run: first layers kept, two gentle attempts at most.
    pub fn quick(threads: usize) -> Config {
        Config { lrs: vec![1.5e-4, 4e-5], max_steps: 1200, max_minutes: 22.0, eval_every: 100, patience: 4, batch: 32, frozen: 3, threads, seed: 1 }
    }

    /// The long run: up to 6000 steps (the length of a full run of `train_stamps.py`), every layer adjusted, and
    /// more patience before it stops for lack of progress.
    pub fn thorough(threads: usize) -> Config {
        Config { lrs: vec![2e-4, 6e-5], max_steps: 6000, max_minutes: 150.0, eval_every: 200, patience: 8, batch: 32, frozen: 0, threads, seed: 1 }
    }
}

/// The time an attempt may take: the first gets three quarters of what is left (a second attempt only runs if the
/// first found nothing better), any later one gets the rest. Never less than half a minute.
pub fn attempt_budget(total_secs: f32, used_secs: f32, attempt: usize, attempts: usize) -> f32 {
    let left = (total_secs - used_secs).max(0.0);
    let share = if attempt == 0 && attempts > 1 { left * 0.75 } else { left };
    share.max(30.0)
}

/// What the window is told while it runs.
#[derive(Clone, Debug, Default)]
pub struct Progress {
    /// "baseline" (testing the current reader), "train", or "final".
    pub phase: String,
    pub attempt: usize,
    pub attempts: usize,
    pub step: usize,
    pub steps: usize,
    /// Recent average loss per character (lower is better).
    pub loss: f32,
    /// The share of the kept-aside stamps the reader you have gets right...
    pub held_start: f32,
    /// ...the one being trained right now gets right...
    pub held_now: f32,
    /// ...and the best so far.
    pub held_best: f32,
    pub held_n: usize,
    pub eta_sec: u32,
    /// (step, share right) at each test, for the little chart.
    pub history: Vec<(usize, f32)>,
    pub message: String,
}

pub struct Outcome {
    /// The best reader found (an ESN1 file). The one you started with if nothing beat it.
    pub best: Vec<u8>,
    pub improved: bool,
    /// For each kept-aside stamp: did the starting reader get it right / did the best one?
    pub baseline_ok: Vec<bool>,
    pub best_ok: Vec<bool>,
    /// Upside-down kept-aside stamps the reader read a date from (it should say nothing).
    pub fp_before: usize,
    pub fp_after: usize,
    pub steps: usize,
    pub attempts_used: usize,
    pub seconds: f32,
    pub cancelled: bool,
}

// ------------------------------------------------------------------------------------------ reading

/// Spaces and the different apostrophes do not matter when comparing a reading with a label.
pub fn norm(s: &str) -> String {
    s.chars().filter(|c| !c.is_whitespace()).map(|c| if matches!(c, '\u{2019}' | '\u{2018}' | '`' | '\u{b4}') { '\'' } else { c }).collect()
}

/// What the reader makes of a stamp, the way the app reads it.
fn read_text(net: &Net, s: &Sample, opts: &EngineOptions) -> String {
    stampnet::read_outcome_with(net, &s.img, opts).map(|(r, _)| r.text).unwrap_or_default()
}

fn is_correct(net: &Net, s: &Sample, opts: &EngineOptions) -> bool {
    norm(&read_text(net, s, opts)) == norm(&s.label)
}

/// Run `f` over the samples on `threads` threads, results in order.
fn par_map<T: Send, F: Fn(&Sample) -> T + Sync>(samples: &[Sample], threads: usize, f: F) -> Vec<T> {
    let n = samples.len();
    if n == 0 {
        return Vec::new();
    }
    let nt = threads.max(1).min(n);
    let chunk = (n + nt - 1) / nt;
    let mut out: Vec<T> = Vec::with_capacity(n);
    let f = &f;
    std::thread::scope(|sc| {
        let mut handles = Vec::new();
        for part in samples.chunks(chunk) {
            handles.push(sc.spawn(move || part.iter().map(|s| f(s)).collect::<Vec<T>>()));
        }
        for h in handles {
            if let Ok(v) = h.join() {
                out.extend(v);
            }
        }
    });
    out
}

/// For each sample: did the reader read exactly the label?
pub fn evaluate(net: &Net, samples: &[Sample], opts: &EngineOptions, threads: usize) -> Vec<bool> {
    let mut ok = par_map(samples, threads, |s| is_correct(net, s, opts));
    ok.resize(samples.len(), false);
    ok
}

/// How many of the samples, turned upside down, the reader still reads a date from (it should read none).
pub fn false_positives(net: &Net, samples: &[Sample], opts: &EngineOptions, threads: usize) -> usize {
    par_map(samples, threads, |s| {
        let flipped = rot180(&s.img);
        stampnet::read_outcome_with(net, &flipped, opts).map(|(r, _)| !r.dates.is_empty()).unwrap_or(false)
    })
    .into_iter()
    .filter(|b| *b)
    .count()
}

/// A text report of every stamp the reader gets wrong: what you typed, what it read, and whether it was kept
/// aside. Wrong labels show up here, and fixing them is the cheapest way to a better reader.
pub fn mistakes_text(net: &Net, train: &[Sample], held: &[Sample], opts: &EngineOptions, threads: usize) -> String {
    let mut lines: Vec<String> = Vec::new();
    let mut wrong = 0usize;
    let mut total = 0usize;
    for (set, tag) in [(train, "trained"), (held, "held out")] {
        let reads = par_map(set, threads, |s| read_text(net, s, opts));
        for (s, r) in set.iter().zip(reads.iter()) {
            total += 1;
            if norm(r) != norm(&s.label) {
                wrong += 1;
                lines.push(format!("[{tag}] {}  typed: {:?}  read: {:?}  photo: {}", s.name, s.label, r, s.photo));
            }
        }
    }
    let mut out = format!("{wrong} of {total} stamps are read differently from the label you gave them.\nA label that is wrong (or a crop that is cut off) shows up here; fix those and train again.\n\n");
    out.push_str(&lines.join("\n"));
    out.push('\n');
    out
}

/// The `stampnet_check.bin` file for a reader: a fixed input and the scores this trainer's own forward pass gives
/// for it. The engine's test then checks that the engine, loading the file, gets the same scores.
pub fn check_file(params: &Params) -> Vec<u8> {
    let img = RgbImage::from_fn(160, 40, |x, y| {
        let v = ((x * 7 + y * 13) % 255) as u8;
        image::Rgb([v, v / 2, 30])
    });
    let input = stampnet::prepare(&img);
    let mut ws = Ws::new();
    ws.x0.copy_from_slice(&input);
    forward(params, &mut ws);
    let out = logits_time_major(&ws);
    let mut b: Vec<u8> = Vec::new();
    b.extend_from_slice(b"ESC1");
    b.extend_from_slice(&(input.len() as u32).to_le_bytes());
    for v in &input {
        b.extend_from_slice(&v.to_le_bytes());
    }
    b.extend_from_slice(&(out.len() as u32).to_le_bytes());
    for v in &out {
        b.extend_from_slice(&v.to_le_bytes());
    }
    b
}

// ------------------------------------------------------------------------------------------ the gate

#[derive(Clone, Debug)]
pub struct Gate {
    pub passed: bool,
    pub fixed: usize,
    pub broken: usize,
    pub reason: String,
}

/// Is the new reader clearly better? `ok0` / `ok1`: per kept-aside stamp, was the old / new reader right.
/// `fp0` / `fp1`: upside-down stamps the old / new reader read a date from.
///
/// The kept-aside set is small (a few hundred stamps at most), so one stamp is a fraction of a percent of
/// noise. The comparison is paired (the same stamps for both), and it needs a margin: more fixed than broken
/// by at least two stamps or 2%, and at least twice as many fixed as broken.
pub fn gate(ok0: &[bool], ok1: &[bool], fp0: usize, fp1: usize) -> Gate {
    let n = ok0.len().min(ok1.len());
    let fixed = (0..n).filter(|&i| !ok0[i] && ok1[i]).count();
    let broken = (0..n).filter(|&i| ok0[i] && !ok1[i]).count();
    if n < MIN_HELD {
        return Gate {
            passed: false,
            fixed,
            broken,
            reason: format!("Only {n} stamps were kept aside to test with; at least {MIN_HELD} are needed to judge it fairly."),
        };
    }
    let margin = ((n as f32 * 0.02).ceil() as usize).max(2);
    if fixed < broken + margin || fixed < 2 * broken {
        return Gate {
            passed: false,
            fixed,
            broken,
            reason: format!("It fixed {fixed} and broke {broken} of the {n} test stamps - not a clear enough gain (it needs at least {margin} more fixed than broken)."),
        };
    }
    let fp_margin = ((n as f32 * 0.02).ceil() as usize).max(1);
    if fp1 > fp0 + fp_margin {
        return Gate {
            passed: false,
            fixed,
            broken,
            reason: format!("It got better on stamps but began reading dates in {fp1} upside-down stamps (it was {fp0}); that would invent dates."),
        };
    }
    Gate { passed: true, fixed, broken, reason: format!("It fixed {fixed} and broke {broken} of the {n} stamps it had never trained on.") }
}

// ------------------------------------------------------------------------------------------ the loop

/// Learning rate at `frac` (0 to 1) of the way through: a short warm-up, then a smooth fall to 2%.
pub fn lr_at(max: f32, frac: f32) -> f32 {
    let warm = 0.04f32;
    let f = frac.clamp(0.0, 1.0);
    if f < warm {
        max * (0.1 + 0.9 * f / warm)
    } else {
        let c = 0.5 * (1.0 + (std::f32::consts::PI * (f - warm) / (1.0 - warm)).cos());
        max * (0.02 + 0.98 * c)
    }
}

struct Worker {
    ws: Ws,
    grads: Params,
}

struct Item {
    idx: usize,
    seed: u64,
    neg: bool,
}

/// One picture through the network and back; returns its loss per character, or `None` if it cannot be used.
fn one_sample(params: &Params, s: &Sample, it: &Item, w: &mut Worker, frozen: usize, scale_batch: f32) -> Option<f32> {
    let mut rng = Rng::new(it.seed);
    let flipped;
    let src: &RgbImage = if it.neg {
        flipped = rot180(&s.img);
        &flipped
    } else {
        &s.img
    };
    let img = augment(src, &mut rng);
    let input = stampnet::prepare(&img);
    if input.len() != w.ws.x0.len() {
        return None;
    }
    w.ws.x0.copy_from_slice(&input);
    forward(params, &mut w.ws);
    let lg = logits_time_major(&w.ws);
    let labels: &[usize] = if it.neg { &[] } else { &s.classes };
    let mut g = vec![0f32; T_OUT * CLASSES];
    let loss = ctc::loss_grad(&lg, T_OUT, CLASSES, labels, &mut g)?;
    let denom = labels.len().max(1) as f32;
    let dy = to_channel_major(&g, scale_batch / denom);
    backward(params, &mut w.ws, &dy, &mut w.grads, frozen);
    Some(loss as f32 / denom)
}

/// One batch spread over the workers. Each worker's `grads` ends up holding its share of the batch gradient.
fn run_step(params: &Params, samples: &[Sample], items: &[Item], workers: &mut [Worker], frozen: usize) -> Vec<(usize, f32)> {
    for w in workers.iter_mut() {
        w.grads.zero();
    }
    let n_items = items.len();
    if n_items == 0 {
        return Vec::new();
    }
    let nt = workers.len().min(n_items).max(1);
    let chunk = (n_items + nt - 1) / nt;
    let scale_batch = 1.0 / n_items as f32;
    let mut results: Vec<(usize, f32)> = Vec::new();
    std::thread::scope(|sc| {
        let mut handles = Vec::new();
        for (part, w) in items.chunks(chunk).zip(workers.iter_mut()) {
            handles.push(sc.spawn(move || {
                let mut out: Vec<(usize, f32)> = Vec::new();
                for it in part {
                    if let Some(l) = one_sample(params, &samples[it.idx], it, w, frozen, scale_batch) {
                        out.push((it.idx, l));
                    }
                }
                out
            }));
        }
        for h in handles {
            if let Ok(v) = h.join() {
                results.extend(v);
            }
        }
    });
    results
}

fn score(ok: &[bool]) -> usize {
    ok.iter().filter(|b| **b).count()
}

/// Teach the reader. `base` is the reader to start from (an ESN1 file). Calls `on` now and then with progress.
/// `cancel` is checked every step. Never changes anything outside this call.
pub fn run(base: &[u8], ds: &Loaded, opts: &EngineOptions, cfg: &Config, cancel: &AtomicBool, on: &mut dyn FnMut(&Progress)) -> Result<Outcome, String> {
    let started = Instant::now();
    if ds.train.is_empty() {
        return Err("there are no stamps to learn from".to_string());
    }
    if ds.held.is_empty() {
        return Err("there are no stamps kept aside to test with".to_string());
    }
    if cfg.lrs.is_empty() || cfg.batch == 0 || cfg.max_steps == 0 {
        return Err("the training settings are empty".to_string());
    }
    let base_params = Params::from_esn1(base)?;
    let base_net = stampnet::parse(base).ok_or_else(|| "the reader you have could not be loaded".to_string())?;
    // Tests judge the reading, not the year range: stamps outside it would be "wrong" for every reader alike.
    let mut eo = opts.clone();
    eo.min_year = 1900;
    eo.max_year = 2099;
    eo.date_hints = Vec::new();
    let threads = cfg.threads.max(1);
    let held_n = ds.held.len();
    let frac = |n: usize| n as f32 / held_n as f32;

    let mut prog = Progress {
        phase: "baseline".to_string(),
        attempts: cfg.lrs.len(),
        steps: cfg.max_steps,
        held_n,
        message: format!("Testing the reader you have on {held_n} stamps it will not train on"),
        ..Default::default()
    };
    on(&prog);
    let ok0 = evaluate(&base_net, &ds.held, &eo, threads);
    let fp0 = false_positives(&base_net, &ds.held, &eo, threads);
    let score0 = score(&ok0);
    prog.held_start = frac(score0);
    prog.held_now = prog.held_start;
    prog.held_best = prog.held_start;
    prog.history.push((0, prog.held_start));
    prog.phase = "train".to_string();
    prog.message = "Teaching the reader".to_string();
    on(&prog);

    let mut best_score = score0;
    let mut best_bytes: Vec<u8> = base.to_vec();
    let mut best_ok: Vec<bool> = ok0.clone();
    let mut total_steps = 0usize;
    let mut attempts_used = 0usize;
    let mut cancelled = false;
    let mut workers: Vec<Worker> = (0..threads).map(|_| Worker { ws: Ws::new(), grads: Params::zeros() }).collect();
    let mut rng = Rng::new(cfg.seed);
    let mut step_offset = 0usize;

    'attempts: for (ai, &lr_max) in cfg.lrs.iter().enumerate() {
        if cancel.load(Ordering::Relaxed) {
            cancelled = true;
            break;
        }
        // A second attempt is only worth it when the first found nothing better than the reader you have.
        if ai > 0 && best_score > score0 {
            break;
        }
        attempts_used = ai + 1;
        prog.attempt = attempts_used;
        let mut params = base_params.clone();
        let mut opt = AdamW::new();
        let budget = attempt_budget(cfg.max_minutes * 60.0, started.elapsed().as_secs_f32(), ai, cfg.lrs.len());
        let t0 = Instant::now();
        let mut stale = 0usize;
        let mut local_best: Option<usize> = None;
        let mut ema = vec![0f32; ds.train.len()];
        let mut recent: Vec<f32> = Vec::new();
        let mut last_eval_step = 0usize;
        for step in 1..=cfg.max_steps {
            if cancel.load(Ordering::Relaxed) {
                cancelled = true;
                break 'attempts;
            }
            let elapsed = t0.elapsed().as_secs_f32();
            let f = (step as f32 / cfg.max_steps as f32).max(elapsed / budget);
            if f > 1.0 {
                break;
            }
            let lr = lr_at(lr_max, f);
            // pick the batch: stamps it still gets wrong, and ones you trust more, come up more often
            let known: Vec<f32> = ema.iter().cloned().filter(|v| *v > 0.0).collect();
            let mean = if known.is_empty() { 1.0 } else { known.iter().sum::<f32>() / known.len() as f32 };
            let mut cum: Vec<f32> = Vec::with_capacity(ds.train.len());
            let mut acc = 0f32;
            for (i, s) in ds.train.iter().enumerate() {
                let mult = if ema[i] > 0.0 && mean > 0.0 { (ema[i] / mean).clamp(0.5, 3.0) } else { 1.0 };
                acc += s.weight * mult;
                cum.push(acc);
            }
            let mut items: Vec<Item> = Vec::with_capacity(cfg.batch);
            for _ in 0..cfg.batch {
                let r = rng.f32() * acc;
                let idx = cum.partition_point(|c| *c <= r).min(ds.train.len() - 1);
                items.push(Item { idx, seed: rng.next_u64(), neg: rng.chance(0.04) });
            }
            let losses = run_step(&params, &ds.train, &items, &mut workers, cfg.frozen);
            let mut total = Params::zeros();
            for w in workers.iter() {
                total.add(&w.grads);
            }
            if !total.is_finite() {
                return Err("training went wrong (the numbers stopped being numbers); nothing was changed".to_string());
            }
            clip(&mut total, 5.0);
            opt.step(&mut params, &total, lr, 1e-4, cfg.frozen);
            for (idx, l) in losses.iter() {
                ema[*idx] = if ema[*idx] > 0.0 { 0.7 * ema[*idx] + 0.3 * l } else { *l };
                recent.push(*l);
            }
            if recent.len() > 200 {
                let cut = recent.len() - 200;
                recent.drain(..cut);
            }
            total_steps += 1;
            let avg_step = elapsed.max(0.001) / step as f32;
            let steps_left = ((cfg.max_steps - step) as f32).min(((budget - elapsed) / avg_step).max(0.0));
            prog.step = step_offset + step;
            prog.steps = step_offset + cfg.max_steps;
            prog.loss = if recent.is_empty() { 0.0 } else { recent.iter().sum::<f32>() / recent.len() as f32 };
            prog.eta_sec = (steps_left * avg_step).min(86_400.0) as u32;
            if step == 1 || step % 4 == 0 {
                on(&prog);
            }
            if step % cfg.eval_every == 0 {
                last_eval_step = step;
                prog.message = format!("Testing on {held_n} stamps it has not seen");
                on(&prog);
                let bytes = params.to_esn1();
                if let Some(net) = stampnet::parse(&bytes) {
                    let ok = evaluate(&net, &ds.held, &eo, threads);
                    let sc = score(&ok);
                    prog.held_now = frac(sc);
                    if sc > best_score {
                        best_score = sc;
                        best_bytes = bytes;
                        best_ok = ok;
                    }
                    prog.held_best = frac(best_score);
                    prog.history.push((step_offset + step, prog.held_now));
                    if local_best.map_or(true, |b| sc > b) {
                        local_best = Some(sc);
                        stale = 0;
                    } else {
                        stale += 1;
                    }
                }
                prog.message = "Teaching the reader".to_string();
                on(&prog);
                if stale >= cfg.patience {
                    break;
                }
            }
        }
        // one more test at the end of the attempt if the last steps have not been tested
        let ran = prog.step.saturating_sub(step_offset);
        if ran > last_eval_step && !cancelled {
            let bytes = params.to_esn1();
            if let Some(net) = stampnet::parse(&bytes) {
                let ok = evaluate(&net, &ds.held, &eo, threads);
                let sc = score(&ok);
                prog.held_now = frac(sc);
                if sc > best_score {
                    best_score = sc;
                    best_bytes = bytes;
                    best_ok = ok;
                }
                prog.held_best = frac(best_score);
                prog.history.push((prog.step, prog.held_now));
                on(&prog);
            }
        }
        step_offset += ran;
    }

    prog.phase = "final".to_string();
    prog.message = "Checking the result".to_string();
    on(&prog);
    let improved = best_score > score0;
    let fp_after = if improved {
        match stampnet::parse(&best_bytes) {
            Some(net) => false_positives(&net, &ds.held, &eo, threads),
            None => fp0,
        }
    } else {
        fp0
    };
    Ok(Outcome {
        best: best_bytes,
        improved,
        baseline_ok: ok0,
        best_ok,
        fp_before: fp0,
        fp_after,
        steps: total_steps,
        attempts_used,
        seconds: started.elapsed().as_secs_f32(),
        cancelled,
    })
}

#[cfg(test)]
mod tests {
    use super::super::data::classes_of;
    use super::*;

    fn sample(label: &str, tint: u8, held: bool) -> Sample {
        let img = RgbImage::from_fn(128, 32, |x, y| {
            if (x / 8 + y / 8) % 2 == 0 {
                image::Rgb([240, 110 + tint % 40, 30])
            } else {
                image::Rgb([20, 20 + tint % 30, 20])
            }
        });
        Sample {
            img,
            label: label.to_string(),
            classes: classes_of(label).expect("known characters"),
            weight: 1.0,
            photo: format!("photo-{label}-{tint}-{held}"),
            name: format!("{label}-{tint}.png"),
            how: "hand".to_string(),
        }
    }

    fn dataset() -> Loaded {
        let labels = ["6 17 '03", "2 4 '02", "11 30 '01", "8 8 '03", "7 1 '02", "12 25 '03"];
        let mut train = Vec::new();
        let mut held = Vec::new();
        for (i, l) in labels.iter().enumerate() {
            train.push(sample(l, i as u8 * 7, false));
            held.push(sample(l, i as u8 * 11 + 3, true));
        }
        Loaded { train, held, skipped: Vec::new(), by_how: Vec::new(), folders: 1 }
    }

    #[test]
    fn the_runs_have_the_lengths_the_window_promises() {
        assert_eq!(Config::quick(1).max_steps, 1200);
        assert_eq!(Config::thorough(1).max_steps, 6000);
        assert_eq!(Config::thorough(1).frozen, 0);
    }

    #[test]
    fn the_first_attempt_gets_most_of_the_time() {
        // 150 minutes, nothing used yet, two attempts: the first may use 75%
        assert!((attempt_budget(9000.0, 0.0, 0, 2) - 6750.0).abs() < 1e-3);
        // the second gets whatever is left
        assert!((attempt_budget(9000.0, 6000.0, 1, 2) - 3000.0).abs() < 1e-3);
        // one attempt only: all of it
        assert!((attempt_budget(9000.0, 0.0, 0, 1) - 9000.0).abs() < 1e-3);
        // never less than half a minute
        assert!((attempt_budget(60.0, 59.0, 1, 2) - 30.0).abs() < 1e-3);
    }

    #[test]
    fn the_gate_wants_a_clear_gain_on_enough_stamps() {
        let n = 100usize;
        let mk = |ok: &dyn Fn(usize) -> bool| -> Vec<bool> { (0..n).map(|i| ok(i)).collect() };
        let before = mk(&|i| i < 80);
        // 10 fixed, 1 broken: passes
        let after = mk(&|i| (i < 80 && i != 5) || (80..90).contains(&i));
        let g = gate(&before, &after, 0, 0);
        assert!(g.passed, "{}", g.reason);
        assert_eq!((g.fixed, g.broken), (10, 1));
        // 3 fixed, 0 broken on 100 stamps: the margin is max(2, 2) = 2, so 3 passes
        let after = mk(&|i| i < 83);
        assert!(gate(&before, &after, 0, 0).passed);
        // 2 fixed, 1 broken: not clear
        let after = mk(&|i| (i < 80 && i != 5) || (80..82).contains(&i));
        assert!(!gate(&before, &after, 0, 0).passed);
        // many fixed but nearly as many broken
        let after = mk(&|i| (i >= 20 && i < 80) || (80..100).contains(&i));
        assert!(!gate(&before, &after, 0, 0).passed);
        // no change
        assert!(!gate(&before, &before, 0, 0).passed);
    }

    #[test]
    fn the_gate_refuses_a_small_test_set_and_inventing_dates() {
        let before = vec![false; 8];
        let after = vec![true; 8];
        let g = gate(&before, &after, 0, 0);
        assert!(!g.passed && g.reason.contains("kept aside"), "{}", g.reason);
        let before = vec![false; 50];
        let after = vec![true; 50];
        assert!(gate(&before, &after, 0, 1).passed);
        let g = gate(&before, &after, 0, 5);
        assert!(!g.passed && g.reason.contains("upside-down"), "{}", g.reason);
    }

    #[test]
    fn the_learning_rate_warms_up_then_falls() {
        let m = 1e-3f32;
        assert!((lr_at(m, 0.0) - 1e-4).abs() < 1e-8);
        assert!((lr_at(m, 0.04) - m).abs() < 1e-6);
        assert!(lr_at(m, 0.5) < lr_at(m, 0.1));
        assert!((lr_at(m, 1.0) - 0.02 * m).abs() < 1e-6);
        assert!((lr_at(m, 2.0) - lr_at(m, 1.0)).abs() < 1e-9, "past the end it stays at the floor");
    }

    #[test]
    fn comparing_readings_ignores_spacing_and_apostrophe_style() {
        assert_eq!(norm("6 17 \u{2019}03"), norm("6  17 '03"));
        assert_ne!(norm("6 17 '03"), norm("6 18 '03"));
    }

    #[test]
    fn the_check_file_is_the_format_the_engine_tests_read() {
        let p = Params::random(4);
        let b = check_file(&p);
        assert_eq!(&b[..4], b"ESC1");
        let n_in = u32::from_le_bytes([b[4], b[5], b[6], b[7]]) as usize;
        assert_eq!(n_in, 3 * 32 * 256);
        let at = 8 + 4 * n_in;
        let n_out = u32::from_le_bytes([b[at], b[at + 1], b[at + 2], b[at + 3]]) as usize;
        assert_eq!(n_out, T_OUT * CLASSES);
        assert_eq!(b.len(), at + 4 + 4 * n_out);
    }

    #[test]
    fn a_short_run_works_end_to_end_and_hands_back_a_loadable_reader() {
        let ds = dataset();
        let base = Params::random(8).to_esn1();
        let mut cfg = Config::quick(2);
        cfg.lrs = vec![1e-3];
        cfg.max_steps = 4;
        cfg.eval_every = 2;
        cfg.patience = 2;
        cfg.batch = 4;
        let cancel = AtomicBool::new(false);
        let mut seen = 0usize;
        let out = run(&base, &ds, &EngineOptions::default(), &cfg, &cancel, &mut |p| {
            seen += 1;
            assert!(p.held_n == 6);
        })
        .expect("a run");
        assert!(seen >= 3, "progress was reported {seen} times");
        assert_eq!(out.baseline_ok.len(), 6);
        assert_eq!(out.best_ok.len(), 6);
        assert!(out.steps >= 1 && out.steps <= 4);
        assert!(!out.cancelled);
        let back = Params::from_esn1(&out.best).expect("what comes back is a reader file");
        assert!(back.is_finite());
        assert!(stampnet::parse(&out.best).is_some());
    }

    #[test]
    fn stopping_midway_is_reported_and_leaves_the_start_as_the_best() {
        let ds = dataset();
        let base = Params::random(8).to_esn1();
        let mut cfg = Config::quick(2);
        cfg.max_steps = 50;
        cfg.batch = 2;
        let cancel = AtomicBool::new(true);
        let out = run(&base, &ds, &EngineOptions::default(), &cfg, &cancel, &mut |_| {}).expect("a run");
        assert!(out.cancelled);
        assert!(!out.improved);
        assert_eq!(out.best, base);
    }

    #[test]
    fn bad_input_is_an_error_not_a_crash() {
        let ds = dataset();
        let cancel = AtomicBool::new(false);
        assert!(run(b"junk", &ds, &EngineOptions::default(), &Config::quick(1), &cancel, &mut |_| {}).is_err());
        let empty = Loaded { train: Vec::new(), held: Vec::new(), skipped: Vec::new(), by_how: Vec::new(), folders: 0 };
        let base = Params::random(1).to_esn1();
        assert!(run(&base, &empty, &EngineOptions::default(), &Config::quick(1), &cancel, &mut |_| {}).is_err());
    }
}
