//! A plain-language trace of what the engine did with one photo, for the app's log.
//!
//! Off by default and free while off: a note is a closure that only runs when the level asks for it.
//! Notes are kept per thread (scans run on several threads at once), so the app calls [`begin`] before
//! it analyses a photo and [`take`] straight after, on the same thread, and writes the lines to its log.
//! The level is one setting for the whole process ([`set_level`]).
//!
//! One thing is kept whatever the level: the engine's reason a photo is "check" ([`set_verdict`] /
//! [`take_verdict`]), so Review can show it without the log being on.

use crate::model::{EngineOptions, Rect};
use std::cell::RefCell;
use std::sync::atomic::{AtomicU8, Ordering};

/// Nothing is recorded.
pub const OFF: u8 = 0;
/// One short block per photo: what was found where, and why it ended as it did.
pub const BASIC: u8 = 1;
/// Everything: every cut a spot is read in, and the finder's boxes (which runs the finder one extra time).
pub const DETAIL: u8 = 2;

static LEVEL: AtomicU8 = AtomicU8::new(OFF);

thread_local! {
    static NOTES: RefCell<Vec<String>> = RefCell::new(Vec::new());
    /// (the reason, which reading it is about - see [`reading_key`]).
    static VERDICT: RefCell<Option<(String, String)>> = RefCell::new(None);
}

/// Set how much is recorded (0 off, 1 basic, 2 detailed).
pub fn set_level(level: u8) {
    LEVEL.store(level.min(DETAIL), Ordering::Relaxed);
}

pub fn level() -> u8 {
    LEVEL.load(Ordering::Relaxed)
}

/// True when notes of level `at` are being recorded.
pub fn enabled(at: u8) -> bool {
    at > OFF && level() >= at
}

/// Start a photo: forget this thread's earlier notes and reason.
pub fn begin() {
    NOTES.with(|n| n.borrow_mut().clear());
    VERDICT.with(|v| *v.borrow_mut() = None);
}

/// Record a note, building its text only if the level wants it.
pub fn note<F: FnOnce() -> String>(at: u8, text: F) {
    if enabled(at) {
        let line = text();
        NOTES.with(|n| n.borrow_mut().push(line));
    }
}

/// This thread's notes since [`begin`], oldest first. They are cleared.
pub fn take() -> Vec<String> {
    NOTES.with(|n| std::mem::take(&mut *n.borrow_mut()))
}

/// Say why the photo just analysed is "check" (`None` when it is not), and which reading the reason is about
/// (see [`reading_key`]). Kept whatever the log level is. The plain search sets it; a later step that swaps in a
/// different best reading (a remembered spot, the second-chance search) does not, so the app compares the key with
/// the reading it ends up with before it trusts the reason.
pub fn set_verdict(v: Option<(String, String)>) {
    VERDICT.with(|c| *c.borrow_mut() = v);
}

/// This thread's reason since [`begin`]; it is cleared.
pub fn take_verdict() -> Option<(String, String)> {
    VERDICT.with(|c| c.borrow_mut().take())
}

/// A short text that tells one reading from another: what it says and where the box is.
pub fn reading_key(text: &str, stamp: Rect) -> String {
    format!("{text}|{}", rect_text(stamp))
}

/// `(x, y) WxH`.
pub fn rect_text(r: Rect) -> String {
    format!("({}, {}) {}x{}", r.x, r.y, r.w, r.h)
}

/// The settings that change what the engine does, on one line.
pub fn options_text(o: &EngineOptions) -> String {
    format!(
        "corner windows {:.0}% along x {:.0}% deep, digit size {:.1}%, years {}-{}, date order {:?}, sure-enough {:.0}%, 4x6 layout {}, spots {} (mode {:?}, effort {:?}), brightened read {:?}",
        o.window_length * 100.0,
        o.window_depth * 100.0,
        o.digit_height * 100.0,
        o.min_year,
        o.max_year,
        o.date_order,
        o.accept_confidence * 100.0,
        if o.print_layout { "on" } else { "off" },
        o.spots.len(),
        o.spot_mode,
        o.spot_effort,
        o.enhance
    )
}

/// Days since 1970-01-01 -> (year, month, day), proleptic Gregorian (Howard Hinnant's algorithm).
fn civil_from_days(days: i64) -> (i64, u32, u32) {
    let z = days + 719_468;
    let era = (if z >= 0 { z } else { z - 146_096 }) / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = (if mp < 10 { mp + 3 } else { mp - 9 }) as u32;
    (if m <= 2 { y + 1 } else { y }, m, d)
}

/// Milliseconds since the Unix epoch as `YYYY-MM-DD HH:MM:SS.mmm` (UTC).
pub fn utc_stamp(unix_ms: u64) -> String {
    let ms = unix_ms % 1000;
    let secs = unix_ms / 1000;
    let (days, rem) = ((secs / 86_400) as i64, secs % 86_400);
    let (y, m, d) = civil_from_days(days);
    format!("{y:04}-{m:02}-{d:02} {:02}:{:02}:{:02}.{ms:03}", rem / 3600, rem % 3600 / 60, rem % 60)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn utc_stamp_is_right_on_known_dates() {
        assert_eq!(utc_stamp(0), "1970-01-01 00:00:00.000");
        assert_eq!(utc_stamp(951_825_600_000), "2000-02-29 12:00:00.000");
        assert_eq!(utc_stamp(1_797_306_252_345), "2026-12-15 03:44:12.345");
    }

    #[test]
    fn rect_text_reads_plainly() {
        assert_eq!(rect_text(Rect::new(5, 6, 70, 8)), "(5, 6) 70x8");
    }

    #[test]
    fn the_settings_line_says_whether_the_brightened_read_is_on() {
        let mut o = EngineOptions::default();
        assert!(options_text(&o).ends_with("brightened read Off"));
        o.enhance = crate::model::EnhanceMode::Fallback;
        assert!(options_text(&o).ends_with("brightened read Fallback"));
    }

    #[test]
    fn notes_cost_nothing_when_off_and_stay_on_their_own_thread() {
        set_level(OFF);
        begin();
        note(BASIC, || panic!("a note must not be built while logging is off"));
        assert!(take().is_empty());

        set_level(BASIC);
        begin();
        note(BASIC, || "basic".to_string());
        note(DETAIL, || panic!("detail notes are not wanted at the basic level"));
        let other = std::thread::spawn(|| {
            begin();
            note(BASIC, || "other thread".to_string());
            take()
        })
        .join()
        .unwrap();
        assert_eq!(other, vec!["other thread".to_string()]);
        assert_eq!(take(), vec!["basic".to_string()]);
        set_level(OFF);
    }

    /// The reason is kept whatever the log level is, so this test must NOT touch the level: it is one global setting, and the
    /// test above sets it and relies on it while tests run side by side (an earlier version of this test reset it and made
    /// that one fail).
    #[test]
    fn the_reason_stays_on_its_thread_and_a_new_photo_forgets_it() {
        begin();
        assert!(take_verdict().is_none());
        let key = reading_key("7 15 '98", Rect::new(1, 2, 3, 4));
        assert_eq!(key, "7 15 '98|(1, 2) 3x4");
        set_verdict(Some(("the stamp finder saw no stamp".to_string(), key.clone())));
        // another thread has its own
        assert!(std::thread::spawn(take_verdict).join().unwrap().is_none());
        // a new photo starts clean
        begin();
        assert!(take_verdict().is_none());
        // taken once, then gone
        set_verdict(Some(("why".to_string(), key.clone())));
        assert_eq!(take_verdict(), Some(("why".to_string(), key)));
        assert!(take_verdict().is_none());
        // setting None clears what an earlier photo left
        set_verdict(Some(("old".to_string(), "k".to_string())));
        set_verdict(None);
        assert!(take_verdict().is_none());
    }
}
