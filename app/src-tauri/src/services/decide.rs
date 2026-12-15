//! Combine the stamp reader and the AI helper into the date a photo will get.

use super::settings_store::Settings;
use crate::state::{DateSource, PhotoRecord, ReviewStatus};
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
    // A date that came only from a brightened copy of the stamp (the optional brightened read) is never
    // accepted on its own: it waits for a check even when the AI read the same date, because the normal
    // reader could not read that stamp. (A date only the AI read is a different case and keeps its rule.)
    let status = if rec.enhanced.is_some() && status == ReviewStatus::Ok && source != DateSource::Ai {
        ReviewStatus::Check
    } else {
        status
    };
    rec.date = date;
    rec.source = source;
    rec.status = if rec.error.is_some() { ReviewStatus::Error } else { status };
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

    fn reading(date: &str, conf: f32) -> Reading {
        serde_json::from_value(serde_json::json!({
            "text": "7 15 '98", "date": date, "order": "MDY", "alternatives": [], "confidence": conf, "strength": 0.5,
            "corner": "custom", "stamp": { "x": 10, "y": 20, "w": 90, "h": 14 }, "rotation": 0
        }))
        .expect("a Reading")
    }

    /// A photo whose stamp reading is `date` with the given engine status, and the AI's date if any.
    fn photo(date: &str, conf: f32, status: Status, ai_date: Option<&str>, enhanced: bool) -> PhotoRecord {
        let mut r = PhotoRecord::new(0, PathBuf::from("a.jpg"));
        let best = reading(date, conf);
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
        r.ai = ai_date.map(|d| AiReading { date: Some(d.to_string()), ..Default::default() });
        r.enhanced = enhanced.then(|| "ink_axis".to_string());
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
}
