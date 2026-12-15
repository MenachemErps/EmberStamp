//! A record of where you showed the app the stamp is, kept so it can be taught where to look.
//!
//! Every box you draw round a stamp (Review > Mark the stamp) is a true answer to "where is the stamp on
//! this print?", whether or not the reader could then read it. Every date you confirm says whether the
//! stamp the app found was the right one. Both are appended, one JSON object per line, to `marks.jsonl`
//! in the app's config folder: no pictures, only which scan, where on it, and what was read.
//!
//! Two kinds of line (compact JSON, keys in alphabetical order):
//! * `{"t":"mark", "at":<unix seconds>, "path", "name", "print":{x,y,w,h}, "box":{x,y,w,h}, "turn", "read"}`
//! * `{"t":"date", "at", "path", "name", "date":"YYYY-MM-DD", "source", "print", "best"}` - `best` is what
//!   the app had found for that photo, so a confirmed date that matches it proves its box was right.
//!
//! Boxes are in pixels of the full scan; `turn` is the clockwise turn that makes the stamp read normally.

use crate::state::PhotoRecord;
use ember_core::{Reading, Rect};
use serde_json::{json, Value};
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

const FILE: &str = "marks.jsonl";

/// Where the file is.
pub fn path(dir: &Path) -> PathBuf {
    dir.join(FILE)
}

fn now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

/// Best effort: a failure to write never gets in the user's way.
fn append(dir: &Path, line: &Value) {
    let _ = fs::create_dir_all(dir);
    if let Ok(mut f) = OpenOptions::new().create(true).append(true).open(path(dir)) {
        let _ = writeln!(f, "{line}");
    }
}

/// You drew `boxr` (scan pixels) round the stamp of this photo.
pub fn record_mark(dir: &Path, rec: &PhotoRecord, print: Rect, boxr: Rect, turn: u16, read: Option<&Reading>) {
    append(
        dir,
        &json!({
            "t": "mark",
            "at": now(),
            "path": rec.path,
            "name": rec.name,
            "print": print,
            "box": boxr,
            "turn": turn,
            "read": read,
        }),
    );
}

/// The photo now has this date (typed or confirmed). Nothing is written for "no date".
pub fn record_date(dir: &Path, rec: &PhotoRecord) {
    let Some(date) = rec.date.as_ref() else { return };
    let (print, best) = match rec.analysis.as_ref() {
        Some(a) => (Some(a.print_rect), a.best.clone()),
        None => (None, None),
    };
    append(
        dir,
        &json!({
            "t": "date",
            "at": now(),
            "path": rec.path,
            "name": rec.name,
            "date": date,
            "source": rec.source,
            "print": print,
            "best": best,
        }),
    );
}

/// How many boxes and dates have been recorded: `(marks, dates)`.
pub fn counts(dir: &Path) -> (usize, usize) {
    let text = fs::read_to_string(path(dir)).unwrap_or_default();
    let (mut marks, mut dates) = (0, 0);
    for line in text.lines() {
        if line.contains("\"t\":\"mark\"") {
            marks += 1;
        } else if line.contains("\"t\":\"date\"") {
            dates += 1;
        }
    }
    (marks, dates)
}
