//! Smart auto-rotate: which way up a print should be shown (and saved, as EXIF orientation).
//!
//! Two signals, best first:
//!
//! - **The AI (optional).** A small copy of the photo is shown turned four ways in a 2x2 grid and
//!   the model picks the one that looks right - people standing, sky and ceilings up, writing
//!   readable. Picking from four side-by-side views is far more reliable for vision models than
//!   asking "how many degrees is this turned?". This is the only feature that shows the AI the
//!   whole picture (shrunk to 320 px per view), so it runs only when you ask for it - and only when
//!   "Let auto-rotate send whole photos to the AI" is on in Settings.
//! - **The date stamp (free, on this PC).** A date back burns the date in the *film frame's* own
//!   orientation, so the turn that makes the stamp read normally is the turn that makes the frame
//!   upright. That is right for shots taken with the camera held level and wrong for ones taken with it
//!   held on its side (the scene is then a quarter turn off the frame) - which is exactly where the AI
//!   helps. Nothing in the stamp can tell the two apart, so a stamp-only turn is only ever "right if the
//!   camera was level", and the app says so.
//!
//! Putting them together ([`reconcile`]):
//!
//! * The stamp fixes the *frame*, so the scene can only be upright at the stamp's turn (camera level) or a
//!   quarter turn either side of it (camera on its side). **A half turn from the stamp would mean the camera
//!   was held upside down** - far more likely the AI is wrong, so such an answer is ignored, however sure it
//!   sounds, and the stamp is used.
//! * The AI is believed over the stamp only when it says it is sure (and it is not the half turn above).
//! * With no stamp to go by, an unsure AI answer is only used if it says "leave it as it is".

use super::{ask, json_block};
use crate::services::preview;
use crate::services::settings_store::AiSettings;
use crate::state::{PhotoRecord, ReviewStatus, RotationSource};
use ember_core::{upright_crop, Rect};
use image::{Rgb, RgbImage};

const TURNS: [u16; 4] = [0, 90, 180, 270];
const TILE: u32 = 320;
const GAP: u32 = 16;

const PROMPT: &str = "This picture is a 2x2 grid showing the SAME photograph turned four different ways, \
separated by dark bars: 1 = top left, 2 = top right, 3 = bottom left, 4 = bottom right. \
Which one shows the scene the right way up - people and trees standing upright, sky, ceilings and lamps \
at the top, floor and ground at the bottom, any writing readable? Ignore small orange date digits in a corner. \
Reply with JSON only, no other text: {\"upright\": <1, 2, 3 or 4>, \"sure\": <true or false>}";

/// The turn the date stamp implies, if a date was read (by the reader, or by the AI helper,
/// which says which corner it found it in).
///
/// A reading only counts when it is likely to be a real stamp in the place it was found: the reader was at
/// least 30% sure of a date, and - if you confirmed or typed a date - it is the date you ended up with (a
/// reading you overruled may have been somewhere else on the print entirely).
pub fn from_stamp(rec: &PhotoRecord) -> Option<u16> {
    let a = rec.analysis.as_ref()?;
    if let Some(b) = a.best.as_ref() {
        let kept = rec.status != ReviewStatus::Confirmed || rec.date.is_none() || rec.date == b.date;
        if b.date.is_some() && b.confidence >= 0.3 && kept {
            return Some(b.rotation);
        }
    }
    let corner = rec.ai.as_ref().filter(|r| r.date.is_some()).and_then(|r| r.corner)?;
    a.windows.iter().find(|w| w.corner == corner).map(|w| w.rotation)
}

/// The photo, shrunk, turned 0/90/180/270 degrees clockwise, in a 2x2 grid (reading order).
pub fn grid(img: &RgbImage) -> RgbImage {
    let small = preview::fit(img, TILE);
    let full = Rect::new(0, 0, small.width(), small.height());
    let side = TILE * 2 + GAP;
    let mut out = RgbImage::from_pixel(side, side, Rgb([24, 24, 24]));
    for (i, &t) in TURNS.iter().enumerate() {
        let tile = upright_crop(&small, full, t);
        let (cx, cy) = ((i as u32 % 2) * (TILE + GAP), (i as u32 / 2) * (TILE + GAP));
        let ox = cx + (TILE.saturating_sub(tile.width())) / 2;
        let oy = cy + (TILE.saturating_sub(tile.height())) / 2;
        image::imageops::replace(&mut out, &tile, ox as i64, oy as i64);
    }
    out
}

pub struct AiTurn {
    pub rotation: u16,
    pub sure: bool,
}

pub fn parse(reply: &str) -> Option<AiTurn> {
    let v = json_block(reply)?;
    let n = v.get("upright")?.as_u64()?;
    if !(1..=4).contains(&n) {
        return None;
    }
    let sure = v.get("sure").and_then(|s| s.as_bool()).unwrap_or(false);
    Some(AiTurn { rotation: TURNS[n as usize - 1], sure })
}

/// Ask the configured model which way up the photo goes. Blocking.
pub fn ask_ai(img: &RgbImage, ai: &AiSettings) -> Result<AiTurn, String> {
    let reply = ask(ai, PROMPT, &grid(img))?;
    parse(&reply).ok_or_else(|| format!("the AI's answer made no sense: {}", reply.chars().take(80).collect::<String>()))
}

/// Why a photo was turned the way it was.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Why {
    /// From the date stamp alone (no AI asked): right if the camera was held level.
    Stamp,
    /// The AI is sure and agrees with the stamp.
    AiAgreed,
    /// The AI is sure and a quarter turn off the stamp: the camera was on its side.
    AiVertical,
    /// No stamp; the AI answered.
    AiNoStamp,
    /// The AI said the opposite of the stamp (a half turn) - ignored; the stamp was used.
    AiOverruled,
    /// The AI was not sure; the stamp was used.
    AiUnsure,
    /// The AI could not be asked (or answered nonsense); the stamp was used.
    AiFailed,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Decision {
    pub rotation: u16,
    pub by: RotationSource,
    pub why: Why,
}

/// Put the stamp and the AI's answer together. `ai` is `None` when the AI was not asked.
pub fn reconcile(stamp: Option<u16>, ai: Option<Result<AiTurn, String>>) -> Result<Decision, String> {
    let by_stamp = |s: u16, why: Why| Ok(Decision { rotation: s, by: RotationSource::Stamp, why });
    match (stamp, ai) {
        (None, None) => Err("no date stamp to go by - add an AI key in Settings for AI auto-rotate, or turn it with R".into()),
        (Some(s), None) => by_stamp(s, Why::Stamp),
        (None, Some(Err(e))) => Err(e),
        (Some(s), Some(Err(_))) => by_stamp(s, Why::AiFailed),
        (None, Some(Ok(t))) => {
            if t.sure || t.rotation == 0 {
                Ok(Decision { rotation: t.rotation, by: RotationSource::Ai, why: Why::AiNoStamp })
            } else {
                Err("the AI was not sure which way up this is and there is no date stamp to go by - turn it with R".into())
            }
        }
        (Some(s), Some(Ok(t))) => {
            if t.rotation == (s + 180) % 360 {
                by_stamp(s, Why::AiOverruled)
            } else if !t.sure {
                by_stamp(s, Why::AiUnsure)
            } else if t.rotation == s {
                Ok(Decision { rotation: s, by: RotationSource::Ai, why: Why::AiAgreed })
            } else {
                Ok(Decision { rotation: t.rotation, by: RotationSource::Ai, why: Why::AiVertical })
            }
        }
    }
}

/// Decide the turn from the stamp alone (nothing is asked, nothing leaves the PC).
pub fn decide_stamp_only(rec: &PhotoRecord) -> Result<Decision, String> {
    reconcile(from_stamp(rec), None)
}

/// Decide the turn for a photo. With `ai`, the model is asked and its answer is put together with the stamp
/// by [`reconcile`]; without, the stamp decides.
pub fn decide(rec: &PhotoRecord, img: &RgbImage, ai: Option<&AiSettings>) -> Result<Decision, String> {
    let asked = ai.map(|a| ask_ai(img, a));
    reconcile(from_stamp(rec), asked)
}

#[cfg(test)]
mod tests {
    use super::*;
    use ember_core::{Analysis, Reading, Status};
    use std::path::PathBuf;

    fn turn(rotation: u16, sure: bool) -> Option<Result<AiTurn, String>> {
        Some(Ok(AiTurn { rotation, sure }))
    }

    #[test]
    fn grid_is_square_and_holds_four_views() {
        let img = RgbImage::from_pixel(600, 400, Rgb([200, 10, 10]));
        let g = grid(&img);
        assert_eq!(g.dimensions(), (TILE * 2 + GAP, TILE * 2 + GAP));
        // centre of each cell is photo, not background
        for (cx, cy) in [(160, 160), (496, 160), (160, 496), (496, 496)] {
            assert_eq!(g.get_pixel(cx, cy)[0], 200);
        }
    }

    #[test]
    fn parses_answers() {
        let t = parse("```json\n{\"upright\": 2, \"sure\": true}\n```").unwrap();
        assert_eq!((t.rotation, t.sure), (90, true));
        assert!(parse("{\"upright\": 7}").is_none());
        assert!(!parse("{\"upright\": 4}").unwrap().sure);
    }

    #[test]
    fn the_stamp_alone_decides_when_the_ai_is_not_asked() {
        let d = reconcile(Some(270), None).unwrap();
        assert_eq!((d.rotation, d.by, d.why), (270, RotationSource::Stamp, Why::Stamp));
        assert!(reconcile(None, None).is_err());
    }

    #[test]
    fn a_sure_ai_wins_over_the_stamp_when_the_camera_was_on_its_side() {
        // With the stamp at 90 the scene is upright at 90 (camera level) or at a quarter turn either side of
        // that: 0 or 180. (270 would be the half turn - see the next test.)
        let d = reconcile(Some(90), turn(0, true)).unwrap();
        assert_eq!((d.rotation, d.by, d.why), (0, RotationSource::Ai, Why::AiVertical));
        let d = reconcile(Some(90), turn(180, true)).unwrap();
        assert_eq!((d.rotation, d.by, d.why), (180, RotationSource::Ai, Why::AiVertical));
        let d = reconcile(Some(90), turn(90, true)).unwrap();
        assert_eq!((d.rotation, d.by, d.why), (90, RotationSource::Ai, Why::AiAgreed));
    }

    #[test]
    fn an_answer_a_half_turn_from_the_stamp_is_ignored_however_sure() {
        for s in [0u16, 90, 180, 270] {
            let d = reconcile(Some(s), turn((s + 180) % 360, true)).unwrap();
            assert_eq!((d.rotation, d.by, d.why), (s, RotationSource::Stamp, Why::AiOverruled), "stamp {s}");
        }
    }

    #[test]
    fn an_unsure_ai_does_not_override_the_stamp() {
        let d = reconcile(Some(90), turn(0, false)).unwrap();
        assert_eq!((d.rotation, d.by, d.why), (90, RotationSource::Stamp, Why::AiUnsure));
    }

    #[test]
    fn an_ai_that_could_not_answer_falls_back_to_the_stamp() {
        let d = reconcile(Some(180), Some(Err("rate limited".into()))).unwrap();
        assert_eq!((d.rotation, d.by, d.why), (180, RotationSource::Stamp, Why::AiFailed));
        assert_eq!(reconcile(None, Some(Err("rate limited".into()))).unwrap_err(), "rate limited");
    }

    #[test]
    fn with_no_stamp_only_a_sure_answer_or_no_change_is_used() {
        let d = reconcile(None, turn(270, true)).unwrap();
        assert_eq!((d.rotation, d.by, d.why), (270, RotationSource::Ai, Why::AiNoStamp));
        let d = reconcile(None, turn(0, false)).unwrap();
        assert_eq!(d.rotation, 0);
        assert!(reconcile(None, turn(90, false)).is_err(), "a guess is not a reason to turn a photo");
    }

    fn photo(date: Option<&str>, conf: f32, rotation: u16, status: ReviewStatus, final_date: Option<&str>) -> PhotoRecord {
        let best: Reading = serde_json::from_value(serde_json::json!({
            "text": "7 15 '98", "date": date, "order": "MDY", "alternatives": [], "confidence": conf, "strength": 0.5,
            "corner": "left-bottom", "stamp": { "x": 1, "y": 2, "w": 10, "h": 40 }, "rotation": rotation
        }))
        .unwrap();
        let mut r = PhotoRecord::new(0, PathBuf::from("a.jpg"));
        r.analysis = Some(Analysis {
            width: 100,
            height: 150,
            print_rect: Rect::new(0, 0, 100, 150),
            windows: Vec::new(),
            candidates: vec![best.clone()],
            best: Some(best),
            status: Status::Check,
            elapsed_ms: 0,
        });
        r.status = status;
        r.date = final_date.map(String::from);
        r
    }

    #[test]
    fn a_reading_counts_only_when_it_is_likely_a_real_stamp() {
        assert_eq!(from_stamp(&photo(Some("1998-07-15"), 0.5, 270, ReviewStatus::Check, Some("1998-07-15"))), Some(270));
        // a phantom: the reader was barely sure of anything
        assert_eq!(from_stamp(&photo(Some("1998-07-15"), 0.1, 270, ReviewStatus::Check, Some("1998-07-15"))), None);
        // no date was read at all
        assert_eq!(from_stamp(&photo(None, 0.9, 270, ReviewStatus::NoStamp, None)), None);
    }

    #[test]
    fn a_reading_you_overruled_may_be_somewhere_else_on_the_print() {
        // you typed a different date than the reader's: its box is not trusted for the turn
        assert_eq!(from_stamp(&photo(Some("1998-07-15"), 0.9, 90, ReviewStatus::Confirmed, Some("1999-01-01"))), None);
        // you confirmed the date it read: it is
        assert_eq!(from_stamp(&photo(Some("1998-07-15"), 0.9, 90, ReviewStatus::Confirmed, Some("1998-07-15"))), Some(90));
    }
}
