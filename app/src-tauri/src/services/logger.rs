//! The app's log file: what it did and why, so a problem can be worked out afterwards.
//!
//! Off by default (Settings > Troubleshooting). When on, lines are appended to
//! `<config folder>/logs/retrodate.log`; at 8 MB the file is renamed to `retrodate.old.log` (replacing
//! the previous old copy) and a new one is started, so it can never grow without limit. Writing is best
//! effort: a failure to write never stops the app. API keys are never passed to this module.
//! (A log from when the program was called Emberstamp, `emberstamp.log`, is left alone: it is copied across with the rest
//! of the old data and is simply not written to any more.)
//!
//! Each line starts with the seconds since the app started, `[+  12.345s]`; the header line written when
//! the app starts (and when the level changes) gives the wall-clock time, in UTC.

use super::settings_store::LogLevel;
use ember_core::diag;
use std::fs::{self, File, OpenOptions};
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::PathBuf;
use std::sync::atomic::{AtomicU8, Ordering};
use std::sync::{Mutex, MutexGuard, OnceLock};
use std::time::{Instant, SystemTime, UNIX_EPOCH};

const MAX_BYTES: u64 = 8 * 1024 * 1024;
const FILE: &str = "retrodate.log";
const OLD: &str = "retrodate.old.log";

struct Sink {
    dir: PathBuf,
    file: Option<File>,
    size: u64,
}

static SINK: Mutex<Option<Sink>> = Mutex::new(None);
static LEVEL: AtomicU8 = AtomicU8::new(0);
static START: OnceLock<Instant> = OnceLock::new();

fn lock() -> MutexGuard<'static, Option<Sink>> {
    SINK.lock().unwrap_or_else(|e| e.into_inner())
}

fn level_name(n: u8) -> &'static str {
    match n {
        0 => "off",
        1 => "basic",
        _ => "detailed",
    }
}

/// Call once at start-up.
pub fn init(config_dir: PathBuf, level: LogLevel) {
    let dir = config_dir.join("logs");
    let _ = fs::create_dir_all(&dir);
    let size = fs::metadata(dir.join(FILE)).map(|m| m.len()).unwrap_or(0);
    *lock() = Some(Sink { dir: dir.clone(), file: None, size });
    START.get_or_init(Instant::now);
    LEVEL.store(level.diag(), Ordering::Relaxed);
    diag::set_level(level.diag());
    if level != LogLevel::Off {
        header(&format!("started, config folder {}", config_dir.display()));
    }
}

/// Change the level (from the settings screen).
pub fn set_level(level: LogLevel) {
    let before = LEVEL.swap(level.diag(), Ordering::Relaxed);
    diag::set_level(level.diag());
    if before != level.diag() {
        if level == LogLevel::Off {
            append("logging switched off");
        } else {
            header(&format!("logging switched to {}", level.name()));
        }
    }
}

/// True when lines of level `at` (1 basic, 2 detailed) are being written.
pub fn enabled(at: u8) -> bool {
    at > 0 && LEVEL.load(Ordering::Relaxed) >= at
}

/// Write `text` (may be several lines) if the level wants it.
pub fn write(at: u8, text: &str) {
    if enabled(at) {
        append(text);
    }
}

/// Write a line built only when the level wants it.
pub fn note<F: FnOnce() -> String>(at: u8, text: F) {
    if enabled(at) {
        append(&text());
    }
}

fn header(what: &str) {
    let now = SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0);
    append(&format!(
        "=== RetroDate {} - {} at {} UTC - log level {} ===",
        env!("CARGO_PKG_VERSION"),
        what,
        diag::utc_stamp(now),
        level_name(LEVEL.load(Ordering::Relaxed))
    ));
}

fn append(text: &str) {
    let mut guard = lock();
    let Some(sink) = guard.as_mut() else { return };
    let secs = START.get_or_init(Instant::now).elapsed().as_secs_f64();
    let mut out = String::with_capacity(text.len() + 24);
    for (i, line) in text.lines().enumerate() {
        if i == 0 {
            out.push_str(&format!("[+{secs:9.3}s] "));
        } else {
            out.push_str("              ");
        }
        out.push_str(line);
        out.push('\n');
    }
    if out.is_empty() {
        return;
    }
    if sink.size + out.len() as u64 > MAX_BYTES {
        sink.file = None;
        let _ = fs::rename(sink.dir.join(FILE), sink.dir.join(OLD));
        sink.size = 0;
    }
    if sink.file.is_none() {
        sink.file = OpenOptions::new().create(true).append(true).open(sink.dir.join(FILE)).ok();
    }
    if let Some(f) = sink.file.as_mut() {
        if f.write_all(out.as_bytes()).is_ok() {
            let _ = f.flush();
            sink.size += out.len() as u64;
        }
    }
}

/// The folder the log lives in.
pub fn dir() -> Option<PathBuf> {
    lock().as_ref().map(|s| s.dir.clone())
}

/// The log file.
pub fn path() -> Option<PathBuf> {
    dir().map(|d| d.join(FILE))
}

/// Size of the log file in bytes (0 when there is none).
pub fn size() -> u64 {
    path().and_then(|p| fs::metadata(p).ok()).map(|m| m.len()).unwrap_or(0)
}

/// The last `max_lines` lines of the log (reads at most the last 512 KB).
pub fn tail(max_lines: usize) -> String {
    let Some(path) = path() else { return String::new() };
    let Ok(mut f) = File::open(&path) else { return String::new() };
    let len = f.metadata().map(|m| m.len()).unwrap_or(0);
    let take = len.min(512 * 1024);
    if f.seek(SeekFrom::Start(len - take)).is_err() {
        return String::new();
    }
    let mut buf = Vec::new();
    if (&mut f).take(take).read_to_end(&mut buf).is_err() {
        return String::new();
    }
    let text = String::from_utf8_lossy(&buf).to_string();
    let lines: Vec<&str> = text.lines().collect();
    let skip = lines.len().saturating_sub(max_lines);
    lines[skip..].join("\n")
}

/// Delete the log (and its old copy).
pub fn clear() -> Result<(), String> {
    let mut guard = lock();
    let Some(sink) = guard.as_mut() else { return Ok(()) };
    sink.file = None;
    sink.size = 0;
    for name in [FILE, OLD] {
        let p = sink.dir.join(name);
        if p.exists() {
            fs::remove_file(&p).map_err(|e| format!("could not delete {}: {e}", p.display()))?;
        }
    }
    Ok(())
}
