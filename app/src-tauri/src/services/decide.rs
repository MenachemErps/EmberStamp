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
