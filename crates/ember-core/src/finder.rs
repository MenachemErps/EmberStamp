//! The stamp finder: a trained object detector that says where on a whole scan the date stamp is.
//!
//! The finder built into the program is the YOLO model that Will Pike fine-tuned on about 3,000 hand-labelled
//! scans of 1980s-2000s family photos with orange LED date stamps (Hugging Face: pike00/yolo-date-stamp-detector,
//! AGPL-3.0, see docs/THIRD-PARTY.md). It draws one box around the stamp, or none when the print
//! has no stamp. Its published numbers on 663 held-out scans: precision 0.959, recall 0.961.
//!
//! The weights are not stored in this repository. The Build workflow downloads them, exports them
//! to ONNX (`tools/finder/export_finder.py`) and `build.rs` embeds the result as
//! `assets/finder.onnx`. Without that file [`detect`] returns `None` and the engine works exactly
//! as it did before. The model runs here with `tract`, a pure-Rust ONNX runtime.
//!
//! **Your own finder.** [`install_override`] switches the engine to another finder file at run time, the way
//! `stampnet::install_override` does for the reader: the file is loaded and tried on a blank picture first, and
//! it is only used if that works. While one is installed it is asked first; if it ever fails on a photo, the
//! built-in finder answers instead, so a bad file can never leave a photo unread. [`clear_override`] goes back to the
//! built-in finder, which is always the default. The built-in finder is only loaded into memory when it is needed:
//! while yours works it is not even read.
//!
//! The scan is shrunk to fit 640 x 640 (keeping its shape, padded with grey), the network gives
//! boxes, and the boxes are mapped back to full-scan pixels. Both ONNX output layouts a YOLO export
//! can have are understood: the end-to-end one (`[1, N, 6]`, already filtered) and the classic one
//! (`[1, 4 + classes, anchors]` or its transpose, filtered here with non-maximum suppression).

use crate::model::Rect;
use image::RgbImage;
use std::cmp::Ordering;
use std::panic::AssertUnwindSafe;
use std::sync::{Arc, OnceLock, RwLock};
use tract_onnx::prelude::*;

/// Side of the square picture the network sees (it was trained and exported at 640).
const SIZE: usize = 640;
/// Boxes less confident than this are ignored.
pub const CONF_MIN: f32 = 0.30;
/// Overlap above which two boxes count as the same stamp.
const NMS_IOU: f32 = 0.5;
/// Most boxes returned per scan.
const MAX_DETECTIONS: usize = 3;

static MODEL_BYTES: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/finder.onnx"));

/// What the finder said about a scan.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FinderState {
    /// No finder in this build, so nothing can be said either way.
    Unavailable,
    /// The finder ran and saw no stamp.
    NoStamp,
    /// The finder ran and saw at least one stamp.
    Found,
}

/// One stamp the finder saw, in full-scan pixels.
#[derive(Debug, Clone, Copy)]
pub struct Detection {
    pub rect: Rect,
    pub conf: f32,
}

type Runner = Box<dyn Fn(&[f32]) -> Result<(Vec<usize>, Vec<f32>), String> + Send + Sync>;

fn load(bytes: &[u8]) -> Result<Runner, String> {
    let plan = tract_onnx::onnx()
        .model_for_read(&mut std::io::Cursor::new(bytes))
        .map_err(|e| format!("reading the model: {e}"))?
        .with_input_fact(0, f32::fact([1, 3, SIZE, SIZE]).into())
        .map_err(|e| format!("setting the input shape: {e}"))?
        .into_optimized()
        .map_err(|e| format!("optimising the model: {e}"))?
        .into_runnable()
        .map_err(|e| format!("planning the model: {e}"))?;
    Ok(Box::new(move |data: &[f32]| -> Result<(Vec<usize>, Vec<f32>), String> {
        let input: Tensor = tract_ndarray::Array4::from_shape_vec((1, 3, SIZE, SIZE), data.to_vec())
            .map_err(|e| e.to_string())?
            .into();
        let out = plan.run(tvec!(input.into())).map_err(|e| e.to_string())?;
        let view = out[0].to_array_view::<f32>().map_err(|e| e.to_string())?;
        Ok((view.shape().to_vec(), view.iter().copied().collect()))
    }))
}

fn model() -> &'static Result<Runner, String> {
    static MODEL: OnceLock<Result<Runner, String>> = OnceLock::new();
    MODEL.get_or_init(|| {
        if MODEL_BYTES.is_empty() {
            return Err("no finder is bundled in this build".to_string());
        }
        std::panic::catch_unwind(|| load(MODEL_BYTES)).unwrap_or_else(|_| Err("the model loader crashed".to_string()))
    })
}

/// The finder built into the program.
fn runner() -> Option<&'static Runner> {
    model().as_ref().ok()
}

// ------------------------------------------------------------------------------------------ your own finder

/// The finder you taught (or loaded from a file), when one is in use. `None` means the built-in one is used.
static CUSTOM: RwLock<Option<Arc<Runner>>> = RwLock::new(None);

fn custom_runner() -> Option<Arc<Runner>> {
    CUSTOM.read().ok().and_then(|g| (*g).clone())
}

/// A blank grey picture is run through the model, and the shape of what comes out must be one of the two
/// layouts [`decode`] understands. A file that is not a finder (or not one this program can run) fails here, with
/// the reason, before it can be used on a photo.
fn smoke(run: &Runner) -> Result<(), String> {
    let data = vec![114.0f32 / 255.0; 3 * SIZE * SIZE];
    let (shape, out) = std::panic::catch_unwind(AssertUnwindSafe(|| run(data.as_slice())))
        .map_err(|_| "the model crashed when it was tried".to_string())??;
    let dims: &[usize] = if shape.len() == 3 && shape[0] == 1 { &shape[1..] } else { &shape[..] };
    if dims.len() != 2 {
        return Err(format!("the model gives an output of shape {shape:?}, which this program cannot read as boxes"));
    }
    if out.iter().any(|v| !v.is_finite()) {
        return Err("the model gave numbers that are not finite on a blank picture".to_string());
    }
    let _ = decode(&shape, &out, CONF_MIN);
    Ok(())
}

fn load_checked(bytes: &[u8]) -> Result<Runner, String> {
    if bytes.is_empty() {
        return Err("the file is empty".to_string());
    }
    let run = std::panic::catch_unwind(|| load(bytes)).unwrap_or_else(|_| Err("the model loader crashed".to_string()))?;
    smoke(&run)?;
    Ok(run)
}

/// Whether `bytes` is a finder this program can run (nothing is installed).
pub fn check(bytes: &[u8]) -> Result<(), String> {
    load_checked(bytes).map(|_| ())
}

/// Use the finder in `bytes` from now on (until [`clear_override`]). Nothing changes if it cannot be loaded.
pub fn install_override(bytes: &[u8]) -> Result<(), String> {
    let run = load_checked(bytes)?;
    let mut g = CUSTOM.write().unwrap_or_else(|e| e.into_inner());
    *g = Some(Arc::new(run));
    Ok(())
}

/// Go back to the finder built into the program.
pub fn clear_override() {
    let mut g = CUSTOM.write().unwrap_or_else(|e| e.into_inner());
    *g = None;
}

/// True while your own finder is in use instead of the built-in one.
pub fn using_override() -> bool {
    custom_runner().is_some()
}

/// True when this build has a finder built in (without loading it).
pub fn bundled_present() -> bool {
    !MODEL_BYTES.is_empty()
}

/// True when the finder built into this build is there and loaded.
pub fn bundled_available() -> bool {
    runner().is_some()
}

/// True when some finder (yours or the built-in one) can answer.
pub fn available() -> bool {
    using_override() || bundled_available()
}

/// Why the bundled finder could not be loaded (`None` when none is bundled or it loaded fine).
pub fn load_error() -> Option<&'static str> {
    if MODEL_BYTES.is_empty() {
        return None;
    }
    model().as_ref().err().map(|e| e.as_str())
}

/// A box in the 640 x 640 picture: x1, y1, x2, y2, confidence.
type RawBox = [f32; 5];

/// Turn the network output into boxes at least `conf_min` confident.
fn decode(shape: &[usize], d: &[f32], conf_min: f32) -> Vec<RawBox> {
    let dims = if shape.len() == 3 && shape[0] == 1 { &shape[1..] } else { shape };
    let mut out: Vec<RawBox> = Vec::new();
    if dims.len() != 2 {
        return out;
    }
    let (a, b) = (dims[0], dims[1]);
    if b == 6 && a <= 1000 {
        // End to end: one row per box, x1 y1 x2 y2 confidence class.
        for r in d.chunks_exact(6).take(a) {
            if r[4] >= conf_min {
                out.push([r[0], r[1], r[2], r[3], r[4]]);
            }
        }
    } else if a < b {
        // Channels first: a = 4 + classes, b = anchors; boxes are centre x, centre y, width, height.
        let n = b;
        if a < 5 || d.len() < a * n {
            return out;
        }
        for i in 0..n {
            let conf = (4..a).map(|c| d[c * n + i]).fold(0.0f32, f32::max);
            if conf >= conf_min {
                let (cx, cy, w, h) = (d[i], d[n + i], d[2 * n + i], d[3 * n + i]);
                out.push([cx - w / 2.0, cy - h / 2.0, cx + w / 2.0, cy + h / 2.0, conf]);
            }
        }
    } else {
        // Channels last: a = anchors, b = 4 + classes.
        if b < 5 || d.len() < a * b {
            return out;
        }
        for r in d.chunks_exact(b).take(a) {
            let conf = r[4..].iter().copied().fold(0.0f32, f32::max);
            if conf >= conf_min {
                let (cx, cy, w, h) = (r[0], r[1], r[2], r[3]);
                out.push([cx - w / 2.0, cy - h / 2.0, cx + w / 2.0, cy + h / 2.0, conf]);
            }
        }
    }
    out
}

fn iou(a: &RawBox, b: &RawBox) -> f32 {
    let ix = (a[2].min(b[2]) - a[0].max(b[0])).max(0.0);
    let iy = (a[3].min(b[3]) - a[1].max(b[1])).max(0.0);
    let inter = ix * iy;
    let area_a = (a[2] - a[0]).max(0.0) * (a[3] - a[1]).max(0.0);
    let area_b = (b[2] - b[0]).max(0.0) * (b[3] - b[1]).max(0.0);
    let union = area_a + area_b - inter;
    if union <= 0.0 {
        0.0
    } else {
        inter / union
    }
}

/// Keep the most confident box of each group of overlapping ones, best first.
fn nms(mut boxes: Vec<RawBox>, thr: f32) -> Vec<RawBox> {
    boxes.sort_by(|a, b| b[4].partial_cmp(&a[4]).unwrap_or(Ordering::Equal));
    let mut keep: Vec<RawBox> = Vec::new();
    for b in boxes {
        if keep.iter().all(|k| iou(k, &b) < thr) {
            keep.push(b);
        }
    }
    keep
}

/// How a scan sits inside the 640 x 640 picture.
#[derive(Debug, Clone, Copy)]
struct Letterbox {
    scale: f32,
    pad_x: u32,
    pad_y: u32,
    nw: u32,
    nh: u32,
}

fn letterbox_for(w: u32, h: u32) -> Letterbox {
    let side = SIZE as u32;
    let scale = (side as f32 / w.max(1) as f32).min(side as f32 / h.max(1) as f32);
    let nw = ((w as f32 * scale).round() as u32).clamp(1, side);
    let nh = ((h as f32 * scale).round() as u32).clamp(1, side);
    Letterbox { scale, pad_x: (side - nw) / 2, pad_y: (side - nh) / 2, nw, nh }
}

/// The network input: the scan shrunk, centred on grey (114) and laid out as red, green, blue planes.
fn input_data(img: &RgbImage, lb: &Letterbox) -> Vec<f32> {
    let small = image::imageops::resize(img, lb.nw, lb.nh, image::imageops::FilterType::Triangle);
    let plane = SIZE * SIZE;
    let mut data = vec![114.0f32 / 255.0; 3 * plane];
    for (x, y, p) in small.enumerate_pixels() {
        let i = (y + lb.pad_y) as usize * SIZE + (x + lb.pad_x) as usize;
        for c in 0..3 {
            data[c * plane + i] = p[c] as f32 / 255.0;
        }
    }
    data
}

/// A box in the 640 x 640 picture -> a rectangle in the scan (`None` when it is a sliver).
fn to_image_rect(b: &RawBox, lb: &Letterbox, w: u32, h: u32) -> Option<Rect> {
    let x1 = ((b[0] - lb.pad_x as f32) / lb.scale).clamp(0.0, w as f32);
    let y1 = ((b[1] - lb.pad_y as f32) / lb.scale).clamp(0.0, h as f32);
    let x2 = ((b[2] - lb.pad_x as f32) / lb.scale).clamp(0.0, w as f32);
    let y2 = ((b[3] - lb.pad_y as f32) / lb.scale).clamp(0.0, h as f32);
    let (rw, rh) = (x2 - x1, y2 - y1);
    if rw < 4.0 || rh < 4.0 {
        return None;
    }
    Some(Rect::new(x1 as u32, y1 as u32, rw as u32, rh as u32))
}

/// Run one finder; `None` (with a note on stderr) if it fails or crashes.
fn try_run(run: &Runner, input: &[f32]) -> Option<(Vec<usize>, Vec<f32>)> {
    match std::panic::catch_unwind(AssertUnwindSafe(|| run(input))) {
        Ok(Ok(v)) => Some(v),
        Ok(Err(e)) => {
            eprintln!("stamp finder failed: {e}");
            None
        }
        Err(_) => {
            eprintln!("stamp finder crashed");
            None
        }
    }
}

/// Where the stamp is on a whole scan.
///
/// - `None`: no finder in this build (or it failed), so nothing can be said.
/// - `Some(empty)`: the finder looked and sees no stamp.
/// - `Some(boxes)`: stamps it saw, most confident first (at most three).
///
/// Your own finder answers when one is in use; if it fails on this scan the built-in one answers instead.
pub fn detect(img: &RgbImage) -> Option<Vec<Detection>> {
    let custom = custom_runner();
    // The built-in finder is only loaded when it is needed: while yours works it is not even read into memory.
    if custom.is_none() && runner().is_none() {
        return None;
    }
    let (w, h) = img.dimensions();
    if w < 16 || h < 16 {
        return Some(Vec::new());
    }
    let lb = letterbox_for(w, h);
    let input = input_data(img, &lb);
    let mut answer: Option<(Vec<usize>, Vec<f32>)> = None;
    if let Some(c) = custom.as_ref() {
        answer = try_run(&**c, input.as_slice());
        if answer.is_none() {
            eprintln!("your own stamp finder could not read this photo; the built-in one is used for it");
        }
    }
    if answer.is_none() {
        if let Some(b) = runner() {
            answer = try_run(b, input.as_slice());
        }
    }
    let (shape, out) = answer?;
    let mut dets: Vec<Detection> = nms(decode(&shape, &out, CONF_MIN), NMS_IOU)
        .iter()
        .filter_map(|b| to_image_rect(b, &lb, w, h).map(|rect| Detection { rect, conf: b[4].min(1.0) }))
        .collect();
    dets.truncate(MAX_DETECTIONS);
    Some(dets)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    /// Tests that install or clear the finder in use must not overlap.
    static OVERRIDE_TESTS: Mutex<()> = Mutex::new(());

    #[test]
    fn decodes_end_to_end_rows() {
        let mut d = vec![0.0f32; 300 * 6];
        d[0..6].copy_from_slice(&[100.0, 500.0, 300.0, 540.0, 0.9, 0.0]);
        d[6..12].copy_from_slice(&[10.0, 10.0, 20.0, 20.0, 0.1, 0.0]);
        let r = decode(&[1, 300, 6], &d, 0.3);
        assert_eq!(r.len(), 1);
        assert_eq!(r[0], [100.0, 500.0, 300.0, 540.0, 0.9]);
    }

    #[test]
    fn decodes_channels_first_output() {
        let n = 8400;
        let mut d = vec![0.0f32; 5 * n];
        d[7] = 320.0;
        d[n + 7] = 300.0;
        d[2 * n + 7] = 100.0;
        d[3 * n + 7] = 40.0;
        d[4 * n + 7] = 0.8;
        let r = decode(&[1, 5, n], &d, 0.3);
        assert_eq!(r.len(), 1);
        assert_eq!(r[0], [270.0, 280.0, 370.0, 320.0, 0.8]);
    }

    #[test]
    fn decodes_channels_last_output() {
        let n = 8400;
        let mut d = vec![0.0f32; 5 * n];
        d[3 * 5..3 * 5 + 5].copy_from_slice(&[320.0, 300.0, 100.0, 40.0, 0.8]);
        let r = decode(&[1, n, 5], &d, 0.3);
        assert_eq!(r.len(), 1);
        assert_eq!(r[0], [270.0, 280.0, 370.0, 320.0, 0.8]);
    }

    #[test]
    fn nms_keeps_the_best_of_overlapping_boxes() {
        let kept = nms(
            vec![[10.0, 10.0, 110.0, 50.0, 0.6], [12.0, 11.0, 112.0, 52.0, 0.9], [400.0, 400.0, 450.0, 430.0, 0.5]],
            0.5,
        );
        assert_eq!(kept.len(), 2);
        assert_eq!(kept[0][4], 0.9);
    }

    #[test]
    fn boxes_map_back_through_the_letterbox() {
        let lb = letterbox_for(1800, 1200);
        assert_eq!((lb.nw, lb.nh), (640, 427));
        assert_eq!((lb.pad_x, lb.pad_y), (0, 106));
        let s = lb.scale;
        // A 100 x 40 box at (900, 600) in the scan, as the network sees it.
        let b: RawBox = [900.0 * s, 600.0 * s + 106.0, 1000.0 * s, 640.0 * s + 106.0, 0.9];
        let r = to_image_rect(&b, &lb, 1800, 1200).unwrap();
        assert!((r.x as i32 - 900).abs() <= 1 && (r.y as i32 - 600).abs() <= 1, "{r:?}");
        assert!((r.w as i32 - 100).abs() <= 2 && (r.h as i32 - 40).abs() <= 2, "{r:?}");
        // A sliver is dropped.
        assert!(to_image_rect(&[10.0, 10.0, 12.0, 12.0, 0.9], &lb, 1800, 1200).is_none());
    }

    #[test]
    fn input_is_grey_padded_and_normalised() {
        let img = RgbImage::from_pixel(1800, 1200, image::Rgb([255, 255, 255]));
        let lb = letterbox_for(1800, 1200);
        let d = input_data(&img, &lb);
        assert_eq!(d.len(), 3 * SIZE * SIZE);
        assert!((d[0] - 114.0 / 255.0).abs() < 1e-6, "padding row should be grey");
        assert!((d[SIZE * 300 + 300] - 1.0).abs() < 1e-6, "picture area should be white");
    }

    #[test]
    fn no_model_means_unavailable_not_no_stamp() {
        let _g = OVERRIDE_TESTS.lock().unwrap_or_else(|e| e.into_inner());
        if MODEL_BYTES.is_empty() {
            let img = RgbImage::from_pixel(400, 300, image::Rgb([120, 110, 100]));
            assert!(detect(&img).is_none());
            assert!(!available());
        }
    }

    /// When a finder is bundled it must load and run - a load error here is the exact reason.
    #[test]
    fn bundled_finder_loads_and_runs() {
        if MODEL_BYTES.is_empty() {
            eprintln!("no finder bundled in this build; skipping");
            return;
        }
        if let Some(e) = load_error() {
            panic!("the bundled finder could not be loaded: {e}");
        }
        let img = RgbImage::from_pixel(1800, 1200, image::Rgb([120, 110, 100]));
        let started = std::time::Instant::now();
        let d = detect(&img).expect("the finder ran");
        eprintln!("finder on blank paper: {} boxes in {:?}", d.len(), started.elapsed());
        assert!(d.len() <= 1, "blank paper should not look like a stamp: {d:?}");
    }

    #[test]
    fn a_file_that_is_not_a_finder_is_refused_and_changes_nothing() {
        let _g = OVERRIDE_TESTS.lock().unwrap_or_else(|e| e.into_inner());
        let before = using_override();
        assert!(install_override(b"this is not an onnx model").is_err());
        assert!(check(b"").is_err());
        assert!(check(&[0u8; 64]).is_err());
        assert_eq!(using_override(), before, "a refused file must not switch the finder");
    }

    /// Your own finder takes over, answers, and is put away again - the built-in one is the default throughout.
    #[test]
    fn your_own_finder_can_be_switched_on_and_off() {
        let _g = OVERRIDE_TESTS.lock().unwrap_or_else(|e| e.into_inner());
        if MODEL_BYTES.is_empty() {
            eprintln!("no finder bundled in this build; skipping");
            return;
        }
        clear_override();
        assert!(!using_override(), "the built-in finder is the default");
        assert!(check(MODEL_BYTES).is_ok());
        install_override(MODEL_BYTES).expect("the bundled finder is a valid finder file");
        assert!(using_override() && available());
        let img = RgbImage::from_pixel(1800, 1200, image::Rgb([120, 110, 100]));
        assert!(detect(&img).is_some(), "the installed finder answers");
        clear_override();
        assert!(!using_override() && bundled_available());
        assert!(detect(&img).is_some(), "the built-in finder answers again");
    }
}
