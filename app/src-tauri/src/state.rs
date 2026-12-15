//! Everything the app keeps in memory while it runs.

use crate::services::settings_store::Settings;
use ember_core::{Analysis, Corner, StampSpot};
use image::RgbImage;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU32};
use std::sync::{Arc, Mutex};

/// Where the photo's date came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DateSource {
    None,
    /// The local stamp reader.
    Stamp,
    /// The AI helper only.
    Ai,
    /// The stamp reader and the AI helper agree.
    StampAi,
    /// Typed or confirmed by you.
    Manual,
}

/// Who decided which way up the photo goes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum RotationSource {
    /// Not decided - shown as scanned.
    #[default]
    None,
    /// You turned it. Auto-rotate never changes it again.
    Manual,
    /// From the way the date stamp reads.
    Stamp,
    /// The AI looked at the picture.
    Ai,
}

/// Where a photo stands in review.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ReviewStatus {
    Pending,
    /// Read with confidence - no need to look.
    Ok,
    /// Please look.
    Check,
    /// Nothing that looks like a stamp.
    NoStamp,
    /// You confirmed or typed the date.
    Confirmed,
    /// You chose to leave it without a date.
    Skipped,
    Error,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct AiReading {
    pub provider: String,
    pub model: String,
    /// Which strip the model said holds the stamp (1-based, 0 = none).
    pub strip: Option<u32>,
    pub corner: Option<Corner>,
    pub text: Option<String>,
    pub date: Option<String>,
    pub raw: String,
    pub error: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PhotoRecord {
    pub id: usize,
    pub path: String,
    pub name: String,
    pub analysis: Option<Analysis>,
    pub ai: Option<AiReading>,
    /// The date that will be saved (`YYYY-MM-DD`).
    pub date: Option<String>,
    pub source: DateSource,
    pub status: ReviewStatus,
    /// Clockwise turn to view the photo upright (saved as EXIF orientation).
    pub rotation: u16,
    /// Who set `rotation`.
    #[serde(default)]
    pub rotation_by: RotationSource,
    pub exported_to: Option<String>,
    pub error: Option<String>,
    /// The name of the brightened variant when this photo's date came only from a brightened copy of the
    /// stamp box (the optional "brightened read", see `ember_core::enhance`). Such a date always waits for
    /// a check; it is cleared whenever a normal reading replaces it.
    #[serde(default)]
    pub enhanced: Option<String>,
    /// How many neighbouring photos independently say the same date (see `services/consensus.rs`).
    #[serde(default)]
    pub support: u32,
    /// For a photo with no readable date between two that agree: the date they share (`YYYY-MM-DD`). Only a
    /// suggestion - `date` stays empty until you use it.
    #[serde(default)]
    pub suggested: Option<String>,
    /// True when `date` is the day/month swap of the reader's first choice, taken because the neighbours have it.
    #[serde(default)]
    pub swapped: bool,
    /// True when the neighbours' stamp texts helped read this photo (a second read with hints). Such a date
    /// always waits for a check.
    #[serde(default)]
    pub hinted: bool,
    /// A line to show under the date: why there is no date when the reader saw one outside the year range.
    #[serde(default)]
    pub note: Option<String>,
}

impl PhotoRecord {
    pub fn new(id: usize, path: PathBuf) -> Self {
        let name = path.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
        PhotoRecord {
            id,
            path: path.to_string_lossy().to_string(),
            name,
            analysis: None,
            ai: None,
            date: None,
            source: DateSource::None,
            status: ReviewStatus::Pending,
            rotation: 0,
            rotation_by: RotationSource::None,
            exported_to: None,
            error: None,
            enhanced: None,
            support: 0,
            suggested: None,
            swapped: false,
            hinted: false,
            note: None,
        }
    }
}

/// The file the remembered stamp spots live in. They are kept apart from the settings file on purpose:
/// the settings screen saves its whole copy of the settings whenever anything changes, and a copy that
/// was loaded before a spot was learned would otherwise wipe it.
const SPOTS_FILE: &str = "spots.json";

/// Decoded scans kept for Review: at most this many...
const CACHE_MAX: usize = 4;
/// ...and at most about this much memory. A 4x6 scanned at 1200 dpi is over 100 MB decoded, so four
/// of those alone were close to half a gigabyte. The photo on screen is always kept.
const CACHE_BYTES: usize = 300 * 1024 * 1024;

fn load_spots(dir: &Path) -> Vec<StampSpot> {
    std::fs::read_to_string(dir.join(SPOTS_FILE))
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_default()
}

pub struct AppState {
    pub config_dir: PathBuf,
    pub settings: Mutex<Settings>,
    /// Remembered stamp spots (see [`SPOTS_FILE`]). [`AppState::settings`] puts them into the engine options.
    pub spots: Mutex<Vec<StampSpot>>,
    pub records: Mutex<Vec<PhotoRecord>>,
    pub scanning: AtomicBool,
    pub cancel: AtomicBool,
    pub ai_calls: AtomicU32,
    /// A few recently decoded scans, so moving around in Review is quick (see [`CACHE_BYTES`]).
    pub image_cache: Mutex<Vec<(usize, Arc<RgbImage>)>>,
}

impl AppState {
    pub fn load(config_dir: PathBuf) -> Self {
        let settings = Settings::load(&config_dir);
        let spots = load_spots(&config_dir);
        AppState {
            config_dir,
            settings: Mutex::new(settings),
            spots: Mutex::new(spots),
            records: Mutex::new(Vec::new()),
            scanning: AtomicBool::new(false),
            cancel: AtomicBool::new(false),
            ai_calls: AtomicU32::new(0),
            image_cache: Mutex::new(Vec::new()),
        }
    }

    /// The settings, with the remembered stamp spots filled in.
    pub fn settings(&self) -> Settings {
        let mut s = self.settings.lock().map(|s| s.clone()).unwrap_or_default();
        s.engine.spots = self.spots();
        s
    }

    pub fn spots(&self) -> Vec<StampSpot> {
        self.spots.lock().map(|s| s.clone()).unwrap_or_default()
    }

    /// Replace the remembered spots and save them. Written to a temporary name first, so a crash can
    /// never leave half a file.
    pub fn set_spots(&self, spots: Vec<StampSpot>) -> Result<(), String> {
        std::fs::create_dir_all(&self.config_dir).map_err(|e| format!("could not save the spots: {e}"))?;
        let json = serde_json::to_string_pretty(&spots).map_err(|e| e.to_string())?;
        let path = self.config_dir.join(SPOTS_FILE);
        let tmp = self.config_dir.join(format!("{SPOTS_FILE}.tmp"));
        std::fs::write(&tmp, json).map_err(|e| format!("could not save the spots: {e}"))?;
        std::fs::rename(&tmp, &path).map_err(|e| format!("could not save the spots: {e}"))?;
        if let Ok(mut s) = self.spots.lock() {
            *s = spots;
        }
        Ok(())
    }

    pub fn record(&self, id: usize) -> Result<PhotoRecord, String> {
        let recs = self.records.lock().map_err(|_| "busy".to_string())?;
        recs.get(id).cloned().ok_or_else(|| format!("no photo #{id}"))
    }

    pub fn update_record<F: FnOnce(&mut PhotoRecord)>(&self, id: usize, f: F) -> Result<PhotoRecord, String> {
        let mut recs = self.records.lock().map_err(|_| "busy".to_string())?;
        let r = recs.get_mut(id).ok_or_else(|| format!("no photo #{id}"))?;
        f(r);
        Ok(r.clone())
    }

    /// Decode a scan (or take it from the cache).
    pub fn image(&self, id: usize) -> Result<Arc<RgbImage>, String> {
        if let Ok(cache) = self.image_cache.lock() {
            if let Some((_, img)) = cache.iter().find(|(i, _)| *i == id) {
                return Ok(img.clone());
            }
        }
        let rec = self.record(id)?;
        let img = Arc::new(ember_core::load_rgb(std::path::Path::new(&rec.path)).map_err(|e| e.to_string())?);
        if let Ok(mut cache) = self.image_cache.lock() {
            cache.retain(|(i, _)| *i != id);
            cache.push((id, img.clone()));
            let bytes = |c: &Vec<(usize, Arc<RgbImage>)>| c.iter().map(|(_, im)| im.as_raw().len()).sum::<usize>();
            while cache.len() > 1 && (cache.len() > CACHE_MAX || bytes(&cache) > CACHE_BYTES) {
                cache.remove(0);
            }
        }
        Ok(img)
    }
}
