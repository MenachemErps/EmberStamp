//! Everything the app keeps in memory while it runs.

use crate::services::saved_work;
use crate::services::settings_store::Settings;
use ember_core::{Analysis, Corner, StampSpot};
use image::RgbImage;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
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
    /// Why this photo is waiting in Review, in the engine's own words (the same sentence the log's `verdict:` line has),
    /// for the stamp panel to show. Set by the scan when the photo is "check"; dropped as soon as a later change replaces
    /// the reading it explains (see [`AppState::update_record`]), so it is never about a reading that is no longer the best.
    #[serde(default)]
    pub why: Option<String>,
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
            why: None,
        }
    }
}

/// What identifies the reading a photo's [`why`](PhotoRecord::why) explains: what the best reading says, how sure it is
/// and where its box is.
fn reading_id(r: &PhotoRecord) -> Option<(String, Option<String>, u32, ember_core::Rect)> {
    r.analysis.as_ref().and_then(|a| a.best.as_ref()).map(|b| (b.text.clone(), b.date.clone(), b.confidence.to_bits(), b.stamp))
}

/// The file the remembered stamp spots live in. They are kept apart from the settings file on purpose:
/// the settings screen saves its whole copy of the settings whenever anything changes, and a copy that
/// was loaded before a spot was learned would otherwise wipe it.
const SPOTS_FILE: &str = "spots.json";

/// Decoded scans kept for Review: at most this many...
const CACHE_MAX: usize = 4;
/// ...and at most about this much memory. A 4x6 scanned at 1200 dpi is over 100 MB decoded, so four
/// of those alone were close to half a gigabyte. The photo on screen is the one used last, so it is the one kept.
const CACHE_BYTES: usize = 300 * 1024 * 1024;

/// One writer of the spots file at a time, and each with its own temporary name.
static SPOTS_WRITE: Mutex<()> = Mutex::new(());
static SPOTS_TMP: AtomicU64 = AtomicU64::new(0);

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
    /// A few recently decoded scans, so moving around in Review is quick (see [`CACHE_BYTES`]). Least recently
    /// used first.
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
    /// never leave half a file; two saves at once take turns and never share a temporary file.
    pub fn set_spots(&self, spots: Vec<StampSpot>) -> Result<(), String> {
        let _turn = SPOTS_WRITE.lock().unwrap_or_else(|e| e.into_inner());
        std::fs::create_dir_all(&self.config_dir).map_err(|e| format!("could not save the spots: {e}"))?;
        let json = serde_json::to_string_pretty(&spots).map_err(|e| e.to_string())?;
        let path = self.config_dir.join(SPOTS_FILE);
        let n = SPOTS_TMP.fetch_add(1, Ordering::SeqCst);
        let tmp = self.config_dir.join(format!("{SPOTS_FILE}.{}-{n}.tmp", std::process::id()));
        if let Err(e) = std::fs::write(&tmp, json) {
            let _ = std::fs::remove_file(&tmp);
            return Err(format!("could not save the spots: {e}"));
        }
        if let Err(e) = std::fs::rename(&tmp, &path) {
            let _ = std::fs::remove_file(&tmp);
            return Err(format!("could not save the spots: {e}"));
        }
        if let Ok(mut s) = self.spots.lock() {
            *s = spots;
        }
        Ok(())
    }

    pub fn record(&self, id: usize) -> Result<PhotoRecord, String> {
        let recs = self.records.lock().map_err(|_| "busy".to_string())?;
        recs.get(id).cloned().ok_or_else(|| format!("no photo #{id}"))
    }

    /// Change one photo. Every change to a photo goes through here (or [`update_record_if`](Self::update_record_if)), so
    /// this is also where your decisions are remembered (see `services/saved_work.rs`): when what the change did to the photo
    /// was to change YOUR decision about it (a date confirmed, a photo left undated, a turn, one of those undone), a line is
    /// written. A change that is not a decision - a reading, an export - writes nothing.
    ///
    /// It is also where a photo's [`why`](PhotoRecord::why) is kept honest: when a change replaces the reading the reason
    /// explains (a box you drew, a second read with the neighbours' help) and did not set a new reason itself, the old one
    /// is dropped rather than left describing a reading that is gone.
    pub fn update_record<F: FnOnce(&mut PhotoRecord)>(&self, id: usize, f: F) -> Result<PhotoRecord, String> {
        let (out, changed) = {
            let mut recs = self.records.lock().map_err(|_| "busy".to_string())?;
            let r = recs.get_mut(id).ok_or_else(|| format!("no photo #{id}"))?;
            let before = saved_work::decision_of(r);
            let (why_before, reading_before) = (r.why.clone(), reading_id(r));
            f(r);
            if r.why == why_before && reading_id(r) != reading_before {
                r.why = None;
            }
            let changed = saved_work::decision_of(r) != before;
            (r.clone(), changed)
        };
        if changed {
            saved_work::record(&self.config_dir, &out);
        }
        Ok(out)
    }

    /// [`update_record`](Self::update_record) for a job that takes a while (a read with the AI, a turn of every photo):
    /// it only writes when photo number `id` is still the file `path`. Reading a new folder replaces the whole list, and
    /// a job that started before that must not write its answer onto whatever photo now has that number.
    pub fn update_record_if<F: FnOnce(&mut PhotoRecord)>(&self, id: usize, path: &str, f: F) -> Result<PhotoRecord, String> {
        let (out, changed) = {
            let mut recs = self.records.lock().map_err(|_| "busy".to_string())?;
            let r = recs.get_mut(id).ok_or_else(|| format!("no photo #{id}"))?;
            if r.path != path {
                return Err("the photos were replaced while this was being read".to_string());
            }
            let before = saved_work::decision_of(r);
            let (why_before, reading_before) = (r.why.clone(), reading_id(r));
            f(r);
            if r.why == why_before && reading_id(r) != reading_before {
                r.why = None;
            }
            let changed = saved_work::decision_of(r) != before;
            (r.clone(), changed)
        };
        if changed {
            saved_work::record(&self.config_dir, &out);
        }
        Ok(out)
    }

    /// Decode a scan (or take it from the cache). The one used last is kept longest.
    pub fn image(&self, id: usize) -> Result<Arc<RgbImage>, String> {
        if let Ok(mut cache) = self.image_cache.lock() {
            if let Some(at) = cache.iter().position(|(i, _)| *i == id) {
                // a hit moves to the back, so it is the last to be dropped
                let hit = cache.remove(at);
                let img = hit.1.clone();
                cache.push(hit);
                return Ok(img);
            }
        }
        let rec = self.record(id)?;
        let img = Arc::new(ember_core::load_rgb(std::path::Path::new(&rec.path)).map_err(|e| e.to_string())?);
        // Decoding takes a while and the lock is not held for it. If a new folder was read meanwhile, number `id` is a
        // different photo now: this picture is still right for the caller (it asked for that file) but must not be
        // kept under that number.
        let still_there = self.record(id).map(|now| now.path == rec.path).unwrap_or(false);
        if still_there {
            if let Ok(mut cache) = self.image_cache.lock() {
                cache.retain(|(i, _)| *i != id);
                cache.push((id, img.clone()));
                let bytes = |c: &Vec<(usize, Arc<RgbImage>)>| c.iter().map(|(_, im)| im.as_raw().len()).sum::<usize>();
                while cache.len() > 1 && (cache.len() > CACHE_MAX || bytes(&cache) > CACHE_BYTES) {
                    cache.remove(0);
                }
            }
        }
        Ok(img)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ember_core::{Rect, Reading, Status};

    fn state(tag: &str) -> AppState {
        let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0);
        let dir = std::env::temp_dir().join(format!("ember-state-{tag}-{}-{nanos}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        AppState::load(dir)
    }

    /// An analysis whose best reading says `text` (the shape the engine's own tests build).
    fn analysis_saying(text: &str) -> Analysis {
        let best: Reading = serde_json::from_value(serde_json::json!({
            "text": text, "date": "1998-07-15", "order": "MDY", "alternatives": [], "confidence": 0.5, "strength": 0.5,
            "corner": "bottom-right", "stamp": { "x": 10, "y": 20, "w": 90, "h": 14 }, "rotation": 0
        }))
        .expect("a Reading");
        Analysis {
            width: 600,
            height: 400,
            print_rect: Rect::new(0, 0, 600, 400),
            windows: Vec::new(),
            best: Some(best.clone()),
            candidates: vec![best],
            status: Status::Check,
            elapsed_ms: 0,
        }
    }

    #[test]
    fn a_slow_job_cannot_write_onto_a_photo_that_took_its_number() {
        let s = state("if");
        *s.records.lock().unwrap() = vec![PhotoRecord::new(0, PathBuf::from("a.jpg")), PhotoRecord::new(1, PathBuf::from("b.jpg"))];
        // the same photo: written
        let r = s.update_record_if(0, "a.jpg", |r| r.date = Some("1998-07-15".into())).unwrap();
        assert_eq!(r.date.as_deref(), Some("1998-07-15"));
        // a new folder replaced the list; photo 0 is another file now
        *s.records.lock().unwrap() = vec![PhotoRecord::new(0, PathBuf::from("other.jpg"))];
        let late = s.update_record_if(0, "a.jpg", |r| r.date = Some("2001-01-01".into()));
        assert!(late.is_err());
        assert!(s.record(0).unwrap().date.is_none(), "the new photo was left alone");
        assert!(s.update_record_if(5, "a.jpg", |_| {}).is_err(), "a number that is not there");
    }

    #[test]
    fn two_saves_of_the_spots_do_not_share_a_temporary_file() {
        let s = state("spots");
        s.set_spots(Vec::new()).unwrap();
        s.set_spots(Vec::new()).unwrap();
        let names: Vec<String> = std::fs::read_dir(&s.config_dir).unwrap().flatten().map(|e| e.file_name().to_string_lossy().to_string()).collect();
        assert!(names.iter().any(|n| n == SPOTS_FILE), "{names:?}");
        assert!(names.iter().all(|n| !n.ends_with(".tmp")), "no temporary file is left: {names:?}");
    }

    #[test]
    fn a_reason_is_dropped_when_the_reading_it_explains_is_replaced_but_not_when_something_else_changes() {
        let s = state("why");
        *s.records.lock().unwrap() = vec![PhotoRecord::new(0, PathBuf::from("a.jpg"))];
        // the scan gives the photo its reading and its reason in one go: both are kept
        s.update_record(0, |r| {
            r.analysis = Some(analysis_saying("7 15 '98"));
            r.why = Some("the stamp finder saw no stamp on this photo".into());
        })
        .unwrap();
        assert!(s.record(0).unwrap().why.is_some());
        // something that is not the reading (an export, a date typed): the reason stays
        s.update_record(0, |r| r.exported_to = Some("x".into())).unwrap();
        s.update_record(0, |r| r.date = Some("1998-07-15".into())).unwrap();
        assert!(s.record(0).unwrap().why.is_some());
        // the same reading written back: still the same reading
        s.update_record(0, |r| r.analysis = Some(analysis_saying("7 15 '98"))).unwrap();
        assert!(s.record(0).unwrap().why.is_some());
        // a different reading takes its place (a box you drew, a re-read): the old reason is gone
        s.update_record_if(0, "a.jpg", |r| r.analysis = Some(analysis_saying("7 16 '98"))).unwrap();
        assert!(s.record(0).unwrap().why.is_none());
        // a change that replaces the reading AND gives a new reason keeps the new one
        s.update_record(0, |r| {
            r.analysis = Some(analysis_saying("7 17 '98"));
            r.why = Some("new".into());
        })
        .unwrap();
        assert_eq!(s.record(0).unwrap().why.as_deref(), Some("new"));
    }
}
