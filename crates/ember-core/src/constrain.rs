//! What to do when the reader's top reading is not a usable date - and a gentle nudge from neighbours.
//!
//! [`stampnet::decode`] takes the reader's most likely texts and returns the first that is a real date inside
//! the year range. That has three weaknesses, all seen on real scans:
//!
//! * **A tail guess is reported as a date.** When the top text is not usable (a year outside the range, a
//!   month 13, a stray character) the first usable text *further down the list* was returned however unlikely
//!   it was - a date with a probability of 0.04% looked like any other reading. Nothing said "the reader does
//!   not know".
//! * **The better reading may not be in the list.** The list is only the 16 most likely texts; the reading
//!   that fits the year range (`'03` when the reader leaned to `'08` and you said the photos are from
//!   1999-2005) can have been pruned.
//! * **Nothing says why.** An out-of-range year just vanished.
//!
//! So when the top text is *not* a usable date (or when neighbours' dates are given), [`decide`] scores a
//! wider set of candidate texts with the reader's own probabilities - the CTC forward algorithm
//! ([`ctc_log_prob`]) gives the exact probability the reader assigns to any text - and then:
//!
//! 1. **Candidates**: the reader's own texts; texts one character away from its top text (a digit changed,
//!    dropped or added - only when the top text *looks like* a date); the year re-spelled as each year in the
//!    range; and the neighbours' texts.
//! 2. **Only usable dates count** (three groups, a real date, a year in range).
//! 3. **It must be likely enough**: a date that is not the reader's own top text needs a probability of at
//!    least 4% and a tenth of the top text's. Otherwise the answer is *no date*, and [`Why`] says what the
//!    reader saw and, when it was a date outside the range, which one.
//! 4. **It never skips review**: a corrected reading is capped at a confidence of 0.29, below the lowest value
//!    the "sure enough to skip review" setting allows (30%), so however that setting is chosen it waits for you.
//!
//! Neighbours. A roll is mostly shot on a few days, so a reading that equals a neighbour's date is more likely
//! than one that does not. Each neighbour multiplies its date's weight by 4 (at most 3 neighbours count), but
//! only when the reader has *some* evidence for it (a probability of 2% or more), and never over a reading the
//! reader itself is at least 50% sure of. A prior that big could not overturn a clear picture, only settle
//! the cases the reader could not. The result is capped at 0.85 and the app never accepts it without a check.
//!
//! With no neighbours and a usable top text, [`decide`] returns exactly what [`stampnet::decode`] does.

use crate::date_parse;
use crate::model::EngineOptions;
use crate::stampnet::{self, NetRead, ALPHABET, CLASSES};
use chrono::NaiveDate;
use std::cmp::Ordering;
use std::collections::{HashMap, HashSet};

/// A date that is not the reader's own top text must have at least this probability...
const TAU: f64 = 0.04;
/// ...and at least this share of the top text's probability.
const REL_TO_TOP: f64 = 0.10;
/// A corrected reading never claims more than this - under the lowest "sure enough to skip review" setting.
const CONSTRAINED_CAP: f32 = 0.29;
/// A neighbour's date needs at least this much evidence in the picture itself.
const HINT_MIN_P: f64 = 0.02;
/// A reading helped by neighbours never claims more than this.
const HINT_CAP: f32 = 0.85;
/// Weight of a date that a neighbour has (per neighbour, up to 3).
const HINT_PRIOR: f64 = 4.0;
/// A reading the reader is at least this sure of is not overturned by neighbours.
const HINT_OVERRIDE_MAX: f64 = 0.5;
/// Most candidate texts scored for one crop.
const MAX_CANDIDATES: usize = 400;

/// Why there is no date.
#[derive(Debug, Clone, PartialEq)]
pub struct Why {
    /// What the reader thought it saw.
    pub top_text: String,
    /// How likely it thought so (0-1).
    pub top_p: f32,
    /// Set when the top text is a real date whose year is outside the year range.
    pub out_of_range: Option<NaiveDate>,
    /// The most plausible usable reading that was still too unlikely, and its probability.
    pub closest: Option<(String, f32)>,
}

/// How a reading came about.
#[derive(Debug, Clone, PartialEq)]
pub enum Outcome {
    /// The reader's own top reading (or, with no neighbours, exactly what `stampnet::decode` gives).
    Normal,
    /// A neighbour's date settled it (or raised its confidence).
    Hinted,
    /// The top text was not usable; this is the closest usable reading, with a capped confidence.
    Constrained,
    /// No usable date.
    Rejected(Why),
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

/// The log-probability the reader gives to one exact text, summed over every way of lining it up with the
/// image columns (the CTC forward algorithm). `lp` is the `T x CLASSES` log-probabilities from
/// `stampnet::log_probs`; `labels` are class numbers (1.. - class 0 is the blank). `-inf` when impossible.
pub fn ctc_log_prob(lp: &[f32], labels: &[usize]) -> f64 {
    let neg = f64::NEG_INFINITY;
    let steps = lp.len() / CLASSES;
    if steps == 0 {
        return if labels.is_empty() { 0.0 } else { neg };
    }
    if labels.is_empty() {
        return (0..steps).map(|t| lp[t * CLASSES] as f64).sum();
    }
    if labels.iter().any(|&c| c == 0 || c >= CLASSES) {
        return neg;
    }
    // blank, label, blank, label, ..., blank
    let n = 2 * labels.len() + 1;
    let ext = |s: usize| if s % 2 == 0 { 0 } else { labels[s / 2] };
    let mut prev = vec![neg; n];
    let mut cur = vec![neg; n];
    prev[0] = lp[0] as f64;
    prev[1] = lp[ext(1)] as f64;
    for t in 1..steps {
        let row = &lp[t * CLASSES..(t + 1) * CLASSES];
        for s in 0..n {
            let mut a = prev[s];
            if s >= 1 {
                a = lse(a, prev[s - 1]);
            }
            if s >= 2 && ext(s) != 0 && ext(s) != ext(s - 2) {
                a = lse(a, prev[s - 2]);
            }
            cur[s] = if a == neg { neg } else { a + row[ext(s)] as f64 };
        }
        std::mem::swap(&mut prev, &mut cur);
    }
    lse(prev[n - 1], prev[n - 2])
}

fn labels_of(text: &str) -> Option<Vec<usize>> {
    text.chars().map(|c| ALPHABET.iter().position(|&a| a as char == c).map(|i| i + 1)).collect()
}

/// The ways the reader may have written one reading: with or without the gap before the year's apostrophe
/// (`8 8 '03` / `8 8'03`), and with or without a space at either end. They are the same reading, so their
/// probabilities add up (this is what `stampnet::beam_search` does when it merges beams).
fn spellings(text: &str) -> Vec<String> {
    let mut bases = vec![text.to_string()];
    let nogap = text.replace(" '", "'");
    if nogap != text {
        bases.push(nogap);
    }
    let mut out = Vec::with_capacity(bases.len() * 4);
    for b in &bases {
        out.push(b.clone());
        out.push(format!(" {b}"));
        out.push(format!("{b} "));
        out.push(format!(" {b} "));
    }
    out
}

/// The probability (0-1) the reader gives to this reading, over all its spellings.
pub fn text_prob(lp: &[f32], text: &str) -> f64 {
    let mut total = 0.0;
    for s in spellings(text) {
        if let Some(labels) = labels_of(&s) {
            let l = ctc_log_prob(lp, &labels);
            if l > f64::NEG_INFINITY {
                total += l.exp();
            }
        }
    }
    total
}

/// Three groups of digits, one of which may start with the year's apostrophe. (Not necessarily a real date.)
fn is_well_formed(text: &str) -> bool {
    let g: Vec<&str> = text.split_whitespace().collect();
    if g.len() != 3 {
        return false;
    }
    let mut apostrophes = 0;
    for gr in &g {
        for (i, c) in gr.chars().enumerate() {
            if c == '\'' {
                if i != 0 {
                    return false;
                }
                apostrophes += 1;
            } else if !c.is_ascii_digit() {
                return false;
            }
        }
        if gr.trim_start_matches('\'').is_empty() {
            return false;
        }
    }
    apostrophes <= 1
}

fn put(out: &mut HashSet<String>, g: &[String], gi: usize, pre: &str, digits: &str) {
    let mut gs = g.to_vec();
    gs[gi] = format!("{pre}{digits}");
    out.insert(gs.join(" "));
}

/// Texts one character away from `text` (a digit changed, dropped, or added to a short group) and `text`
/// with its year re-spelled as each year in the range. Not all are dates; the caller keeps the usable ones.
fn edits(text: &str, opts: &EngineOptions) -> Vec<String> {
    let g: Vec<String> = text.split_whitespace().map(|s| s.to_string()).collect();
    let mut out: HashSet<String> = HashSet::new();
    for gi in 0..g.len() {
        let pre = if g[gi].starts_with('\'') { "'" } else { "" };
        let dig: Vec<char> = g[gi].trim_start_matches('\'').chars().collect();
        for ci in 0..dig.len() {
            for d in '0'..='9' {
                if d != dig[ci] {
                    let mut n = dig.clone();
                    n[ci] = d;
                    put(&mut out, &g, gi, pre, &n.iter().collect::<String>());
                }
            }
        }
        if dig.len() >= 2 {
            for ci in 0..dig.len() {
                let mut n = dig.clone();
                n.remove(ci);
                put(&mut out, &g, gi, pre, &n.iter().collect::<String>());
            }
        }
        if dig.len() < 2 {
            for ci in 0..=dig.len() {
                for d in '0'..='9' {
                    let mut n = dig.clone();
                    n.insert(ci, d);
                    put(&mut out, &g, gi, pre, &n.iter().collect::<String>());
                }
            }
        }
    }
    if let Some(yp) = g.iter().position(|x| x.starts_with('\'')) {
        let mut years: Vec<i32> = (opts.min_year..=opts.max_year).map(|y| y.rem_euclid(100)).collect();
        years.sort_unstable();
        years.dedup();
        for yy in years {
            put(&mut out, &g, yp, "'", &format!("{yy:02}"));
        }
    }
    out.remove(text);
    let mut v: Vec<String> = out.into_iter().collect();
    v.sort();
    v
}

struct Hint {
    date: NaiveDate,
    count: usize,
}

/// The neighbours' texts that are usable dates, with how many neighbours gave each.
fn hint_table(opts: &EngineOptions) -> HashMap<String, Hint> {
    let mut tab: HashMap<String, Hint> = HashMap::new();
    for h in &opts.date_hints {
        let t = stampnet::tidy(h);
        if t.split_whitespace().count() != 3 {
            continue;
        }
        let Some(first) = date_parse::parse(&t, opts).into_iter().next() else { continue };
        tab.entry(t).and_modify(|e| e.count += 1).or_insert(Hint { date: first.date, count: 1 });
    }
    tab
}

struct Agg {
    mass: f64,
    best: String,
    best_p: f64,
}

/// Choose the reading for one crop. `lp` is the reader's `T x CLASSES` log-probabilities and `beams` its most
/// likely texts (`stampnet::beam_search`). See the module documentation.
pub fn decide(lp: &[f32], beams: &[(String, f64)], opts: &EngineOptions) -> (NetRead, Outcome) {
    let base = stampnet::decode(beams, opts);
    let (top_text, top_p) = match beams.first() {
        Some((t, l)) => (t.clone(), l.exp()),
        None => (String::new(), 0.0),
    };
    let top_date: Option<NaiveDate> = if top_text.split_whitespace().count() == 3 {
        date_parse::parse(&top_text, opts).into_iter().next().map(|c| c.date)
    } else {
        None
    };
    let top_valid = top_date.is_some();
    let hints = hint_table(opts);
    if hints.is_empty() && (top_valid || beams.is_empty()) {
        return (base, Outcome::Normal);
    }

    // Candidate texts.
    let mut texts: Vec<String> = Vec::new();
    {
        let mut seen: HashSet<String> = HashSet::new();
        let mut add = |t: String| {
            if texts.len() < MAX_CANDIDATES && seen.insert(t.clone()) {
                texts.push(t);
            }
        };
        for (t, _) in beams {
            add(t.clone());
        }
        let mut keys: Vec<&String> = hints.keys().collect();
        keys.sort();
        for k in keys {
            add(k.clone());
        }
        // Only when the top text looks like a date and is not a usable one (a year outside the range, a month
        // 13): that is where a different digit may be what the reader should have said. Junk is left alone.
        if !top_valid && is_well_formed(&top_text) {
            for e in edits(&top_text, opts) {
                add(e);
            }
        }
    }

    // Usable candidates, by date.
    let mut by: HashMap<NaiveDate, Agg> = HashMap::new();
    let mut sum_valid = 0.0f64;
    for t in &texts {
        if t.split_whitespace().count() != 3 {
            continue;
        }
        let Some(first) = date_parse::parse(t, opts).into_iter().next() else { continue };
        let p = text_prob(lp, t);
        sum_valid += p;
        let e = by.entry(first.date).or_insert(Agg { mass: 0.0, best: t.clone(), best_p: -1.0 });
        e.mass += p;
        if p > e.best_p {
            e.best_p = p;
            e.best = t.clone();
        }
    }
    let mut hdates: HashMap<NaiveDate, usize> = HashMap::new();
    for h in hints.values() {
        *hdates.entry(h.date).or_insert(0) += h.count;
    }
    let r_of = |d: &NaiveDate| -> f64 {
        match hdates.get(d) {
            Some(n) => HINT_PRIOR * (*n).min(3) as f64,
            None => 1.0,
        }
    };
    // Everything the candidates do not cover (garbage and unexplored readings) has a weight of 1.
    let z = by.iter().map(|(d, a)| a.mass * r_of(d)).sum::<f64>() + (1.0 - sum_valid).max(0.0);
    // A reading the reader is already fairly sure of is not overturned by neighbours: its rivals get no boost.
    let rank = |d: &NaiveDate, mass: f64| -> f64 {
        let guarded = top_valid && top_p >= HINT_OVERRIDE_MAX && Some(*d) != top_date;
        mass * if guarded { 1.0 } else { r_of(d) }
    };
    let mut order: Vec<(&NaiveDate, &Agg)> = by.iter().collect();
    order.sort_by(|x, y| {
        rank(y.0, y.1.mass)
            .partial_cmp(&rank(x.0, x.1.mass))
            .unwrap_or(Ordering::Equal)
            .then_with(|| y.1.mass.partial_cmp(&x.1.mass).unwrap_or(Ordering::Equal))
            .then_with(|| x.0.cmp(y.0))
    });

    let mut closest: Option<(String, f32)> = None;
    for (d, a) in order {
        if closest.is_none() {
            closest = Some((a.best.clone(), a.mass as f32));
        }
        let post = a.mass * r_of(d) / z;
        let is_hint = hdates.contains_key(d);
        if top_valid && Some(*d) == top_date {
            // The reader's own reading, possibly firmed up by neighbours.
            let mut conf = if hints.is_empty() { base.confidence } else { base.confidence.max(post as f32) };
            if is_hint {
                conf = conf.min(HINT_CAP);
            }
            let hinted = is_hint && (post as f32) > base.confidence;
            let read = NetRead { text: base.text.clone(), confidence: conf.clamp(0.0, 1.0), dates: base.dates.clone() };
            return (read, if hinted { Outcome::Hinted } else { Outcome::Normal });
        }
        if is_hint {
            if a.mass >= HINT_MIN_P {
                let read = NetRead {
                    text: a.best.clone(),
                    confidence: (post as f32).min(HINT_CAP).clamp(0.0, 1.0),
                    dates: date_parse::parse(&a.best, opts),
                };
                return (read, Outcome::Hinted);
            }
        } else if a.mass >= TAU.max(REL_TO_TOP * top_p) {
            let read = NetRead {
                text: a.best.clone(),
                confidence: (a.mass as f32).min(CONSTRAINED_CAP),
                dates: date_parse::parse(&a.best, opts),
            };
            return (read, Outcome::Constrained);
        }
    }

    let why = Why {
        top_text: top_text.clone(),
        top_p: top_p as f32,
        out_of_range: date_parse::out_of_range(&top_text, opts),
        closest,
    };
    (NetRead { text: top_text, confidence: 0.0, dates: Vec::new() }, Outcome::Rejected(why))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::stampnet::{beam_search, T_OUT};

    /// Log-probabilities as a reader might give them: each slot is a character position with the characters
    /// it might be (and how likely each is); two columns per slot, then a blank column, padded to the full
    /// width. Whatever a slot leaves over goes to the blank.
    fn lp_for(slots: &[Vec<(char, f32)>]) -> Vec<f32> {
        let mut frames: Vec<Vec<f32>> = Vec::new();
        for sl in slots {
            for _ in 0..2 {
                let mut row = vec![1e-4f32; CLASSES];
                let mut used = 0.0f32;
                for (ch, p) in sl {
                    let c = ALPHABET.iter().position(|&a| a as char == *ch).expect("a character the reader knows") + 1;
                    row[c] = *p;
                    used += *p;
                }
                row[0] = (1.0 - used).max(1e-4);
                frames.push(row);
            }
            let mut blank = vec![1e-4f32; CLASSES];
            blank[0] = 0.9;
            frames.push(blank);
        }
        while frames.len() < T_OUT {
            let mut blank = vec![1e-4f32; CLASSES];
            blank[0] = 0.95;
            frames.push(blank);
        }
        frames.truncate(T_OUT);
        let mut out = Vec::with_capacity(T_OUT * CLASSES);
        for row in frames {
            let s: f32 = row.iter().sum();
            out.extend(row.iter().map(|v| (v / s).ln()));
        }
        out
    }

    /// Every character of `text` read with probability `conf`.
    fn clear(text: &str, conf: f32) -> Vec<Vec<(char, f32)>> {
        text.chars().map(|c| vec![(c, conf)]).collect()
    }

    /// Like `clear`, but the character at `at` is torn between itself and `other`.
    fn torn(text: &str, at: usize, main: f32, other: char, other_p: f32) -> Vec<Vec<(char, f32)>> {
        text.chars()
            .enumerate()
            .map(|(i, c)| if i == at { vec![(c, main), (other, other_p)] } else { vec![(c, 0.97)] })
            .collect()
    }

    fn opts(min: i32, max: i32, hints: &[&str]) -> EngineOptions {
        EngineOptions { min_year: min, max_year: max, date_hints: hints.iter().map(|s| s.to_string()).collect(), ..Default::default() }
    }

    fn run(slots: &[Vec<(char, f32)>], o: &EngineOptions) -> (NetRead, Outcome) {
        let lp = lp_for(slots);
        let beams = beam_search(&lp, 16);
        decide(&lp, &beams, o)
    }

    fn date(r: &NetRead) -> Option<String> {
        r.dates.first().map(|d| d.date.to_string())
    }

    // ------------------------------------------------------------------------------ the probability

    fn collapse(path: &[usize]) -> Vec<usize> {
        let mut out = Vec::new();
        let mut last = usize::MAX;
        for &c in path {
            if c != last && c != 0 {
                out.push(c);
            }
            last = c;
        }
        out
    }

    #[test]
    fn the_forward_algorithm_equals_summing_every_alignment() {
        // 4 columns, 13 classes: 13^4 = 28561 alignments, small enough to add up one by one.
        let steps = 4usize;
        let mut seed = 12345u32;
        let mut lp = Vec::new();
        for _ in 0..steps {
            let mut row: Vec<f32> = (0..CLASSES)
                .map(|_| {
                    seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
                    ((seed >> 16) & 0xFF) as f32 / 255.0 + 0.02
                })
                .collect();
            let s: f32 = row.iter().sum();
            for v in row.iter_mut() {
                *v = (*v / s).ln();
            }
            lp.extend(row);
        }
        for labels in [vec![1usize], vec![1, 2], vec![2, 2], vec![1, 1, 2], vec![3, 1, 3], vec![12], vec![5, 12, 7]] {
            let mut want = 0.0f64;
            let mut path = vec![0usize; steps];
            loop {
                if collapse(&path) == labels {
                    want += path.iter().enumerate().map(|(t, &c)| lp[t * CLASSES + c] as f64).sum::<f64>().exp();
                }
                // next alignment
                let mut k = steps;
                while k > 0 {
                    k -= 1;
                    path[k] += 1;
                    if path[k] < CLASSES {
                        break;
                    }
                    path[k] = 0;
                    if k == 0 {
                        k = usize::MAX;
                        break;
                    }
                }
                if k == usize::MAX {
                    break;
                }
            }
            let l = ctc_log_prob(&lp, &labels);
            let got = if l > f64::NEG_INFINITY { l.exp() } else { 0.0 };
            assert!((got - want).abs() < 1e-9, "{labels:?}: forward {got} vs summed {want}");
        }
    }

    #[test]
    fn an_impossible_text_has_no_probability() {
        let lp = lp_for(&clear("7 4", 0.97));
        // 64 columns can hold this, but a class outside the alphabet cannot be labelled
        assert_eq!(ctc_log_prob(&lp, &[0]), f64::NEG_INFINITY);
        assert_eq!(ctc_log_prob(&lp, &[CLASSES]), f64::NEG_INFINITY);
        assert!(text_prob(&lp, "7 4") > 0.8);
        assert!(text_prob(&lp, "9 9") < 1e-3);
    }

    // ------------------------------------------------------------------------------ the decision

    #[test]
    fn a_usable_top_reading_is_exactly_what_decode_gives() {
        let o = opts(1999, 2005, &[]);
        let lp = lp_for(&clear("7 4 '03", 0.97));
        let beams = beam_search(&lp, 16);
        let (read, outcome) = decide(&lp, &beams, &o);
        let plain = stampnet::decode(&beams, &o);
        assert_eq!(outcome, Outcome::Normal);
        assert_eq!(read.text, plain.text);
        assert_eq!(read.confidence, plain.confidence);
        assert_eq!(date(&read).as_deref(), Some("2003-07-04"));
    }

    #[test]
    fn a_confident_year_outside_the_range_is_no_date_and_says_so() {
        let (read, outcome) = run(&clear("7 4 '77", 0.97), &opts(1999, 2005, &[]));
        assert!(read.dates.is_empty());
        assert_eq!(read.confidence, 0.0);
        match outcome {
            Outcome::Rejected(why) => {
                assert_eq!(why.top_text, "7 4 '77");
                assert!(why.top_p > 0.8);
                assert_eq!(why.out_of_range.map(|d| d.to_string()).as_deref(), Some("1977-07-04"));
            }
            other => panic!("expected no date, got {other:?}"),
        }
    }

    #[test]
    fn the_same_reading_is_fine_when_the_range_allows_it() {
        let (read, outcome) = run(&clear("7 4 '77", 0.97), &opts(1975, 2015, &[]));
        assert_eq!(outcome, Outcome::Normal);
        assert_eq!(date(&read).as_deref(), Some("1977-07-04"));
    }

    #[test]
    fn a_year_the_reader_was_torn_over_is_read_again_inside_the_range() {
        // The reader leans to '08 (outside 1999-2005) but '03 is a real possibility.
        let (read, outcome) = run(&torn("7 4 '08", 6, 0.62, '3', 0.36), &opts(1999, 2005, &[]));
        assert_eq!(outcome, Outcome::Constrained);
        assert_eq!(read.text, "7 4 '03");
        assert_eq!(date(&read).as_deref(), Some("2003-07-04"));
        // never enough to skip review, whatever the "sure enough" setting is (its lowest value is 0.30)
        assert!(read.confidence >= 0.04 && read.confidence <= 0.29, "{}", read.confidence);
    }

    #[test]
    fn a_reading_far_too_unlikely_is_not_made_up() {
        // '03 is possible but only just: it is not reported as the date.
        let (read, outcome) = run(&torn("7 4 '08", 6, 0.93, '3', 0.02), &opts(1999, 2005, &[]));
        assert!(read.dates.is_empty(), "{read:?}");
        assert!(matches!(outcome, Outcome::Rejected(_)), "{outcome:?}");
    }

    #[test]
    fn a_very_faint_stamp_is_no_date_rather_than_a_guess() {
        let (read, outcome) = run(&clear("6 11 '03", 0.30), &opts(1999, 2005, &[]));
        assert!(read.dates.is_empty(), "{read:?}");
        assert!(matches!(outcome, Outcome::Rejected(_)));
        // nothing at all in the picture
        let (read, outcome) = run(&vec![Vec::new(); 8], &opts(1999, 2005, &[]));
        assert!(read.dates.is_empty());
        assert!(matches!(outcome, Outcome::Rejected(_)));
    }

    // ------------------------------------------------------------------------------ neighbours

    #[test]
    fn neighbours_settle_a_torn_reading() {
        let slots = torn("6 17 '03", 3, 0.50, '1', 0.40);
        let (alone, _) = run(&slots, &opts(1999, 2005, &[]));
        assert_eq!(date(&alone).as_deref(), Some("2003-06-17"));
        let (read, outcome) = run(&slots, &opts(1999, 2005, &["6 11 '03", "6 11 '03"]));
        assert_eq!(outcome, Outcome::Hinted);
        assert_eq!(date(&read).as_deref(), Some("2003-06-11"));
        assert!(read.confidence >= 0.6 && read.confidence <= 0.85, "{}", read.confidence);
    }

    #[test]
    fn neighbours_do_not_overturn_a_reading_the_reader_is_sure_of() {
        let slots = torn("6 17 '03", 3, 0.88, '1', 0.09);
        let (read, outcome) = run(&slots, &opts(1999, 2005, &["6 11 '03", "6 11 '03", "6 11 '03"]));
        assert_eq!(outcome, Outcome::Normal);
        assert_eq!(date(&read).as_deref(), Some("2003-06-17"));
    }

    #[test]
    fn agreeing_neighbours_firm_up_a_faint_reading_but_never_to_certainty() {
        let faint = clear("6 11 '03", 0.55);
        let (alone, _) = run(&faint, &opts(1999, 2005, &[]));
        let (helped, outcome) = run(&faint, &opts(1999, 2005, &["6 11 '03", "6 11 '03"]));
        assert_eq!(outcome, Outcome::Hinted);
        assert_eq!(date(&helped).as_deref(), Some("2003-06-11"));
        assert!(helped.confidence > alone.confidence + 0.2, "{} -> {}", alone.confidence, helped.confidence);
        assert!(helped.confidence <= 0.85);
    }

    #[test]
    fn neighbours_cannot_conjure_a_date_the_picture_does_not_show() {
        // very faint
        let (read, _) = run(&clear("6 11 '03", 0.30), &opts(1999, 2005, &["6 11 '03", "6 11 '03"]));
        assert!(read.dates.is_empty(), "{read:?}");
        // nothing there at all
        let (read, outcome) = run(&vec![Vec::new(); 8], &opts(1999, 2005, &["6 11 '03", "6 11 '03"]));
        assert!(read.dates.is_empty());
        assert!(matches!(outcome, Outcome::Rejected(_)));
    }

    #[test]
    fn a_neighbour_with_no_support_does_not_hide_a_reading_the_picture_does_show() {
        let (read, outcome) = run(&clear("6 20 '03", 0.60), &opts(1999, 2005, &["9 9 '02", "9 9 '02", "9 9 '02"]));
        assert_eq!(date(&read).as_deref(), Some("2003-06-20"));
        assert_eq!(outcome, Outcome::Normal);
    }

    #[test]
    fn a_year_outside_the_range_is_settled_by_a_neighbour_when_the_picture_allows() {
        let (read, outcome) = run(&torn("7 4 '08", 6, 0.55, '3', 0.40), &opts(1999, 2005, &["7 4 '03", "7 4 '03"]));
        assert_eq!(outcome, Outcome::Hinted);
        assert_eq!(date(&read).as_deref(), Some("2003-07-04"));
    }

    #[test]
    fn hints_that_are_not_usable_dates_are_ignored() {
        // not three groups; a year outside the range; not a date
        let (read, outcome) = run(&clear("7 4 '03", 0.97), &opts(1999, 2005, &["7 4", "7 4 '77", "hello", ""]));
        assert_eq!(outcome, Outcome::Normal);
        assert_eq!(date(&read).as_deref(), Some("2003-07-04"));
    }

    #[test]
    fn only_a_text_that_looks_like_a_date_is_edited() {
        let o = opts(1999, 2005, &[]);
        assert!(is_well_formed("7 4 '08") && is_well_formed("'08 7 4") && is_well_formed("13 40 '03"));
        assert!(!is_well_formed("7 4") && !is_well_formed("7 4 08 1") && !is_well_formed("7 4 0'8") && !is_well_formed("7 ' 4"));
        let e = edits("7 4 '08", &o);
        assert!(e.contains(&"7 4 '03".to_string()), "the year re-spelled");
        assert!(e.contains(&"7 5 '08".to_string()), "a digit changed");
        assert!(e.contains(&"7 14 '08".to_string()), "a digit added to a short group");
        assert!(!e.contains(&"7 4 '08".to_string()), "not the text itself");
        assert!(e.len() < 150, "{}", e.len());
    }
}
