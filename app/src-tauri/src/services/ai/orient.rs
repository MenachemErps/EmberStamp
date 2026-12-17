//! Auto-rotate: which way up a print should be shown (and saved, as EXIF orientation).
//!
//! **The date stamp does NOT say which way up a photo is, so it plays no part here.** A date back burns the date into the
//! film frame in the frame's own orientation, and people hold cameras every way: level, on either side, sometimes upside
//! down. The stamp tells you how the FRAME lies on the print and nothing about where the scene's sky is. An earlier version
//! turned photos by the stamp "if the camera was level"; that turned many of them the wrong way, and a turn is saved into
//! the file, so "usually right" is not good enough.
//!
//! What can tell is the picture itself. So the only thing that turns a photo is the **AI helper** (optional, and only when
//! you ask for auto-rotate): a small copy of the photo is shown turned four ways in a 2x2 grid and the model picks the one
//! that looks right - people standing, sky and ceilings up, writing readable. Picking from four side-by-side views is far
//! more reliable for vision models than asking "how many degrees is this turned?". This is the only feature that shows the
//! AI the whole picture (shrunk to 320 px per view), so it runs only when you ask for it - and only when "Let auto-rotate
//! send whole photos to the AI" is on in Settings.
//!
//! * The AI must say it is SURE. An unsure answer, an answer that makes no sense, or no AI at all changes nothing: the photo
//!   is left as it is and the person is told why (turn it yourself with R).
//! * No answer is ruled out because of where the stamp lies - not even the half turn from it - because the stamp says
//!   nothing about the scene.

use super::{ask, json_block};
use crate::services::preview;
use crate::services::settings_store::AiSettings;
use ember_core::{upright_crop, Rect};
use image::{Rgb, RgbImage};

const TURNS: [u16; 4] = [0, 90, 180, 270];
const TILE: u32 = 320;
const GAP: u32 = 16;

/// What the person is told when auto-rotate cannot run because the AI is not available.
pub const NEEDS_AI: &str = "Auto-rotate needs the AI helper: the date stamp cannot tell which way up a photo is, because cameras are held sideways and upside down. Add an AI key in Settings (and leave \"Auto-rotate may show the AI the whole photo\" on), or turn the photo yourself with R.";

/// What the person is told when the AI answered but was not sure.
pub const UNSURE: &str = "The AI was not sure which way up this photo is, so it was left as it is. Turn it with R if it needs it.";

const PROMPT: &str = "This picture is a 2x2 grid showing the SAME photograph turned four different ways, \
separated by dark bars: 1 = top left, 2 = top right, 3 = bottom left, 4 = bottom right. \
Which one shows the scene the right way up - people and trees standing upright, sky, ceilings and lamps \
at the top, floor and ground at the bottom, any writing readable? Ignore small orange date digits in a corner. \
Reply with JSON only, no other text: {\"upright\": <1, 2, 3 or 4>, \"sure\": <true or false>}";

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

/// The turn to give the photo, from an answer: only a SURE answer turns it (`None` = leave it as it is).
pub fn turn_if_sure(answer: AiTurn) -> Option<u16> {
    if answer.sure {
        Some(answer.rotation)
    } else {
        None
    }
}

/// Ask the AI and decide: `Ok(Some(turn))` when it is sure, `Ok(None)` when it is not (leave the photo alone), and `Err` with
/// the reason when it could not be asked or answered nonsense. Blocking.
pub fn decide(img: &RgbImage, ai: &AiSettings) -> Result<Option<u16>, String> {
    Ok(turn_if_sure(ask_ai(img, ai)?))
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

    #[test]
    fn only_a_sure_answer_turns_a_photo_and_no_turn_is_ruled_out() {
        // sure: every one of the four turns is accepted, the half turn included - the stamp says nothing about the scene
        for t in TURNS {
            assert_eq!(turn_if_sure(AiTurn { rotation: t, sure: true }), Some(t), "turn {t}");
        }
        // not sure: nothing changes, whatever it guessed (even "leave it as it is" is just left as it is)
        for t in TURNS {
            assert_eq!(turn_if_sure(AiTurn { rotation: t, sure: false }), None, "turn {t}");
        }
    }

    #[test]
    fn the_messages_say_why_in_plain_words() {
        assert!(NEEDS_AI.contains("date stamp") && NEEDS_AI.contains("R"));
        assert!(UNSURE.contains("left as it is"));
    }
}
