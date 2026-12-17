//! "Undo" for the decisions you make in Review.
//!
//! Confirming a photo, typing a date for it, leaving it without a date, or confirming every photo that agrees used to be
//! one-way: the photo's status became "confirmed" (or "skipped") and nothing remembered what it had been, so a slip of the
//! Enter key could not be taken back. This remembers, for each such decision, how the photo was BEFORE (its date, where the
//! date came from, its status, the neighbours' suggestion, a day/month swap, the note under the date) and can put it back.
//!
//! * The memory lives only while the program runs, and keeps the last [`MAX_KEPT`] decisions.
//! * One press of Undo takes back one decision - or all of one "confirm every photo that agrees", which counts as one.
//! * It never overwrites what you did AFTER the decision: if the photo is no longer as that decision left it (you typed
//!   another date, drew a box, ...), that entry is dropped and the photo is left alone.
//! * Putting a photo back goes through `AppState::update_record_if`, so the file that remembers your review work (see
//!   `saved_work.rs`) is brought in line by itself, and a photo of another folder is never touched (the path is checked).
//!
//! The pure parts - the memory, and what "as it was" means - are here and tested without the window. The commands that use
//! them are in `commands/review.rs`.

use crate::state::{DateSource, PhotoRecord, ReviewStatus};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Mutex;

/// How many decisions are remembered. Older ones are forgotten first.
pub const MAX_KEPT: usize = 500;

/// How a photo stood before a decision: everything a decision can change (the engine's own reading is never changed by one).
#[derive(Debug, Clone, PartialEq)]
pub struct Snapshot {
    pub date: Option<String>,
    pub source: DateSource,
    pub status: ReviewStatus,
    pub suggested: Option<String>,
    pub swapped: bool,
    pub note: Option<String>,
}

/// One remembered decision.
#[derive(Debug, Clone)]
pub struct Entry {
    /// Decisions made by one action share a group ("confirm every photo that agrees" is one group).
    pub group: u64,
    /// The photo's number and file: it is only put back if that number is still that file.
    pub id: usize,
    pub path: String,
    pub name: String,
    pub before: Snapshot,
    /// What the decision left the photo as - the photo is only put back while it still is.
    pub after_date: Option<String>,
    pub after_status: ReviewStatus,
}

/// How the photo stands now.
pub fn snapshot(r: &PhotoRecord) -> Snapshot {
    Snapshot {
        date: r.date.clone(),
        source: r.source,
        status: r.status,
        suggested: r.suggested.clone(),
        swapped: r.swapped,
        note: r.note.clone(),
    }
}

/// Did the decision change anything Undo would have to put back?
fn changed(before: &Snapshot, after: &PhotoRecord) -> bool {
    before.date != after.date || before.status != after.status || before.source != after.source
}

/// Put the photo back as it was, but only while it is still as the decision left it. Returns whether it did.
pub fn restore(r: &mut PhotoRecord, e: &Entry) -> bool {
    if r.status != e.after_status || r.date != e.after_date {
        return false;
    }
    r.date = e.before.date.clone();
    r.source = e.before.source;
    r.status = e.before.status;
    r.suggested = e.before.suggested.clone();
    r.swapped = e.before.swapped;
    r.note = e.before.note.clone();
    true
}

/// The memory itself (a struct of its own so the tests do not share the program-wide one).
#[derive(Debug, Default)]
pub struct Stack {
    entries: Vec<Entry>,
}

impl Stack {
    pub fn push(&mut self, e: Entry) {
        self.entries.push(e);
        if self.entries.len() > MAX_KEPT {
            let extra = self.entries.len() - MAX_KEPT;
            self.entries.drain(..extra);
        }
    }

    /// The most recent decision and every other one made by the same action, most recent first.
    pub fn pop_group(&mut self) -> Vec<Entry> {
        let Some(top) = self.entries.last().map(|e| e.group) else { return Vec::new() };
        let mut out = Vec::new();
        while self.entries.last().map(|e| e.group) == Some(top) {
            if let Some(e) = self.entries.pop() {
                out.push(e);
            }
        }
        out
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }
}

static STACK: Mutex<Stack> = Mutex::new(Stack { entries: Vec::new() });
static NEXT_GROUP: AtomicU64 = AtomicU64::new(1);

fn stack() -> std::sync::MutexGuard<'static, Stack> {
    STACK.lock().unwrap_or_else(|e| e.into_inner())
}

/// A number for one action's decisions.
pub fn new_group() -> u64 {
    NEXT_GROUP.fetch_add(1, Ordering::SeqCst)
}

/// Remember a decision: `before` is how the photo stood, `after` is the photo as the decision left it. A decision that
/// changed nothing (the same date typed again) is not remembered. Returns whether it was - and ONLY a remembered decision
/// may be announced to the window: Undo takes back the most recent remembered one, so offering it for a decision that was
/// not remembered would undo some other photo's.
pub fn record(group: u64, before: Snapshot, after: &PhotoRecord) -> bool {
    if !changed(&before, after) {
        return false;
    }
    stack().push(Entry {
        group,
        id: after.id,
        path: after.path.clone(),
        name: after.name.clone(),
        before,
        after_date: after.date.clone(),
        after_status: after.status,
    });
    true
}

/// Take the most recent action's decisions out of the memory (most recent first).
pub fn take_group() -> Vec<Entry> {
    stack().pop_group()
}

/// How many decisions are remembered.
pub fn remaining() -> usize {
    stack().len()
}

/// What a photo is, in a few words, for the message after an undo.
pub fn what_it_is(status: ReviewStatus, date: Option<&str>) -> String {
    let d = date.unwrap_or("no date");
    match status {
        ReviewStatus::Confirmed => format!("confirmed as {d}"),
        ReviewStatus::Skipped => "left without a date".to_string(),
        ReviewStatus::Ok => format!("read as {d}, with no need to look"),
        ReviewStatus::Check => match date {
            Some(d) => format!("waiting for you to check ({d})"),
            None => "waiting for you to check".to_string(),
        },
        ReviewStatus::NoStamp => "marked as having no stamp".to_string(),
        ReviewStatus::Pending => "not read yet".to_string(),
        ReviewStatus::Error => "unreadable".to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn photo(id: usize, name: &str) -> PhotoRecord {
        PhotoRecord::new(id, PathBuf::from(name))
    }

    fn entry(group: u64, id: usize, after_status: ReviewStatus) -> Entry {
        let r = photo(id, &format!("p{id}.jpg"));
        Entry {
            group,
            id,
            path: r.path.clone(),
            name: r.name.clone(),
            before: snapshot(&r),
            after_date: Some("1998-07-15".into()),
            after_status,
        }
    }

    #[test]
    fn a_photo_is_put_back_exactly_as_it_was() {
        // read by the program, waiting for a check, with the neighbours' suggestion and a swap noted
        let mut r = photo(0, "a.jpg");
        r.date = Some("1998-07-15".into());
        r.source = DateSource::Stamp;
        r.status = ReviewStatus::Check;
        r.suggested = Some("1998-07-16".into());
        r.swapped = true;
        r.note = Some("a note".into());
        let before = snapshot(&r);

        // you typed another date: confirmed, by hand, suggestion and swap and note cleared
        r.date = Some("1999-01-02".into());
        r.source = DateSource::Manual;
        r.status = ReviewStatus::Confirmed;
        r.suggested = None;
        r.swapped = false;
        r.note = None;
        let e = Entry {
            group: 1,
            id: 0,
            path: r.path.clone(),
            name: r.name.clone(),
            before: before.clone(),
            after_date: r.date.clone(),
            after_status: r.status,
        };

        assert!(restore(&mut r, &e));
        assert_eq!(snapshot(&r), before, "every field a decision can change is back");
    }

    #[test]
    fn a_photo_you_changed_since_is_left_alone() {
        let mut r = photo(0, "a.jpg");
        r.date = Some("1998-07-15".into());
        r.status = ReviewStatus::Confirmed;
        let e = entry(1, 0, ReviewStatus::Confirmed);
        // you typed another date afterwards
        r.date = Some("2001-01-01".into());
        assert!(!restore(&mut r, &e));
        assert_eq!(r.date.as_deref(), Some("2001-01-01"));
        // or a box you drew took it out of "confirmed"
        let mut r2 = photo(0, "a.jpg");
        r2.date = Some("1998-07-15".into());
        r2.status = ReviewStatus::Check;
        assert!(!restore(&mut r2, &e));
        assert_eq!(r2.status, ReviewStatus::Check);
    }

    #[test]
    fn one_press_takes_back_one_action_and_a_whole_bulk_confirm_counts_as_one() {
        let mut s = Stack::default();
        s.push(entry(1, 0, ReviewStatus::Confirmed)); // a single confirm
        s.push(entry(2, 1, ReviewStatus::Confirmed)); // one "confirm every photo that agrees"...
        s.push(entry(2, 2, ReviewStatus::Confirmed));
        s.push(entry(2, 3, ReviewStatus::Confirmed));
        s.push(entry(3, 4, ReviewStatus::Skipped)); // then a "no date"
        assert_eq!(s.len(), 5);

        let last = s.pop_group();
        assert_eq!(last.iter().map(|e| e.id).collect::<Vec<_>>(), vec![4]);
        let bulk = s.pop_group();
        assert_eq!(bulk.iter().map(|e| e.id).collect::<Vec<_>>(), vec![3, 2, 1], "most recent first, all three together");
        let first = s.pop_group();
        assert_eq!(first.iter().map(|e| e.id).collect::<Vec<_>>(), vec![0]);
        assert!(s.pop_group().is_empty(), "nothing left to undo");
        assert_eq!(s.len(), 0);
    }

    #[test]
    fn only_the_newest_decisions_are_kept() {
        let mut s = Stack::default();
        for i in 0..(MAX_KEPT + 7) {
            s.push(entry(i as u64, i, ReviewStatus::Confirmed));
        }
        assert_eq!(s.len(), MAX_KEPT);
        // the oldest 7 were dropped: the newest is still on top
        assert_eq!(s.pop_group()[0].id, MAX_KEPT + 6);
        let mut rest = 0;
        while !s.pop_group().is_empty() {
            rest += 1;
        }
        assert_eq!(rest, MAX_KEPT - 1);
    }

    #[test]
    fn a_decision_that_changed_nothing_is_not_remembered_but_a_real_one_is() {
        let mut r = photo(0, "a.jpg");
        r.date = Some("1998-07-15".into());
        r.status = ReviewStatus::Confirmed;
        r.source = DateSource::Manual;
        // the same date typed again on an already confirmed photo
        assert!(!changed(&snapshot(&r), &r));
        // confirming a photo that was only waiting for a check
        let before = Snapshot { status: ReviewStatus::Check, ..snapshot(&r) };
        assert!(changed(&before, &r));
        // a different date typed
        let before = Snapshot { date: Some("1990-01-01".into()), ..snapshot(&r) };
        assert!(changed(&before, &r));
        // only the neighbours' note or swap differs: nothing to put back that matters
        let before = Snapshot { swapped: true, ..snapshot(&r) };
        assert!(!changed(&before, &r));
    }

    /// Pressing Enter on a photo that is already confirmed used to show an Undo bar anyway; the bar was for a decision that
    /// had not been remembered, so Undo undid some OTHER photo's. `record` now says which it was, and the command only
    /// announces a remembered one. (This is the one test that uses the program-wide memory; it only adds to it, and no other
    /// test reads it.)
    #[test]
    fn record_says_whether_it_remembered_the_decision() {
        let mut r = photo(0, "a.jpg");
        r.date = Some("1998-07-15".into());
        r.status = ReviewStatus::Confirmed;
        r.source = DateSource::Manual;
        // confirming a photo that is already confirmed as it stands: nothing to put back, nothing remembered
        assert!(!record(new_group(), snapshot(&r), &r));
        // confirming a photo that was waiting for a check: remembered
        let before = Snapshot { status: ReviewStatus::Check, ..snapshot(&r) };
        assert!(record(new_group(), before, &r));
    }

    #[test]
    fn the_words_after_an_undo_say_where_the_photo_is() {
        assert_eq!(what_it_is(ReviewStatus::Check, Some("1998-07-15")), "waiting for you to check (1998-07-15)");
        assert_eq!(what_it_is(ReviewStatus::Check, None), "waiting for you to check");
        assert_eq!(what_it_is(ReviewStatus::Confirmed, Some("1998-07-15")), "confirmed as 1998-07-15");
        assert_eq!(what_it_is(ReviewStatus::Skipped, None), "left without a date");
        assert_eq!(what_it_is(ReviewStatus::Ok, Some("1998-07-15")), "read as 1998-07-15, with no need to look");
        assert_eq!(what_it_is(ReviewStatus::NoStamp, None), "marked as having no stamp");
    }
}
