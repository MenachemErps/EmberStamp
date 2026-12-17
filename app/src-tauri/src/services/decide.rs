//! Combine the stamp reader and the AI helper into the date a photo will get.

use super::settings_store::Settings;
use crate::state::{DateSource, PhotoRecord, ReviewStatus};
use chrono::Datelike;
use ember_core::Status;

/// Recompute `date`, `source` and `status` from the readings. Dates you typed or confirmed are
/// never overwritten.
pub fn apply(rec: &mut PhotoRecord, settings: &Settings) {
    if matches!(rec.status, ReviewStatus::Confirmed | ReviewStatus::Skipped) {
        return;
    }
    let local = rec.analysis.as_ref().and_then(|a| a.best.as_ref().and_then(|b| b.date.clone()));
    let local_status = rec.analysis.as_ref().map(|a| a.status).unwrap_or(Status::NoStamp);
    let ai = rec.ai.as_ref().and_then(|a| a.date.clone());
    let (date, source, status) = match (local, ai) {
        (Some(l), Some(a)) if l == a => (Some(l), DateSource::StampAi, ReviewStatus::Ok),
        (Some(l), Some(a)) => {
            // They disagree: keep the stamp reader's date if it was sure, else the AI's - either way, look.
            if local_status == Status::Ok {
                (Some(l), DateSource::Stamp, ReviewStatus::Check)
            } else {
                (Some(a), DateSource::Ai, ReviewStatus::Check)
            }
        }
        (Some(l), None) => {
            let st = if local_status == Status::Ok { ReviewStatus::Ok } else { ReviewStatus::Check };
            (Some(l), DateSource::Stamp, st)
        }
        (None, Some(a)) => {
            let st = if settings.ai.trust_ai { ReviewStatus::Ok } else { ReviewStatus::Check };
            (Some(a), DateSource::Ai, st)
        }
        (None, None) => {
            let st = if local_status == Status::NoStamp { ReviewStatus::NoStamp } else { ReviewStatus::Check };
            (None, DateSource::None, st)
        }
    };
    // A date that came only from a brightened copy of the stamp (the optional brightened read), that the
    // neighbouring photos' dates helped the reader choose (a second read with hints), or that the reader read with no
    // brightness measure at all, is never accepted on its own: it waits for a check even when the AI read the same date,
    // because the reader could not read that stamp by itself. (A date only the AI read is a different case and keeps its
    // rule.)
    //
    // "No brightness measure" is a best reading whose `strength` is exactly 0: the engine gives that to a reading from the
    // second look (a corner window read like a click, a stamp-sized box slid along a strip), from the rescue search and from a
    // remembered stamp spot (how well its cuts agreed is not a glow, so `ember_core::spot` leaves it 0). It never marks any of
    // them ok because you confirm them (README: "A reading from the second look is never marked Read by itself"; the spot
    // module says the same of a spot). A reading found in a window has a glow, so its strength is above 0.
    let unmeasured = rec.analysis.as_ref().and_then(|a| a.best.as_ref()).map_or(false, |b| b.strength <= 0.0);
    let helped = rec.enhanced.is_some() || rec.hinted || unmeasured;
    let status = if helped && status == ReviewStatus::Ok && source != DateSource::Ai { ReviewStatus::Check } else { status };
    rec.date = date;
    rec.source = source;
    rec.status = if rec.error.is_some() { ReviewStatus::Error } else { status };
    rec.note = if rec.date.is_none() { range_note(rec, settings) } else { None };
}

/// When the reader saw a real date but its year is outside the years the user set, say so - instead of a bare
/// "no date" that looks like the stamp could not be found.
fn range_note(rec: &PhotoRecord, settings: &Settings) -> Option<String> {
    let text = rec.analysis.as_ref()?.best.as_ref()?.text.clone();
    let d = ember_core::date_parse::out_of_range(&text, &settings.engine)?;
    Some(format!(
        "The reader saw {text}, but {} is outside the years you set ({}-{}), so it is not accepted. If the photo really is from then, widen the range in Settings.",
        d.year(),
        settings.engine.min_year,
        settings.engine.max_year
    ))
}

/// Should the AI helper be asked about this photo?
pub fn wants_ai(rec: &PhotoRecord, settings: &Settings) -> bool {
    use super::settings_store::AiMode;
    match settings.ai.mode {
        AiMode::Off => false,
        AiMode::Always => true,
        AiMode::WhenUnsure => rec.analysis.as_ref().map(|a| a.status != Status::Ok).unwrap_or(true),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::AiReading;
    use ember_core::{Analysis, Reading, Rect};
    use std::path::PathBuf;

    fn reading_json(text: &str, date: Option<&str>, conf: f32) -> Reading {
        serde_json::from_value(serde_json::json!({
            "text": text, "date": date, "order": "MDY", "alternatives": [], "confidence": conf, "strength": 0.5,
            "corner": "custom", "stamp": { "x": 10, "y": 20, "w": 90, "h": 14 }, "rotation": 0
        }))
        .expect("a Reading")
    }

    fn reading(date: &str, conf: f32) -> Reading {
        reading_json("7 15 '98", Some(date), conf)
    }

    fn with_best(best: Reading, status: Status) -> PhotoRecord {
        let mut r = PhotoRecord::new(0, PathBuf::from("a.jpg"));
        r.analysis = Some(Analysis {
            width: 600,
            height: 400,
            print_rect: Rect::new(0, 0, 600, 400),
            windows: Vec::new(),
            candidates: vec![best.clone()],
            best: Some(best),
            status,
            elapsed_ms: 0,
        });
        r
    }

    /// A photo whose stamp reading is `date` with the given engine status, and the AI's date if any.
    fn photo(date: &str, conf: f32, status: Status, ai_date: Option<&str>, enhanced: bool) -> PhotoRecord {
        let mut r = with_best(reading(date, conf), status);
        r.ai = ai_date.map(|d| AiReading { date: Some(d.to_string()), ..Default::default() });
        r.enhanced = enhanced.then(|| "ink_axis".to_string());
        r
    }

    /// The same, with the best reading's strength set (0 = no brightness measure: a reading from the second look).
    fn photo_with_strength(date: &str, conf: f32, status: Status, ai_date: Option<&str>, strength: f32) -> PhotoRecord {
        let mut r = photo(date, conf, status, ai_date, false);
        let a = r.analysis.as_mut().expect("an analysis");
        a.best.as_mut().expect("a best reading").strength = strength;
        r
    }

    #[test]
    fn a_brightened_only_date_is_check_never_ok() {
        let s = Settings::default();
        // Even with a confidence far above the accept level.
        let mut r = photo("1998-07-15", 0.99, Status::Check, None, true);
        apply(&mut r, &s);
        assert_eq!(r.status, ReviewStatus::Check);
        assert_eq!(r.date.as_deref(), Some("1998-07-15"));
    }

    #[test]
    fn an_ai_that_agrees_does_not_make_a_brightened_date_ok() {
        let s = Settings::default();
        let mut with = photo("1998-07-15", 0.5, Status::Check, Some("1998-07-15"), true);
        apply(&mut with, &s);
        assert_eq!(with.status, ReviewStatus::Check, "brightened + AI agreeing must still wait for a check");
        // The same readings without the brightened marker are accepted, so it is the guard that holds.
        let mut without = photo("1998-07-15", 0.5, Status::Check, Some("1998-07-15"), false);
        apply(&mut without, &s);
        assert_eq!(without.status, ReviewStatus::Ok);
    }

    /// A reading from the second look, the rescue search or a remembered spot has strength 0 (no brightness measure): the engine
    /// never marks it ok, and an AI that happens to read the same date does not change that. The same reading WITH a glow is
    /// accepted as before.
    #[test]
    fn an_ai_that_agrees_does_not_make_a_second_look_date_ok() {
        let s = Settings::default();
        let mut second_look = photo_with_strength("1998-07-15", 0.5, Status::Check, Some("1998-07-15"), 0.0);
        apply(&mut second_look, &s);
        assert_eq!(second_look.status, ReviewStatus::Check, "a second-look date waits for you even when the AI agrees");
        assert_eq!(second_look.date.as_deref(), Some("1998-07-15"), "the date is still offered");
        assert_eq!(second_look.source, DateSource::StampAi, "and still says both read it");
        // a reading found in a window has a glow, so it is accepted as before
        let mut measured = photo_with_strength("1998-07-15", 0.5, Status::Check, Some("1998-07-15"), 0.4);
        apply(&mut measured, &s);
        assert_eq!(measured.status, ReviewStatus::Ok);
        // trusting AI-only dates changes nothing here: the date is not AI-only
        let mut trusting = Settings::default();
        trusting.ai.trust_ai = true;
        let mut again = photo_with_strength("1998-07-15", 0.5, Status::Check, Some("1998-07-15"), 0.0);
        apply(&mut again, &trusting);
        assert_eq!(again.status, ReviewStatus::Check);
        // a date only the AI read keeps its own rule (trust_ai), whatever the stamp reader's best reading is
        let mut ai_only = with_best(reading_json("7 1", None, 0.2), Status::Check);
        ai_only.analysis.as_mut().unwrap().best.as_mut().unwrap().strength = 0.0;
        ai_only.ai = Some(AiReading { date: Some("1998-07-15".to_string()), ..Default::default() });
        apply(&mut ai_only, &trusting);
        assert_eq!((ai_only.status, ai_only.source), (ReviewStatus::Ok, DateSource::Ai));
    }

    #[test]
    fn trusting_ai_only_dates_does_not_accept_a_brightened_date() {
        let mut s = Settings::default();
        s.ai.trust_ai = true;
        // The AI read the same date.
        let mut agree = photo("1998-07-15", 0.5, Status::Check, Some("1998-07-15"), true);
        apply(&mut agree, &s);
        assert_eq!(agree.status, ReviewStatus::Check);
        // The AI read a different date: the disagreement is shown for a check.
        let mut differ = photo("1998-07-15", 0.5, Status::Check, Some("1998-07-16"), true);
        apply(&mut differ, &s);
        assert_eq!(differ.status, ReviewStatus::Check);
        // No AI at all.
        let mut alone = photo("1998-07-15", 0.5, Status::Check, None, true);
        apply(&mut alone, &s);
        assert_eq!(alone.status, ReviewStatus::Check);
    }

    #[test]
    fn a_normal_confident_read_is_still_ok() {
        let s = Settings::default();
        let mut r = photo("1998-07-15", 0.9, Status::Ok, None, false);
        apply(&mut r, &s);
        assert_eq!(r.status, ReviewStatus::Ok);
    }

    #[test]
    fn dates_you_confirmed_are_never_touched() {
        let s = Settings::default();
        let mut r = photo("1998-07-15", 0.9, Status::Check, None, true);
        r.date = Some("1999-01-01".into());
        r.status = ReviewStatus::Confirmed;
        apply(&mut r, &s);
        assert_eq!(r.date.as_deref(), Some("1999-01-01"));
        assert_eq!(r.status, ReviewStatus::Confirmed);
    }

    #[test]
    fn a_date_the_neighbours_helped_with_is_never_ok() {
        let s = Settings::default();
        let mut r = photo("1998-07-15", 0.9, Status::Ok, None, false);
        r.hinted = true;
        apply(&mut r, &s);
        assert_eq!(r.status, ReviewStatus::Check);
        assert_eq!(r.date.as_deref(), Some("1998-07-15"));
        // and an agreeing AI does not change that
        let mut r = photo("1998-07-15", 0.9, Status::Ok, Some("1998-07-15"), false);
        r.hinted = true;
        apply(&mut r, &s);
        assert_eq!(r.status, ReviewStatus::Check);
    }

    #[test]
    fn a_year_outside_the_range_is_explained_not_just_no_date() {
        let mut s = Settings::default();
        s.engine.min_year = 1999;
        s.engine.max_year = 2005;
        let mut r = with_best(reading_json("7 4 '77", None, 0.0), Status::Check);
        apply(&mut r, &s);
        assert!(r.date.is_none());
        let note = r.note.clone().expect("a note");
        assert!(note.contains("7 4 '77") && note.contains("1977") && note.contains("1999-2005"), "{note}");
        // a reading with a date has nothing to explain, and the note is cleared when it is no longer true
        let mut ok = photo("2003-07-04", 0.9, Status::Ok, None, false);
        ok.note = Some("old".into());
        apply(&mut ok, &s);
        assert!(ok.note.is_none());
        // junk that is not a date gets no range note
        let mut junk = with_best(reading_json("1", None, 0.0), Status::NoStamp);
        apply(&mut junk, &s);
        assert!(junk.note.is_none());
    }
}
