//! Neighbouring photos.
//!
//! A roll of prints is mostly shot on a few days, and the scans arrive in roll order, so the photo next to
//! one almost always has the same date or one a day or two away. Two photos whose independently read stamps
//! say the same date are a lot more likely to both be right than either alone: a misread rarely lands on
//! exactly the date its neighbour has. This module uses that, in four ways. None of them ever accepts a date
//! on its own - a date that neighbours helped stays "check" until you confirm it.
//!
//! 1. **Support** ([`annotate`]): how many neighbours (three either side) independently say the same date.
//!    Review shows it, and "confirm all that agree" works from it.
//! 2. **Settling a swap** ([`annotate`]): `6 4 '03` can be 4 June or 6 April. When the reader's own
//!    alternatives include the date that neighbours have, that one is taken.
//! 3. **Suggestions** ([`annotate`]): a photo with no readable date, between two that agree, is offered that
//!    date (as a suggestion only).
//! 4. **A better read** ([`second_pass`]): photos the reader was unsure of are read again with their
//!    confident neighbours' stamp texts as hints (`EngineOptions::date_hints`, see `ember_core::constrain`).
//!    The hints only help where the picture itself gives some evidence, and never overturn a clear reading.
//!    A photo is only changed (and marked `hinted`) when the hints actually changed its reading.
//!
//! Evidence has to be independent: what a photo offers its neighbours is what the *reader* made of its own
//! stamp, on its own - not a date that hints, a swap, a brightened copy or the AI helped choose (that would be
//! a circle). Your own confirmations count as they are. Because of that, [`annotate`] always gives the same
//! answer however often it runs. Everything here is off with the "Use neighbouring photos" setting.

use super::{decide, logger};
use crate::state::{AppState, DateSource, PhotoRecord, ReviewStatus};
use chrono::{Datelike, NaiveDate};
use rayon::prelude::*;
use std::path::Path;
use std::sync::atomic::{AtomicUsize, Ordering};
use tauri::{AppHandle, Emitter, Manager};

/// How many photos either side count as neighbours.
pub const WINDOW: usize = 3;
/// A neighbour's reading must be at least this sure to count as independent evidence.
const INDEPENDENT_MIN_CONF: f32 = 0.25;
/// Agreeing neighbours a photo needs before "confirm all that agree" takes it.
pub const MIN_SUPPORT_TO_CONFIRM: u32 = 2;
/// ...and the least its own reading may be sure of.
const CONFIRM_MIN_CONF: f32 = 0.25;

fn parse_date(s: &str) -> Option<NaiveDate> {
    NaiveDate::parse_from_str(s, "%Y-%m-%d").ok()
}

fn iso(d: NaiveDate) -> String {
    d.format("%Y-%m-%d").to_string()
}

fn best_conf(r: &PhotoRecord) -> f32 {
    r.analysis.as_ref().and_then(|a| a.best.as_ref()).map(|b| b.confidence).unwrap_or(0.0)
}

fn own_reading(r: &PhotoRecord) -> bool {
    matches!(r.source, DateSource::Stamp | DateSource::StampAi)
}

/// What a photo offers its neighbours as evidence: the date you confirmed, or the date the stamp reader
/// itself first chose from this photo's own stamp (with some confidence, and without help).
fn independent(r: &PhotoRecord) -> Option<NaiveDate> {
    match r.status {
        ReviewStatus::Confirmed => parse_date(r.date.as_deref()?),
        ReviewStatus::Ok | ReviewStatus::Check => {
            if r.hinted || r.enhanced.is_some() || !own_reading(r) || best_conf(r) < INDEPENDENT_MIN_CONF {
                return None;
            }
            // The reader's own first choice - not a date that a swap or the neighbours helped choose.
            r.analysis.as_ref().and_then(|a| a.best.as_ref()).and_then(|b| b.date.as_deref()).and_then(parse_date)
        }
        _ => None,
    }
}

/// A neighbour solid enough to lend its stamp text as a hint: confirmed by you, or read and accepted.
fn solid(r: &PhotoRecord) -> Option<NaiveDate> {
    let d = parse_date(r.date.as_deref()?)?;
    match r.status {
        ReviewStatus::Confirmed => Some(d),
        ReviewStatus::Ok if own_reading(r) && !r.hinted && !r.swapped && r.enhanced.is_none() => Some(d),
        _ => None,
    }
}

/// How this camera prints its dates, learned from a neighbour's reading.
struct Style {
    order: String,
    zero: bool,
}

fn usable_text(t: &str) -> bool {
    t.split_whitespace().count() == 3 && t.chars().all(|c| c.is_ascii_digit() || c == '\'' || c == ' ')
}

fn style_near(recs: &[PhotoRecord], lo: usize, hi: usize) -> Style {
    for r in &recs[lo..=hi] {
        if let Some(b) = r.analysis.as_ref().and_then(|a| a.best.as_ref()) {
            if b.date.is_some() {
                if let Some(o) = b.order.as_deref() {
                    let zero = b.text.split_whitespace().any(|g| g.len() == 2 && g.starts_with('0'));
                    return Style { order: o.to_ascii_uppercase(), zero };
                }
            }
        }
    }
    Style { order: "MDY".to_string(), zero: false }
}

/// A date written the way this camera writes it (`6 17 '03`, `17 6 '03`, `'03 6 17`).
fn spell(d: NaiveDate, style: &Style) -> String {
    let zero = style.zero;
    let num = |v: u32| if zero { format!("{v:02}") } else { v.to_string() };
    let y = format!("'{:02}", d.year().rem_euclid(100));
    let (m, dd) = (num(d.month()), num(d.day()));
    match style.order.as_str() {
        "YMD" => format!("{y} {m} {dd}"),
        "DMY" => format!("{dd} {m} {y}"),
        _ => format!("{m} {dd} {y}"),
    }
}

/// The stamp text a solid neighbour lends: what its reader said when that is this very date, else the date
/// spelled the way the roll spells it (a date you typed).
fn hint_text(r: &PhotoRecord, date: NaiveDate, style: &Style) -> String {
    if let Some(b) = r.analysis.as_ref().and_then(|a| a.best.as_ref()) {
        let same = b.date.as_deref().and_then(parse_date) == Some(date);
        let t = ember_core::stampnet::tidy(&b.text);
        if same && usable_text(&t) {
            return t;
        }
    }
    spell(date, style)
}

/// The stamp texts of photo `i`'s solid neighbours, one per neighbour (so a date three of them have counts
/// three times).
pub fn hints_for(i: usize, recs: &[PhotoRecord]) -> Vec<String> {
    if recs.is_empty() || i >= recs.len() {
        return Vec::new();
    }
    let lo = i.saturating_sub(WINDOW);
    let hi = (i + WINDOW).min(recs.len() - 1);
    let style = style_near(recs, lo, hi);
    let mut out = Vec::new();
    for j in lo..=hi {
        if j == i {
            continue;
        }
        if let Some(d) = solid(&recs[j]) {
            out.push(hint_text(&recs[j], d, &style));
        }
    }
    out
}

/// Did the neighbours' dates actually change what was read? True only when the new reading's date is one
/// of the hinted dates AND it differs from the photo's earlier reading (a different date, or the same date
/// read with clearly more confidence). A re-read that comes out the same as before changes nothing - the
/// photo is not marked as helped, so it keeps counting as independent evidence.
/// `old` and `new` are (date, confidence) of the best reading before and after.
fn hints_changed_reading(old: Option<(Option<String>, f32)>, new: Option<(Option<String>, f32)>, hint_dates: &[String]) -> bool {
    let Some((Some(nd), nc)) = new else { return false };
    if !hint_dates.iter().any(|h| *h == nd) {
        return false;
    }
    match old {
        Some((od, oc)) => od.as_deref() != Some(nd.as_str()) || nc > oc + 0.01,
        None => true,
    }
}

/// Work out, for every photo, how many neighbours agree with it, whether a day/month swap matches the
/// neighbours better, and whether an unread photo can be offered a date. Returns the indices that changed.
///
/// Pure and repeatable: it depends only on the readings and your confirmations, never on its own earlier
/// output, so running it again gives no change; with `enabled` false it clears everything it set (and undoes
/// a swap). Dates you confirmed, and photos you left undated, are never touched.
pub fn annotate(recs: &mut [PhotoRecord], enabled: bool) -> Vec<usize> {
    let n = recs.len();
    if n == 0 {
        return Vec::new();
    }
    let snap: Vec<Option<NaiveDate>> = recs.iter().map(|r| if enabled { independent(r) } else { None }).collect();
    let mut changed = Vec::new();
    for i in 0..n {
        let lo = i.saturating_sub(WINDOW);
        let hi = (i + WINDOW).min(n - 1);
        let count = |d: NaiveDate| -> u32 { (lo..=hi).filter(|&j| j != i && snap[j] == Some(d)).count() as u32 };

        let r = &recs[i];
        let mut date = r.date.clone();
        let mut swapped = false;
        let mut suggested: Option<String> = None;
        let current = r.date.as_deref().and_then(parse_date);
        let mut support = current.map(|d| count(d)).unwrap_or(0);

        // A day/month swap: only for a date the stamp reader alone gave and nobody has confirmed.
        let swappable = r.status == ReviewStatus::Check && r.source == DateSource::Stamp;
        if swappable {
            if let Some(b) = r.analysis.as_ref().and_then(|a| a.best.as_ref()) {
                if let Some(primary) = b.date.as_deref().and_then(parse_date) {
                    let mut cands = vec![primary];
                    for a in &b.alternatives {
                        if let Some(d) = parse_date(a) {
                            if !cands.contains(&d) {
                                cands.push(d);
                            }
                        }
                    }
                    let mut chosen = primary;
                    let mut best_n = count(primary);
                    for &c in cands.iter().skip(1) {
                        let k = count(c);
                        if k > best_n {
                            best_n = k;
                            chosen = c;
                        }
                    }
                    date = Some(iso(chosen));
                    swapped = chosen != primary;
                    support = best_n;
                }
            }
        }

        // An unread photo between two that agree.
        let open = r.date.is_none() && matches!(r.status, ReviewStatus::Check | ReviewStatus::NoStamp);
        if enabled && open {
            let left = (lo..i).rev().find_map(|j| snap[j]);
            let right = ((i + 1)..=hi).find_map(|j| snap[j]);
            if let (Some(a), Some(b)) = (left, right) {
                if a == b {
                    suggested = Some(iso(a));
                }
            }
        }

        let r = &mut recs[i];
        let mut dirty = false;
        if r.support != support {
            r.support = support;
            dirty = true;
        }
        if r.suggested != suggested {
            r.suggested = suggested;
            dirty = true;
        }
        if r.swapped != swapped {
            r.swapped = swapped;
            dirty = true;
        }
        if r.date != date {
            r.date = date;
            dirty = true;
        }
        if dirty {
            changed.push(i);
        }
    }
    changed
}

/// "Confirm all that agree" takes a photo when its own stamp reading was fairly sure, two or more neighbours
/// agree, and nothing but its own reading and those neighbours is behind the date (no hints, no brightened
/// copy, no AI-only date).
pub fn eligible_to_confirm(r: &PhotoRecord) -> bool {
    r.status == ReviewStatus::Check
        && r.date.is_some()
        && r.support >= MIN_SUPPORT_TO_CONFIRM
        && own_reading(r)
        && r.enhanced.is_none()
        && !r.hinted
        && best_conf(r) >= CONFIRM_MIN_CONF
}

/// Annotate every photo now and send the ones that changed to the window.
pub fn annotate_now(app: &AppHandle) {
    let state = app.state::<AppState>();
    let enabled = state.settings().neighbors;
    let changed: Vec<PhotoRecord> = {
        let Ok(mut recs) = state.records.lock() else { return };
        let idx = annotate(recs.as_mut_slice(), enabled);
        idx.into_iter().filter_map(|i| recs.get(i).cloned()).collect()
    };
    for r in &changed {
        let _ = app.emit("scan-item", r);
    }
}

/// [`annotate_now`] after something you did - but not while a folder is being read (the list is still filling).
pub fn refresh(app: &AppHandle) {
    if app.state::<AppState>().scanning.load(Ordering::SeqCst) {
        return;
    }
    annotate_now(app);
}

/// Read the photos the reader was unsure of again, with their solid neighbours' stamp texts as hints. A photo
/// is only changed when the hints actually changed its reading; it is then marked `hinted` and stays "check".
/// Returns how many photos were changed.
pub fn second_pass(app: &AppHandle) -> usize {
    let state = app.state::<AppState>();
    let settings = state.settings();
    if !settings.neighbors {
        return 0;
    }
    let snapshot: Vec<PhotoRecord> = match state.records.lock() {
        Ok(r) => r.clone(),
        Err(_) => return 0,
    };
    let jobs: Vec<(usize, Vec<String>)> = (0..snapshot.len())
        .filter_map(|i| {
            let r = &snapshot[i];
            let open = matches!(r.status, ReviewStatus::Check | ReviewStatus::NoStamp);
            if !open || r.hinted || r.error.is_some() {
                return None;
            }
            let hints = hints_for(i, &snapshot);
            if hints.is_empty() {
                None
            } else {
                Some((i, hints))
            }
        })
        .collect();
    if jobs.is_empty() {
        return 0;
    }
    logger::write(1, &format!("neighbours: reading {} uncertain photo(s) again with their neighbours' dates", jobs.len()));
    let improved = AtomicUsize::new(0);
    let work = |job: &(usize, Vec<String>)| {
        let id = job.0;
        let hints = &job.1;
        if state.cancel.load(Ordering::SeqCst) {
            return;
        }
        let path = snapshot[id].path.clone();
        let old_best = snapshot[id].analysis.as_ref().and_then(|a| a.best.as_ref()).map(|b| (b.date.clone(), b.confidence));
        let Ok(img) = ember_core::load_rgb(Path::new(&path)) else { return };
        let mut opts = settings.engine.clone();
        opts.date_hints = hints.clone();
        let (analysis, enhanced) = ember_core::analyze_image_ex(&img, &opts);
        let notes = ember_core::diag::take();
        if logger::enabled(1) && !notes.is_empty() {
            logger::write(1, &format!("photo #{id} read again with its neighbours' dates:\n{}", notes.join("\n")));
        }
        // The dates the neighbours gave, as the reader would understand their texts.
        let hint_dates: Vec<String> = hints
            .iter()
            .filter_map(|h| ember_core::date_parse::parse(&ember_core::stampnet::tidy(h), &opts).into_iter().next())
            .map(|c| iso(c.date))
            .collect();
        let new_best = analysis.best.as_ref().map(|b| (b.date.clone(), b.confidence));
        if !hints_changed_reading(old_best, new_best, &hint_dates) {
            return;
        }
        let updated = state.update_record(id, |r| {
            if r.path != path || matches!(r.status, ReviewStatus::Confirmed | ReviewStatus::Skipped) {
                return;
            }
            r.analysis = Some(analysis);
            r.enhanced = enhanced;
            r.hinted = true;
            r.status = ReviewStatus::Pending;
            decide::apply(r, &settings);
        });
        if let Ok(rec) = updated {
            if rec.hinted {
                improved.fetch_add(1, Ordering::SeqCst);
                let _ = app.emit("scan-item", &rec);
            }
        }
    };
    // One photo that makes the engine panic must not take the rest (or the scan that called this) with it.
    let guarded = |job: &(usize, Vec<String>)| {
        if std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| work(job))).is_err() {
            logger::write(1, &format!("photo #{}: reading it again with its neighbours failed unexpectedly; skipped", job.0));
        }
    };
    let threads = std::thread::available_parallelism().map(|n| n.get().saturating_sub(1).max(1)).unwrap_or(2);
    match rayon::ThreadPoolBuilder::new().num_threads(threads).build() {
        Ok(p) => p.install(|| jobs.par_iter().for_each(|j| guarded(j))),
        Err(_) => jobs.iter().for_each(|j| guarded(j)),
    }
    improved.load(Ordering::SeqCst)
}

/// After a folder has been read: the second pass, then the annotations.
pub fn after_scan(app: &AppHandle) {
    let state = app.state::<AppState>();
    if state.settings().neighbors {
        let n = second_pass(app);
        logger::write(1, &format!("neighbours: {n} photo(s) improved by their neighbours' dates"));
    }
    annotate_now(app);
}

#[cfg(test)]
mod tests {
    use super::*;
    use ember_core::{Analysis, Reading, Rect, Status};
    use std::path::PathBuf;

    fn reading(date: Option<&str>, conf: f32, alts: &[&str], text: &str, order: &str) -> Reading {
        serde_json::from_value(serde_json::json!({
            "text": text, "date": date, "order": order, "alternatives": alts, "confidence": conf, "strength": 0.5,
            "corner": "bottom-right", "stamp": { "x": 10, "y": 20, "w": 90, "h": 14 }, "rotation": 0
        }))
        .expect("a Reading")
    }

    fn photo_with(id: usize, date: Option<&str>, status: ReviewStatus, conf: f32, alts: &[&str], text: &str) -> PhotoRecord {
        let mut r = PhotoRecord::new(id, PathBuf::from(format!("p{id}.jpg")));
        r.status = status;
        r.date = date.map(String::from);
        r.source = if date.is_some() { DateSource::Stamp } else { DateSource::None };
        let best = date.map(|d| reading(Some(d), conf, alts, text, "MDY"));
        r.analysis = Some(Analysis {
            width: 600,
            height: 400,
            print_rect: Rect::new(0, 0, 600, 400),
            windows: Vec::new(),
            candidates: best.iter().cloned().collect(),
            best,
            status: Status::Ok,
            elapsed_ms: 0,
        });
        r
    }

    fn photo(id: usize, date: Option<&str>, status: ReviewStatus, conf: f32) -> PhotoRecord {
        photo_with(id, date, status, conf, &[], "6 17 '03")
    }

    const A: &str = "2003-06-17";
    const B: &str = "2003-06-18";
    const JULY4: &str = "2003-07-04";
    const APR7: &str = "2003-04-07";

    #[test]
    fn support_counts_agreeing_independent_neighbours() {
        let mut recs = vec![
            photo(0, Some(A), ReviewStatus::Ok, 0.9),
            photo(1, Some(A), ReviewStatus::Ok, 0.9),
            photo(2, Some(A), ReviewStatus::Ok, 0.9),
            photo(3, Some(B), ReviewStatus::Ok, 0.9),
            photo(4, Some(A), ReviewStatus::Check, 0.5),
        ];
        annotate(&mut recs, true);
        let s: Vec<u32> = recs.iter().map(|r| r.support).collect();
        // a window of three either side; photo 3 has a different date and nobody agrees with it
        assert_eq!(s, vec![2, 3, 3, 0, 2], "{s:?}");
    }

    #[test]
    fn a_neighbour_that_was_helped_is_no_evidence() {
        let mut recs = vec![photo(0, Some(A), ReviewStatus::Ok, 0.9), photo(1, Some(A), ReviewStatus::Check, 0.5)];
        recs[0].hinted = true;
        annotate(&mut recs, true);
        assert_eq!(recs[1].support, 0);
        recs[0].hinted = false;
        recs[0].enhanced = Some("red".into());
        annotate(&mut recs, true);
        assert_eq!(recs[1].support, 0);
        // ...but a date you confirmed is, however it came about
        recs[0].enhanced = None;
        recs[0].hinted = true;
        recs[0].status = ReviewStatus::Confirmed;
        annotate(&mut recs, true);
        assert_eq!(recs[1].support, 1);
    }

    #[test]
    fn a_neighbour_the_reader_barely_saw_is_no_evidence() {
        let mut recs = vec![photo(0, Some(A), ReviewStatus::Check, 0.1), photo(1, Some(A), ReviewStatus::Check, 0.5)];
        annotate(&mut recs, true);
        assert_eq!(recs[1].support, 0);
    }

    #[test]
    fn a_day_month_swap_is_settled_by_the_neighbours() {
        // The reader's first choice is 7 April; its alternative, 4 July, is the date both neighbours have.
        let mut recs = vec![
            photo(0, Some(JULY4), ReviewStatus::Ok, 0.9),
            photo_with(1, Some(APR7), ReviewStatus::Check, 0.4, &[JULY4], "7 4 '03"),
            photo(2, Some(JULY4), ReviewStatus::Ok, 0.9),
        ];
        let changed = annotate(&mut recs, true);
        assert!(changed.contains(&1));
        assert_eq!(recs[1].date.as_deref(), Some(JULY4));
        assert!(recs[1].swapped);
        assert_eq!(recs[1].support, 2);
        assert_eq!(recs[1].status, ReviewStatus::Check, "a swap never accepts anything");
    }

    #[test]
    fn without_neighbours_to_go_by_the_readers_first_choice_stays() {
        let mut recs = vec![
            photo(0, Some("2003-01-01"), ReviewStatus::Ok, 0.9),
            photo_with(1, Some(APR7), ReviewStatus::Check, 0.4, &[JULY4], "7 4 '03"),
        ];
        annotate(&mut recs, true);
        assert_eq!(recs[1].date.as_deref(), Some(APR7));
        assert!(!recs[1].swapped);
    }

    #[test]
    fn an_unread_photo_between_two_that_agree_is_offered_their_date() {
        let mut recs = vec![
            photo(0, Some(A), ReviewStatus::Ok, 0.9),
            photo(1, None, ReviewStatus::NoStamp, 0.0),
            photo(2, Some(A), ReviewStatus::Ok, 0.9),
        ];
        annotate(&mut recs, true);
        assert_eq!(recs[1].suggested.as_deref(), Some(A));
        assert!(recs[1].date.is_none(), "only a suggestion - the date itself is not set");
    }

    #[test]
    fn no_suggestion_when_the_neighbours_disagree_or_only_one_side_is_known() {
        let mut recs = vec![
            photo(0, Some(A), ReviewStatus::Ok, 0.9),
            photo(1, None, ReviewStatus::NoStamp, 0.0),
            photo(2, Some(B), ReviewStatus::Ok, 0.9),
        ];
        annotate(&mut recs, true);
        assert!(recs[1].suggested.is_none());
        let mut recs = vec![photo(0, Some(A), ReviewStatus::Ok, 0.9), photo(1, None, ReviewStatus::NoStamp, 0.0)];
        annotate(&mut recs, true);
        assert!(recs[1].suggested.is_none());
        // a photo you left undated on purpose is never offered one
        let mut recs = vec![
            photo(0, Some(A), ReviewStatus::Ok, 0.9),
            photo(1, None, ReviewStatus::Skipped, 0.0),
            photo(2, Some(A), ReviewStatus::Ok, 0.9),
        ];
        annotate(&mut recs, true);
        assert!(recs[1].suggested.is_none());
    }

    #[test]
    fn your_decisions_are_never_touched() {
        let mut recs = vec![
            photo(0, Some(A), ReviewStatus::Ok, 0.9),
            photo_with(1, Some(B), ReviewStatus::Confirmed, 0.9, &[A], "6 18 '03"),
            photo(2, Some(A), ReviewStatus::Ok, 0.9),
        ];
        annotate(&mut recs, true);
        assert_eq!(recs[1].date.as_deref(), Some(B));
        assert!(!recs[1].swapped);
        assert_eq!(recs[1].status, ReviewStatus::Confirmed);
    }

    #[test]
    fn switching_it_off_clears_everything_and_undoes_a_swap() {
        let mut recs = vec![
            photo(0, Some(JULY4), ReviewStatus::Ok, 0.9),
            photo_with(1, Some(APR7), ReviewStatus::Check, 0.4, &[JULY4], "7 4 '03"),
            photo(2, Some(JULY4), ReviewStatus::Ok, 0.9),
            photo(3, None, ReviewStatus::NoStamp, 0.0),
            photo(4, Some(JULY4), ReviewStatus::Ok, 0.9),
        ];
        annotate(&mut recs, true);
        assert!(recs[1].swapped && recs[1].support > 0, "swapped to match the neighbours");
        assert!(recs[3].suggested.is_some(), "between two that agree");
        annotate(&mut recs, false);
        assert_eq!(recs[1].date.as_deref(), Some(APR7));
        assert!(!recs[1].swapped);
        assert!(recs.iter().all(|r| r.support == 0 && r.suggested.is_none()));
    }

    #[test]
    fn annotating_twice_changes_nothing_the_second_time() {
        let mut recs = vec![
            photo(0, Some(JULY4), ReviewStatus::Ok, 0.9),
            photo_with(1, Some(APR7), ReviewStatus::Check, 0.4, &[JULY4], "7 4 '03"),
            photo(2, None, ReviewStatus::NoStamp, 0.0),
            photo(3, Some(JULY4), ReviewStatus::Ok, 0.9),
            photo(4, Some(A), ReviewStatus::Check, 0.5),
            photo(5, None, ReviewStatus::NoStamp, 0.0),
            photo(6, Some(A), ReviewStatus::Ok, 0.9),
        ];
        assert!(!annotate(&mut recs, true).is_empty());
        assert!(annotate(&mut recs, true).is_empty());
        assert!(annotate(&mut [], true).is_empty());
    }

    #[test]
    fn hints_come_from_solid_neighbours_only() {
        // you typed a different date than the reader saw: its reading is not this date, so it is spelled out
        let mut typed = photo_with(3, Some(A), ReviewStatus::Confirmed, 0.9, &[], "9 9 '99");
        typed.date = Some(B.to_string());
        let mut recs = vec![
            photo(0, Some(A), ReviewStatus::Ok, 0.9),
            photo(1, Some(B), ReviewStatus::Check, 0.5), // read but not accepted: not solid
            photo(2, None, ReviewStatus::NoStamp, 0.0),  // the photo being read
            typed,
            photo(4, Some(A), ReviewStatus::Ok, 0.9),
        ];
        let h = hints_for(2, &recs);
        assert_eq!(h, vec!["6 17 '03".to_string(), "6 18 '03".to_string(), "6 17 '03".to_string()], "{h:?}");
        // a helped neighbour lends nothing
        recs[0].hinted = true;
        assert_eq!(hints_for(2, &recs).len(), 2);
        // out of range / empty
        assert!(hints_for(9, &recs).is_empty());
        assert!(hints_for(0, &[]).is_empty());
    }

    #[test]
    fn a_typed_date_is_spelled_the_way_the_roll_spells_it() {
        let d = NaiveDate::from_ymd_opt(2003, 6, 7).unwrap();
        assert_eq!(spell(d, &Style { order: "MDY".into(), zero: false }), "6 7 '03");
        assert_eq!(spell(d, &Style { order: "MDY".into(), zero: true }), "06 07 '03");
        assert_eq!(spell(d, &Style { order: "DMY".into(), zero: false }), "7 6 '03");
        assert_eq!(spell(d, &Style { order: "YMD".into(), zero: false }), "'03 6 7");
        // learned from a neighbour that pads with zeros
        let recs = vec![photo_with(0, Some(A), ReviewStatus::Ok, 0.9, &[], "06 17 '03"), photo(1, None, ReviewStatus::NoStamp, 0.0)];
        let s = style_near(&recs, 0, 1);
        assert!(s.zero && s.order == "MDY");
    }

    #[test]
    fn confirm_all_that_agree_is_strict() {
        let mut r = photo(0, Some(A), ReviewStatus::Check, 0.5);
        r.support = 2;
        assert!(eligible_to_confirm(&r));
        let mut no = r.clone();
        no.support = 1;
        assert!(!eligible_to_confirm(&no));
        let mut no = r.clone();
        no.hinted = true;
        assert!(!eligible_to_confirm(&no));
        let mut no = r.clone();
        no.enhanced = Some("red".into());
        assert!(!eligible_to_confirm(&no));
        let mut no = r.clone();
        no.source = DateSource::Ai;
        assert!(!eligible_to_confirm(&no));
        let mut no = photo(0, Some(A), ReviewStatus::Check, 0.1);
        no.support = 3;
        assert!(!eligible_to_confirm(&no));
        let mut no = r.clone();
        no.status = ReviewStatus::Ok;
        assert!(!eligible_to_confirm(&no));
    }

    fn d(s: &str, c: f32) -> Option<(Option<String>, f32)> {
        Some((Some(s.to_string()), c))
    }

    #[test]
    fn neighbours_only_count_when_they_actually_changed_the_reading() {
        let hints = vec![A.to_string()];
        // nothing read before, now the hinted date: they produced it
        assert!(hints_changed_reading(None, d(A, 0.5), &hints));
        assert!(hints_changed_reading(Some((None, 0.0)), d(A, 0.5), &hints));
        // a different date than before, and the hinted one
        assert!(hints_changed_reading(d(B, 0.3), d(A, 0.5), &hints));
        // the same date with clearly more confidence: they firmed it up
        assert!(hints_changed_reading(d(A, 0.30), d(A, 0.70), &hints));
        // the same reading as before: they changed nothing, so the photo stays independent evidence
        assert!(!hints_changed_reading(d(A, 0.40), d(A, 0.40), &hints));
        assert!(!hints_changed_reading(d(A, 0.40), d(A, 0.405), &hints));
        // a date the neighbours did not have, or no date at all
        assert!(!hints_changed_reading(d(A, 0.3), d(B, 0.9), &hints));
        assert!(!hints_changed_reading(d(A, 0.3), Some((None, 0.0)), &hints));
        assert!(!hints_changed_reading(d(A, 0.3), None, &hints));
    }
}
