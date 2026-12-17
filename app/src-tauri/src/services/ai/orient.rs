//! Scene-based auto-rotate. A date stamp is aligned to the film frame, not necessarily the scene.
//! Only a sure AI answer can rotate the photo. The whole-photo sharing switch is checked here,
//! at the point where a preview would be sent, regardless of what the caller requests.

use super::{ask, json_block};
use crate::services::preview;
use crate::services::settings_store::AiSettings;
use ember_core::{upright_crop, Rect};
use image::{Rgb, RgbImage};

const TURNS: [u16; 4] = [0, 90, 180, 270];
const TILE: u32 = 320;
const GAP: u32 = 16;

pub const NEEDS_AI: &str = "Auto-rotate needs the AI helper: the date stamp cannot tell which way up a photo is, because cameras are held sideways and upside down. Add an AI key in Settings (and leave \"Auto-rotate may show the AI the whole photo\" on), or turn the photo yourself with R.";
pub const UNSURE: &str = "The AI was not sure which way up this photo is, so it was left as it is. Turn it with R if it needs it.";
const SHARING_OFF: &str = "Auto-rotate did not send the photo: whole-photo AI sharing is off. Turn it yourself with R, or enable whole-photo sharing in Settings.";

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

/// Check permission before creating or sending the preview. The injectable sender lets the test
/// prove that the disabled path never calls a provider, without using a real key or photo.
fn ask_with(
    img: &RgbImage,
    ai: &AiSettings,
    send: impl FnOnce(&AiSettings, &str, &RgbImage) -> Result<String, String>,
) -> Result<AiTurn, String> {
    if !ai.rotate_with_ai {
        return Err(SHARING_OFF.into());
    }
    let reply = send(ai, PROMPT, &grid(img))?;
    parse(&reply).ok_or_else(|| "The AI did not return a valid orientation. The photo was left as it is.".into())
}

/// Ask the configured model which way up the photo goes. Blocking.
pub fn ask_ai(img: &RgbImage, ai: &AiSettings) -> Result<AiTurn, String> {
    ask_with(img, ai, ask)
}

/// Only a sure answer turns the photo (`None` = leave it as it is).
pub fn turn_if_sure(answer: AiTurn) -> Option<u16> {
    answer.sure.then_some(answer.rotation)
}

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
        for t in TURNS {
            assert_eq!(turn_if_sure(AiTurn { rotation: t, sure: true }), Some(t));
            assert_eq!(turn_if_sure(AiTurn { rotation: t, sure: false }), None);
        }
    }

    #[test]
    fn the_messages_say_why_in_plain_words() {
        assert!(NEEDS_AI.contains("date stamp") && NEEDS_AI.contains("R"));
        assert!(UNSURE.contains("left as it is"));
    }

    #[test]
    fn sharing_off_never_calls_the_provider_even_with_a_key() {
        let ai = AiSettings { rotate_with_ai: false, gemini_key: "test-key".into(), ..AiSettings::default() };
        let img = RgbImage::new(16, 16);
        let result = ask_with(&img, &ai, |_, _, _| panic!("provider called with sharing off"));
        assert_eq!(result.err().as_deref(), Some(SHARING_OFF));
        assert_eq!(decide(&img, &ai), Err(SHARING_OFF.into()));
    }

    #[test]
    fn sharing_on_sends_a_preview_and_rejects_an_invalid_answer() {
        let ai = AiSettings { rotate_with_ai: true, ..AiSettings::default() };
        let img = RgbImage::new(16, 16);
        let answer = ask_with(&img, &ai, |_, _, preview| {
            assert_eq!(preview.dimensions(), (656, 656));
            Ok(r#"{"upright":3,"sure":true}"#.into())
        }).unwrap();
        assert_eq!(turn_if_sure(answer), Some(180));
        assert!(ask_with(&img, &ai, |_, _, _| Ok("not JSON".into())).is_err());
    }
}
