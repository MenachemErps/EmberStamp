//! Smart auto-rotate: which way up a print should be shown (and saved, as EXIF orientation).
//!
//! Two signals, best first:
//!
//! - **The AI (optional).** A small copy of the photo is shown turned four ways in a 2x2 grid and
//!   the model picks the one that looks right - people standing, sky and ceilings up, writing
//!   readable. Picking from four side-by-side views is far more reliable for vision models than
//!   asking "how many degrees is this turned?". This is the only feature that shows the AI the
//!   whole picture (shrunk to 320 px per view), so it runs only when you ask for it.
//! - **The date stamp (free, on this PC).** A date back burns the date in the frame's own
//!   orientation, so the turn that makes the stamp read normally is the turn that makes the
//!   frame upright. That is right for shots taken with the camera held level, wrong for ones
//!   taken with it held sideways - which is exactly where the AI helps.
//!
//! When the AI is not sure, the stamp wins.

use super::{ask, json_block};
use crate::services::preview;
use crate::services::settings_store::AiSettings;
use crate::state::{PhotoRecord, RotationSource};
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
pub fn from_stamp(rec: &PhotoRecord) -> Option<u16> {
    let a = rec.analysis.as_ref()?;
    if let Some(b) = a.best.as_ref() {
        if b.date.is_some() && b.confidence >= 0.3 {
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

/// Decide the turn for a photo. With `ai`, the model is asked first and wins when it is sure (or
/// when there is no stamp to go by); otherwise the stamp decides.
pub fn decide(rec: &PhotoRecord, img: &RgbImage, ai: Option<&AiSettings>) -> Result<(u16, RotationSource), String> {
    let stamp = from_stamp(rec);
    if let Some(ai) = ai {
        match ask_ai(img, ai) {
            Ok(t) if t.sure || stamp.is_none() => return Ok((t.rotation, RotationSource::Ai)),
            Ok(_) => {}
            Err(e) if stamp.is_none() => return Err(e),
            Err(_) => {}
        }
    }
    stamp
        .map(|r| (r, RotationSource::Stamp))
        .ok_or_else(|| "no date stamp to go by - add an AI key in Settings for AI auto-rotate, or turn it with R".into())
}

#[cfg(test)]
mod tests {
    use super::*;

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
}
