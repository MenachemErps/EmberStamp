//! Plain data types shared by the engine and the app. Everything here is `serde` friendly and
//! uses camelCase on the wire so the TypeScript side can mirror it one-to-one.

use serde::{Deserialize, Serialize};

/// Axis-aligned rectangle in pixel coordinates of the full scan.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct Rect {
    pub x: u32,
    pub y: u32,
    pub w: u32,
    pub h: u32,
}

impl Rect {
    pub fn new(x: u32, y: u32, w: u32, h: u32) -> Self {
        Rect { x, y, w, h }
    }
    pub fn right(&self) -> u32 {
        self.x + self.w
    }
    pub fn bottom(&self) -> u32 {
        self.y + self.h
    }
    pub fn area(&self) -> u64 {
        self.w as u64 * self.h as u64
    }
    pub fn is_empty(&self) -> bool {
        self.w == 0 || self.h == 0
    }
    /// Clip the rectangle so it lies inside an image of `width` x `height`.
    pub fn clamp_to(&self, width: u32, height: u32) -> Rect {
        let x = self.x.min(width);
        let y = self.y.min(height);
        let r = self.right().min(width);
        let b = self.bottom().min(height);
        Rect::new(x, y, r.saturating_sub(x), b.saturating_sub(y))
    }
}

/// Normalise any angle to one of 0, 90, 180, 270 (clockwise degrees).
pub fn norm_rotation(deg: i32) -> u16 {
    let d = ((deg % 360) + 360) % 360;
    let snapped = ((d + 45) / 90 * 90) % 360;
    snapped as u16
}

/// Where on the print a search window sits. For a landscape print the long edges are top and
/// bottom; for a portrait print they are left and right. The first word is the edge, the second
/// the end of that edge.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Corner {
    BottomRight,
    BottomLeft,
    TopLeft,
    TopRight,
    LeftBottom,
    LeftTop,
    RightTop,
    RightBottom,
    /// A box the user drew.
    Custom,
}

/// A region of the scan that is searched for a stamp, plus the clockwise turn that makes text
/// printed there (facing outward) read normally.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SearchWindow {
    pub corner: Corner,
    pub rect: Rect,
    pub rotation: u16,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum DateOrder {
    /// Year marked by the apostrophe; month/day order decided by validity, US order on a tie.
    #[default]
    Auto,
    Mdy,
    Dmy,
    Ymd,
}

/// Where a camera prints its date: a box on the **upright** print (turned so the stamp's text reads
/// normally), as fractions of that print. See `spot.rs`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct StampSpot {
    pub name: String,
    pub enabled: bool,
    /// Left edge, as a share of the upright print's width.
    pub x: f32,
    /// Top edge, as a share of the upright print's height.
    pub y: f32,
    /// Width (along the text), as a share of the upright print's width.
    pub w: f32,
    /// Height (the digits' height), as a share of the upright print's height.
    pub h: f32,
    /// Width / height of the upright print when the spot was made (1.5 for a 4x6).
    pub aspect: f32,
    /// How many photos it was learned from (0 = marked by hand).
    pub samples: u32,
}

impl Default for StampSpot {
    fn default() -> Self {
        StampSpot { name: String::new(), enabled: true, x: 0.0, y: 0.0, w: 0.0, h: 0.0, aspect: 1.5, samples: 0 }
    }
}

/// What to do with remembered spots.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum SpotMode {
    /// Ignore them.
    Off,
    /// Read them hard first; search everywhere only when they give nothing convincing.
    #[default]
    Prefer,
    /// Read only them.
    Only,
}

/// How hard a remembered spot is read.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum SpotEffort {
    /// A couple of cuts (about 3 reads).
    Normal,
    /// About 19 reads per spot.
    #[default]
    Hard,
    /// About 51 reads per spot.
    Max,
}

/// The optional brightened read (see `enhance.rs` and `boost.rs`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum EnhanceMode {
    /// Never (default). With this, nothing about a read differs from before the feature existed.
    #[default]
    Off,
    /// Only when the normal read of a box gave no date or an unsure one: read a brightened copy of that
    /// box too and offer what it finds for review. It is never accepted on its own.
    Fallback,
}

/// Tunables for the engine. All sizes are fractions so they work at any scan resolution.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct EngineOptions {
    /// Length of a search window along the long edge, as a fraction of the long side.
    pub window_length: f32,
    /// Depth of a search window into the print, as a fraction of the short side.
    pub window_depth: f32,
    /// Typical digit height as a fraction of the print's long side.
    pub digit_height: f32,
    pub min_year: i32,
    pub max_year: i32,
    pub date_order: DateOrder,
    /// A reading at or above this confidence (0-1) with a valid date is marked `ok`.
    pub accept_confidence: f32,
    /// Prints are standard 4x6 with the stamp near a corner. When false, the whole border of the
    /// print is searched (every edge, full length).
    pub print_layout: bool,
    /// Where the camera prints its date, remembered from stamps you marked or confirmed. The app keeps
    /// these in their own file; whatever the settings screen sends back is ignored.
    pub spots: Vec<StampSpot>,
    pub spot_mode: SpotMode,
    pub spot_effort: SpotEffort,
    /// The optional brightened read for faint stamps. Off unless switched on in Settings.
    pub enhance: EnhanceMode,
    /// What the stamps of the photos next to this one say (for example `6 17 '03`), one text per
    /// neighbour. The app sets it for one photo at a time, when it re-reads a photo it was unsure of: a
    /// roll is mostly shot on a few days, so a reading that is close to a neighbour's date is a little more
    /// likely than one that is not (see `constrain`). Never saved to or loaded from settings.
    #[serde(skip)]
    pub date_hints: Vec<String>,
}

impl Default for EngineOptions {
    fn default() -> Self {
        EngineOptions {
            window_length: 0.45,
            window_depth: 0.16,
            digit_height: 0.02,
            min_year: 1975,
            max_year: 2015,
            date_order: DateOrder::Auto,
            accept_confidence: 0.6,
            print_layout: true,
            spots: Vec::new(),
            spot_mode: SpotMode::Prefer,
            spot_effort: SpotEffort::Hard,
            enhance: EnhanceMode::Off,
            date_hints: Vec::new(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Status {
    /// A date was read with enough confidence.
    Ok,
    /// Something was read but a person should look.
    Check,
    /// No stamp-like row was found.
    NoStamp,
}

/// One reading of one candidate row.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Reading {
    /// Characters as read, e.g. `'98 7 15`.
    pub text: String,
    /// ISO date (`YYYY-MM-DD`) if the text parses as a valid date.
    pub date: Option<String>,
    /// Which order was used, e.g. `YMD`.
    pub order: Option<String>,
    /// Other dates the same text could mean (e.g. day/month swapped).
    pub alternatives: Vec<String>,
    /// 0-1, from the digit template matches.
    pub confidence: f32,
    /// How strongly the row glows compared with the other candidates (0-1).
    pub strength: f32,
    pub corner: Corner,
    /// The stamp row in full-scan pixel coordinates.
    pub stamp: Rect,
    /// Clockwise turn that makes the stamp read normally.
    pub rotation: u16,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Analysis {
    pub width: u32,
    pub height: u32,
    pub print_rect: Rect,
    pub windows: Vec<SearchWindow>,
    pub best: Option<Reading>,
    /// Every candidate, best first (at most a handful).
    pub candidates: Vec<Reading>,
    pub status: Status,
    pub elapsed_ms: u64,
}

#[derive(Debug)]
pub enum EngineError {
    Io(std::io::Error),
    Image(image::ImageError),
    Unsupported(String),
}

impl std::fmt::Display for EngineError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            EngineError::Io(e) => write!(f, "file error: {e}"),
            EngineError::Image(e) => write!(f, "image error: {e}"),
            EngineError::Unsupported(s) => write!(f, "{s}"),
        }
    }
}

impl std::error::Error for EngineError {}

impl From<std::io::Error> for EngineError {
    fn from(e: std::io::Error) -> Self {
        EngineError::Io(e)
    }
}

impl From<image::ImageError> for EngineError {
    fn from(e: image::ImageError) -> Self {
        EngineError::Image(e)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rotation_normalises() {
        assert_eq!(norm_rotation(0), 0);
        assert_eq!(norm_rotation(-90), 270);
        assert_eq!(norm_rotation(450), 90);
        assert_eq!(norm_rotation(181), 180);
    }

    #[test]
    fn rect_clamps() {
        let r = Rect::new(90, 90, 50, 50).clamp_to(100, 120);
        // 90+50 is clipped to 100 wide and 120 tall.
        assert_eq!(r, Rect::new(90, 90, 10, 30));
    }

    #[test]
    fn old_settings_without_spots_still_load() {
        let o: EngineOptions = serde_json::from_str(r#"{"windowLength":0.5,"printLayout":false}"#).unwrap();
        assert!(o.spots.is_empty());
        assert_eq!(o.spot_mode, SpotMode::Prefer);
        assert_eq!(o.spot_effort, SpotEffort::Hard);
        assert_eq!(o.window_length, 0.5);
        assert!(!o.print_layout);
    }

    #[test]
    fn spots_travel_as_camel_case_and_lowercase_words() {
        let o = EngineOptions {
            spots: vec![StampSpot { name: "a".into(), x: 0.8, y: 0.9, w: 0.12, h: 0.04, ..Default::default() }],
            spot_mode: SpotMode::Only,
            spot_effort: SpotEffort::Max,
            ..Default::default()
        };
        let j = serde_json::to_string(&o).unwrap();
        assert!(j.contains("\"spotMode\":\"only\"") && j.contains("\"spotEffort\":\"max\""), "{j}");
        let back: EngineOptions = serde_json::from_str(&j).unwrap();
        assert_eq!(back.spots, o.spots);
    }

    #[test]
    fn the_brightened_read_is_off_by_default_and_old_settings_load_as_off() {
        assert_eq!(EngineOptions::default().enhance, EnhanceMode::Off);
        let old: EngineOptions =
            serde_json::from_str(r#"{"windowLength":0.5,"spotMode":"only","spotEffort":"max"}"#).unwrap();
        assert_eq!(old.enhance, EnhanceMode::Off);
        // A whole settings file from before the option existed.
        let older: EngineOptions = serde_json::from_str("{}").unwrap();
        assert_eq!(older.enhance, EnhanceMode::Off);
    }

    #[test]
    fn the_brightened_read_travels_as_a_snake_case_word() {
        let on = EngineOptions { enhance: EnhanceMode::Fallback, ..Default::default() };
        let j = serde_json::to_string(&on).unwrap();
        assert!(j.contains("\"enhance\":\"fallback\""), "{j}");
        let back: EngineOptions = serde_json::from_str(&j).unwrap();
        assert_eq!(back.enhance, EnhanceMode::Fallback);
        assert!(serde_json::to_string(&EngineOptions::default()).unwrap().contains("\"enhance\":\"off\""));
    }

    #[test]
    fn a_reading_from_before_the_brightened_read_still_loads() {
        let r: Reading = serde_json::from_str(
            r#"{"text":"7 15 '98","date":"1998-07-15","order":"MDY","alternatives":[],"confidence":0.9,"strength":1.0,"corner":"bottom-right","stamp":{"x":1,"y":2,"w":30,"h":6},"rotation":0}"#,
        )
        .unwrap();
        assert_eq!(r.date.as_deref(), Some("1998-07-15"));
    }

    #[test]
    fn neighbour_hints_are_never_saved_or_loaded() {
        let with = EngineOptions { date_hints: vec!["6 17 '03".to_string()], ..Default::default() };
        let j = serde_json::to_string(&with).unwrap();
        assert!(!j.contains("dateHints") && !j.contains("date_hints"), "{j}");
        // Even if a file says so, they start empty.
        let loaded: EngineOptions = serde_json::from_str(r#"{"dateHints":["1 1 '01"]}"#).unwrap();
        assert!(loaded.date_hints.is_empty());
        assert!(EngineOptions::default().date_hints.is_empty());
    }
}
