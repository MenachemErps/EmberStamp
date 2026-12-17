//! Optional AI helper. For reading stamps it never sees the whole photo: it gets the stamp the
//! reader found - cut out, turned upright, contrast-boosted and enlarged, exactly what you see in
//! Review - and, when nothing was found, the corner strips where a stamp can be. [`orient`]
//! (auto-rotate) is the one feature that shows it a small copy of the whole photo, and only when
//! you ask.
//!
//! Several photos go in one request ([`read_batch`]): each crop is a separate image preceded by
//! a "Photo P, image K" line, and the model answers with a JSON array, one entry per photo.
//! A request carries at most [`MAX_IMAGES`] images. If the provider rejects a request (400 / 413 /
//! 422 - usually too many images or too large), it is split in half and retried, down to one
//! photo with fewer crops, so a picky model still gets an answer (at the cost of more calls).
//!
//! Every request that is really made - a batch that does not fit in one request makes several, and a rejected one is
//! sent again in pieces - can be counted against a limit ([`read_batch_limited`]): the scan's "AI call limit" is a limit on
//! requests, not on batches.

mod gemini;
mod openrouter;
pub mod orient;

use super::preview;
use super::settings_store::{AiProvider, AiSettings};
use crate::state::AiReading;
use ember_core::{date_parse, upright_crop, view_enhance, Analysis, EngineOptions, Reading, Rect, SearchWindow};
use image::{Rgb, RgbImage};
use serde_json::Value;
use std::time::Duration;

const STRIP_WIDTH: u32 = 1000;
/// Close-ups of found stamps shown per photo.
const MAX_STAMP_PANELS: usize = 2;
/// Most images in one request (many vision models refuse more).
pub const MAX_IMAGES: usize = 16;

/// What a reading's `error` is when the caller's allowance of requests (see [`read_batch_limited`]) ran out before the
/// photo could be asked. The caller puts its own wording in its place.
pub const CALL_LIMIT: &str = "the AI call limit was reached";

/// One piece of a request: some text or a JPEG (base64).
pub enum Part {
    Text(String),
    Jpeg(String),
}

/// The area around a found stamp, padded like the close-up in Review.
fn stamp_window(width: u32, height: u32, r: &Reading) -> SearchWindow {
    let short = r.stamp.w.min(r.stamp.h);
    let pad = (short as f32 * 0.9) as u32;
    let rect = Rect::new(
        r.stamp.x.saturating_sub(pad),
        r.stamp.y.saturating_sub(pad),
        r.stamp.w + 2 * pad,
        r.stamp.h + 2 * pad,
    )
    .clamp_to(width, height);
    SearchWindow { corner: r.corner, rect, rotation: r.rotation }
}

fn overlaps(a: Rect, b: Rect) -> bool {
    a.x < b.right() && b.x < a.right() && a.y < b.bottom() && b.y < a.bottom()
}

/// What to show the AI for one photo: close-ups of the stamp(s) the reader found first, then the
/// corner strips (always when `with_corners`, otherwise only when nothing was found).
pub fn panels_for(img: &RgbImage, analysis: Option<&Analysis>, fallback: &[SearchWindow], with_corners: bool) -> Vec<SearchWindow> {
    let mut out: Vec<SearchWindow> = Vec::new();
    if let Some(a) = analysis {
        for r in a.best.iter().chain(a.candidates.iter()) {
            if r.stamp.is_empty() {
                continue;
            }
            let w = stamp_window(img.width(), img.height(), r);
            if w.rect.is_empty() || out.iter().any(|o| overlaps(o.rect, w.rect)) {
                continue;
            }
            out.push(w);
            if out.len() >= MAX_STAMP_PANELS {
                break;
            }
        }
    }
    if with_corners || out.is_empty() {
        match analysis {
            Some(a) if !a.windows.is_empty() => out.extend(a.windows.iter().copied()),
            _ => out.extend(fallback.iter().copied()),
        }
    }
    out
}

/// One crop as the AI sees it: upright, contrast-boosted, small stamps enlarged up to 3x.
fn render(img: &RgbImage, w: &SearchWindow) -> RgbImage {
    let crop = view_enhance(&upright_crop(img, w.rect, w.rotation));
    let target = (crop.width() * 3).clamp(400, STRIP_WIDTH);
    preview::to_width(&crop, target)
}

/// JPEGs (base64) of the given crops.
pub fn encode_panels(img: &RgbImage, windows: &[SearchWindow]) -> Result<Vec<String>, String> {
    windows.iter().map(|w| preview::base64_jpeg(&render(img, w), 88)).collect()
}

fn prompt(photos: usize) -> String {
    format!(
        "You are reading the date that a film camera printed onto photographs. Below are crops from \
         {photos} scanned print(s). The line before each crop says which photo and which image it is \
         (for example \"Photo 2, image 1\"). Every crop is already turned upright and contrast-boosted. \
         The first images of a photo are usually close-ups of where a date stamp was found; later images \
         may be strips along the edges of the print.\n\n\
         A date stamp is a short row of digits drawn with LED segments (seven-segment dashes) or dots \
         (dot matrix), glowing orange, red, amber, yellow or yellow-green, sometimes faint or blurred. \
         Common layouts: 7 15 '98, 15 7 '98, '98 7 15 (the apostrophe marks the two-digit year); some \
         cameras print a four-digit year.\n\n\
         Read each stamp the way a careful person would and write every digit you can see. Use ? only \
         for a digit that is really not visible. Ignore everything that is not a date stamp.\n\n\
         Reply with a JSON array only, no other text, with exactly one object per photo in order:\n\
         [{{\"photo\": 1, \"image\": <number of the image showing the stamp, or 0 if there is none>, \
         \"text\": \"<the stamp exactly as printed, empty if none>\", \
         \"date\": \"<YYYY-MM-DD if every digit is readable, otherwise null>\"}}]"
    )
}

/// Pull the first {...} block out of a reply that may be wrapped in markdown.
pub(crate) fn json_block(reply: &str) -> Option<Value> {
    let start = reply.find('{')?;
    let end = reply.rfind('}')?;
    if end <= start {
        return None;
    }
    serde_json::from_str(&reply[start..=end]).ok()
}

/// The answer objects in a reply: a JSON array, or a single object.
fn json_items(reply: &str) -> Option<Vec<Value>> {
    if let (Some(s), Some(e)) = (reply.find('['), reply.rfind(']')) {
        if e > s {
            if let Ok(Value::Array(a)) = serde_json::from_str::<Value>(&reply[s..=e]) {
                return Some(a);
            }
        }
    }
    json_block(reply).map(|v| vec![v])
}

/// Turn one answer object into a reading. A `?` anywhere in the text means "not sure" and gives
/// no date.
fn interpret_value(v: &Value, windows: &[SearchWindow], opts: &EngineOptions) -> AiReading {
    let mut r = AiReading { raw: v.to_string().chars().take(400).collect(), ..Default::default() };
    let image = v.get("image").or_else(|| v.get("strip")).and_then(|s| s.as_u64()).map(|s| s as u32);
    r.strip = image;
    if let Some(s) = image {
        if s >= 1 && (s as usize) <= windows.len() {
            r.corner = Some(windows[s as usize - 1].corner);
        }
    }
    let text = v.get("text").and_then(|t| t.as_str()).map(|t| t.trim().to_string()).filter(|t| !t.is_empty());
    let model_date = v.get("date").and_then(|d| d.as_str()).map(|d| d.trim().to_string());
    r.text = text.clone();
    if image == Some(0) || text.as_deref().map_or(false, |t| t.contains('?')) {
        return r;
    }
    // Prefer our own parse of the text (it knows the year range and the order setting).
    let parsed = text.as_deref().map(|t| date_parse::parse(t, opts)).unwrap_or_default();
    let from_text = parsed.first().map(|c| c.date.format("%Y-%m-%d").to_string());
    let from_model = model_date.filter(|d| {
        chrono::NaiveDate::parse_from_str(d, "%Y-%m-%d")
            .map(|nd| {
                let y = chrono::Datelike::year(&nd);
                y >= opts.min_year && y <= opts.max_year
            })
            .unwrap_or(false)
    });
    r.date = match (from_text, from_model) {
        // The model's own date settles a day/month tie when the text allows it.
        (Some(_), Some(m)) if parsed.iter().any(|c| c.date.format("%Y-%m-%d").to_string() == m) => Some(m),
        (Some(t), _) => Some(t),
        (None, Some(m)) => Some(m),
        (None, None) => None,
    };
    r
}

/// Interpret a reply about one photo.
pub fn interpret(reply: &str, windows: &[SearchWindow], opts: &EngineOptions) -> AiReading {
    interpret_batch(reply, &[windows], opts).pop().unwrap_or_default()
}

/// Interpret a reply about several photos (`windows[i]` are the crops shown for photo i + 1).
pub fn interpret_batch(reply: &str, windows: &[&[SearchWindow]], opts: &EngineOptions) -> Vec<AiReading> {
    let n = windows.len();
    let Some(items) = json_items(reply) else {
        let raw: String = reply.chars().take(400).collect();
        return (0..n)
            .map(|_| AiReading { raw: raw.clone(), error: Some("the reply was not JSON".into()), ..Default::default() })
            .collect();
    };
    (0..n)
        .map(|i| {
            let by_number = items.iter().find(|v| v.get("photo").and_then(|p| p.as_u64()) == Some(i as u64 + 1));
            let has_numbers = items.iter().any(|v| v.get("photo").is_some());
            let item = by_number.or_else(|| if has_numbers { None } else { items.get(i) });
            match item {
                Some(v) => interpret_value(v, windows[i], opts),
                None => AiReading { error: Some("the AI did not answer for this photo".into()), ..Default::default() },
            }
        })
        .collect()
}

fn client() -> Result<reqwest::blocking::Client, String> {
    reqwest::blocking::Client::builder()
        .timeout(Duration::from_secs(180))
        .build()
        .map_err(|e| e.to_string())
}

fn provider_name(ai: &AiSettings) -> &'static str {
    match ai.provider {
        AiProvider::Gemini => "gemini",
        AiProvider::Openrouter => "openrouter",
    }
}

/// Send text and pictures to the configured model; returns its text reply. Blocking.
pub fn ask_parts(ai: &AiSettings, parts: &[Part]) -> Result<String, String> {
    let key = ai.key().ok_or_else(|| format!("no API key for {} - add one in Settings", provider_name(ai)))?;
    let http = client()?;
    let model = ai.model();
    match ai.provider {
        AiProvider::Gemini => gemini::ask(&http, &key, &model, parts),
        AiProvider::Openrouter => openrouter::ask(&http, &key, &model, parts),
    }
}

/// Send one picture and a question. Blocking.
pub fn ask(ai: &AiSettings, question: &str, picture: &RgbImage) -> Result<String, String> {
    let b64 = preview::base64_jpeg(picture, 88)?;
    ask_parts(ai, &[Part::Text(question.to_string()), Part::Jpeg(b64)])
}

/// One photo in a batch: the crops shown (for mapping answers back) and their JPEGs.
pub struct BatchPhoto<'a> {
    pub windows: &'a [SearchWindow],
    pub jpegs: &'a [String],
}

/// The provider refused the request itself (bad / too large), as opposed to a network or key
/// problem. Worth retrying smaller.
fn is_rejection(e: &str) -> bool {
    ["400 Bad Request", "413 Payload Too Large", "422 Unprocessable Entity"].iter().any(|c| e.contains(c))
}

/// One request. `allow` is asked first, and only when it says yes is anything sent: it is how a caller counts (and
/// limits) the requests that are really made. Not allowed gives [`CALL_LIMIT`], which is not a rejection, so nothing
/// is split and retried.
fn send(photos: &[BatchPhoto], ai: &AiSettings, opts: &EngineOptions, allow: &dyn Fn() -> bool) -> Result<Vec<AiReading>, String> {
    if !allow() {
        return Err(CALL_LIMIT.to_string());
    }
    let mut parts = vec![Part::Text(prompt(photos.len()))];
    for (i, p) in photos.iter().enumerate() {
        for (k, j) in p.jpegs.iter().take(MAX_IMAGES).enumerate() {
            parts.push(Part::Text(format!("Photo {}, image {}:", i + 1, k + 1)));
            parts.push(Part::Jpeg(j.clone()));
        }
    }
    let reply = ask_parts(ai, &parts)?;
    let wins: Vec<&[SearchWindow]> = photos.iter().map(|p| p.windows).collect();
    Ok(interpret_batch(&reply, &wins, opts))
}

/// Send, and on a rejection split: several photos in halves, one photo down to fewer crops
/// (the stamp close-ups come first, so they are kept). Every request asks `allow` first.
fn read_chunk(photos: &[BatchPhoto], ai: &AiSettings, opts: &EngineOptions, allow: &dyn Fn() -> bool) -> Vec<AiReading> {
    match send(photos, ai, opts, allow) {
        Ok(r) => r,
        Err(e) if is_rejection(&e) && photos.len() > 1 => {
            let mid = photos.len() / 2;
            let mut a = read_chunk(&photos[..mid], ai, opts, allow);
            a.extend(read_chunk(&photos[mid..], ai, opts, allow));
            a
        }
        Err(e) if is_rejection(&e) && photos.len() == 1 && photos[0].jpegs.len().min(MAX_IMAGES) > 1 => {
            let keep = (photos[0].jpegs.len().min(MAX_IMAGES) / 2).max(1);
            let smaller = BatchPhoto { windows: photos[0].windows, jpegs: &photos[0].jpegs[..keep] };
            read_chunk(std::slice::from_ref(&smaller), ai, opts, allow)
        }
        Err(e) => {
            let e = if is_rejection(&e) {
                format!("{e} - this model refused even a single image; pick a vision model in Settings")
            } else {
                e
            };
            photos.iter().map(|_| AiReading { error: Some(e.clone()), ..Default::default() }).collect()
        }
    }
}

/// Read the stamps of several photos. Blocking. Photos are grouped so no request carries more
/// than [`MAX_IMAGES`] images. Always returns one reading per photo, in order (with `error` set
/// when it failed). No limit on requests; see [`read_batch_limited`].
pub fn read_batch(photos: &[BatchPhoto], ai: &AiSettings, opts: &EngineOptions) -> Vec<AiReading> {
    read_batch_limited(photos, ai, opts, &|| true)
}

/// [`read_batch`] where every request that is really made first asks `allow` (which counts it, and says no once a limit
/// is used up). A photo whose request was not allowed gets [`CALL_LIMIT`] as its error. A batch makes one request per
/// [`MAX_IMAGES`] images, and one more for each piece when the provider rejects a request and it is sent again smaller.
pub fn read_batch_limited(photos: &[BatchPhoto], ai: &AiSettings, opts: &EngineOptions, allow: &dyn Fn() -> bool) -> Vec<AiReading> {
    let model = ai.model();
    let provider = provider_name(ai);
    let mut out = Vec::with_capacity(photos.len());
    let mut start = 0;
    while start < photos.len() {
        let mut end = start;
        let mut images = 0;
        while end < photos.len() {
            let n = photos[end].jpegs.len().min(MAX_IMAGES);
            if end > start && images + n > MAX_IMAGES {
                break;
            }
            images += n;
            end += 1;
        }
        out.extend(read_chunk(&photos[start..end], ai, opts, allow));
        start = end;
    }
    for r in out.iter_mut() {
        r.provider = provider.into();
        r.model = model.clone();
    }
    out
}

/// Ask the AI to read exactly these crops of one photo (e.g. your box, each way up). Blocking.
pub fn read_stamp(img: &RgbImage, windows: &[SearchWindow], ai: &AiSettings, opts: &EngineOptions) -> AiReading {
    if windows.is_empty() {
        return AiReading {
            provider: provider_name(ai).into(),
            model: ai.model(),
            error: Some("nothing to show the AI".into()),
            ..Default::default()
        };
    }
    match encode_panels(img, windows) {
        Ok(jpegs) => read_batch(&[BatchPhoto { windows, jpegs: &jpegs }], ai, opts).pop().unwrap_or_default(),
        Err(e) => AiReading { provider: provider_name(ai).into(), model: ai.model(), error: Some(e), ..Default::default() },
    }
}

/// Ask the AI about one photo: the found stamp close-ups, or the corner strips when the reader
/// found nothing. Blocking.
pub fn read_photo(img: &RgbImage, analysis: Option<&Analysis>, fallback: &[SearchWindow], ai: &AiSettings, opts: &EngineOptions) -> AiReading {
    let windows = panels_for(img, analysis, fallback, false);
    read_stamp(img, &windows, ai, opts)
}

/// A one-off call to check the key and model name work.
pub fn test_connection(ai: &AiSettings) -> Result<String, String> {
    let img = RgbImage::from_pixel(64, 32, Rgb([30, 30, 30]));
    let reply = ask(ai, "Reply with the single word OK.", &img)?;
    Ok(reply.chars().take(80).collect())
}

#[cfg(test)]
mod tests {
    use super::*;
    use ember_core::Corner;

    fn wins() -> Vec<SearchWindow> {
        vec![
            SearchWindow { corner: Corner::BottomRight, rect: Rect::new(0, 0, 10, 10), rotation: 0 },
            SearchWindow { corner: Corner::TopLeft, rect: Rect::new(0, 0, 10, 10), rotation: 180 },
        ]
    }

    #[test]
    fn reads_wrapped_json() {
        let r = interpret("```json\n{\"image\": 2, \"text\": \"'98 7 15\", \"date\": \"1998-07-15\"}\n```", &wins(), &EngineOptions::default());
        assert_eq!(r.date.as_deref(), Some("1998-07-15"));
        assert_eq!(r.corner, Some(Corner::TopLeft));
    }

    #[test]
    fn question_mark_means_no_date() {
        let r = interpret("{\"image\": 1, \"text\": \"'9? 7 15\", \"date\": \"1998-07-15\"}", &wins(), &EngineOptions::default());
        assert!(r.date.is_none());
    }

    #[test]
    fn none_found() {
        let r = interpret("[{\"photo\": 1, \"image\": 0, \"text\": \"\", \"date\": null}]", &wins(), &EngineOptions::default());
        assert!(r.date.is_none());
    }

    #[test]
    fn batch_answers_map_to_their_photos() {
        let w = wins();
        let reply = "```json\n[{\"photo\": 2, \"image\": 1, \"text\": \"3 9 '00\", \"date\": \"2000-03-09\"},\
                     {\"photo\": 1, \"image\": 2, \"text\": \"2 18 '99\", \"date\": null}]\n```";
        let rs = interpret_batch(reply, &[&w, &w, &w], &EngineOptions::default());
        assert_eq!(rs.len(), 3);
        assert_eq!(rs[0].date.as_deref(), Some("1999-02-18"));
        assert_eq!(rs[0].corner, Some(Corner::TopLeft));
        assert_eq!(rs[1].date.as_deref(), Some("2000-03-09"));
        assert!(rs[2].error.is_some());
    }

    #[test]
    fn rejections_are_recognised() {
        assert!(is_rejection("OpenRouter said 422 Unprocessable Entity: Provider returned error"));
        assert!(is_rejection("OpenRouter said 400 Bad Request: too many images"));
        assert!(!is_rejection("OpenRouter said 401 Unauthorized: bad key"));
        assert!(!is_rejection("could not reach OpenRouter: timeout"));
        // running out of the allowance is not a rejection: nothing is split and sent again
        assert!(!is_rejection(CALL_LIMIT));
    }

    /// A batch whose photos do not fit in one request makes several, and each asks the allowance first: with an allowance
    /// that says no, nothing is sent (this test never reaches the network) and every photo says why.
    #[test]
    fn every_request_asks_the_allowance_and_a_refused_one_is_not_sent() {
        use std::cell::Cell;
        let w = wins();
        // 16 crops is the most one request carries, so three such photos cannot share a request: three requests
        let jpegs: Vec<String> = (0..MAX_IMAGES).map(|_| "x".to_string()).collect();
        let photos: Vec<BatchPhoto> = (0..3).map(|_| BatchPhoto { windows: &w, jpegs: &jpegs }).collect();
        let asked = Cell::new(0u32);
        let allow = || {
            asked.set(asked.get() + 1);
            false
        };
        let ai = crate::services::settings_store::Settings::default().ai;
        let out = read_batch_limited(&photos, &ai, &EngineOptions::default(), &allow);
        assert_eq!(asked.get(), 3, "one ask for each request the batch needs");
        assert_eq!(out.len(), 3, "one answer for every photo");
        assert!(out.iter().all(|r| r.error.as_deref() == Some(CALL_LIMIT)), "{:?}", out.iter().map(|r| r.error.clone()).collect::<Vec<_>>());
    }

    #[test]
    fn found_stamp_comes_first_then_corners() {
        let img = RgbImage::new(600, 400);
        let mut a = ember_core::analyze_image(&img, &EngineOptions::default());
        let r = Reading {
            text: "3 9 '00".into(),
            date: None,
            order: None,
            alternatives: vec![],
            confidence: 0.5,
            strength: 1.0,
            corner: Corner::BottomRight,
            stamp: Rect::new(400, 360, 120, 20),
            rotation: 0,
        };
        a.best = Some(r.clone());
        a.candidates = vec![r];
        let only = panels_for(&img, Some(&a), &[], false);
        assert_eq!(only.len(), 1);
        assert!(overlaps(only[0].rect, Rect::new(400, 360, 120, 20)));
        let all = panels_for(&img, Some(&a), &[], true);
        assert_eq!(all.len(), 1 + a.windows.len());
    }
}

/// An HTTPS endpoint from its host labels and path.
///
/// Built from parts on purpose: the tool chain used to push this repo rewrites literal
/// scheme-colon-slash-slash-host strings, which silently broke these URLs once. Keep URLs out of literals.
pub(crate) fn endpoint(host_labels: &[&str], path: &str) -> String {
    format!("{}{}{}{}", "https", ":/", "/", host_labels.join(".")) + path
}

#[cfg(test)]
mod endpoint_tests {
    #[test]
    fn builds_https_urls() {
        let u = super::endpoint(&["openrouter", "ai"], "/api/v1/chat/completions");
        assert!(u.starts_with("https"));
        assert!(u.ends_with("openrouter.ai/api/v1/chat/completions"));
        assert_eq!(u.matches('/').count(), 2 + 4);
    }
}
