//! Settings, saved as JSON in the app's config folder. API keys are only written to disk when
//! you switch on "Remember keys on this PC"; otherwise they live in memory for this session.

use ember_core::export::ExportOptions;
use ember_core::learn::registry;
use ember_core::EngineOptions;
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum AiProvider {
    #[default]
    Gemini,
    Openrouter,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum AiMode {
    /// Never.
    #[default]
    Off,
    /// Only for photos the stamp reader was not sure about.
    WhenUnsure,
    /// For every photo (a second opinion on everything).
    Always,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct AiSettings {
    pub provider: AiProvider,
    pub mode: AiMode,
    pub gemini_model: String,
    pub openrouter_model: String,
    pub gemini_key: String,
    pub openrouter_key: String,
    pub remember_keys: bool,
    /// Stop after this many AI requests in one scan (0 = no limit). A batch is one request.
    pub max_calls: u32,
    /// Photos sent to the AI together in one request while scanning (1-30).
    pub batch_size: u32,
    /// Accept a date only the AI read without review.
    pub trust_ai: bool,
    /// Auto-rotate may send a small copy of the WHOLE photo to the AI (it is the only feature that does).
    /// With this off, auto-rotate uses the date stamp alone and nothing but stamp close-ups ever leaves the PC.
    pub rotate_with_ai: bool,
}

impl Default for AiSettings {
    fn default() -> Self {
        AiSettings {
            provider: AiProvider::Gemini,
            mode: AiMode::Off,
            gemini_model: "gemini-flash-latest".into(),
            openrouter_model: "google/gemini-2.5-flash".into(),
            gemini_key: String::new(),
            openrouter_key: String::new(),
            remember_keys: false,
            max_calls: 300,
            batch_size: 12,
            trust_ai: false,
            rotate_with_ai: true,
        }
    }
}

impl AiSettings {
    /// The key to use: the one typed in, else the usual environment variable.
    pub fn key(&self) -> Option<String> {
        let (typed, vars): (String, Vec<&str>) = match self.provider {
            AiProvider::Gemini => (self.gemini_key.clone(), vec!["GEMINI_API_KEY", "GOOGLE_API_KEY"]),
            AiProvider::Openrouter => (self.openrouter_key.clone(), vec!["OPENROUTER_API_KEY"]),
        };
        if !typed.trim().is_empty() {
            return Some(typed.trim().to_string());
        }
        vars.iter().find_map(|v| std::env::var(v).ok().filter(|s| !s.trim().is_empty()))
    }

    pub fn model(&self) -> String {
        match self.provider {
            AiProvider::Gemini => self.gemini_model.clone(),
            AiProvider::Openrouter => self.openrouter_model.clone(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Appearance {
    /// "system", "light" or "dark"
    pub theme: String,
    /// Seed colour for the Material 3 palette.
    pub seed: String,
}

impl Default for Appearance {
    fn default() -> Self {
        Appearance { theme: "system".into(), seed: "#E8590C".into() }
    }
}

/// How much the app writes to its log file (Settings > Troubleshooting).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum LogLevel {
    /// Nothing.
    #[default]
    Off,
    /// One short block per photo: where it looked and why it ended as it did.
    Basic,
    /// Everything, including every cut a spot is read in and the finder's boxes (slower).
    Detailed,
}

impl LogLevel {
    /// The matching `ember_core::diag` level.
    pub fn diag(self) -> u8 {
        match self {
            LogLevel::Off => 0,
            LogLevel::Basic => 1,
            LogLevel::Detailed => 2,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            LogLevel::Off => "off",
            LogLevel::Basic => "basic",
            LogLevel::Detailed => "detailed",
        }
    }
}

/// Saving the stamp of every photo you confirm, for teaching the reader (see services/training.rs).
/// Off until you switch it on.
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase", default)]
pub struct TrainingSettings {
    pub enabled: bool,
    /// Where labels.csv and the crops go.
    pub folder: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Settings {
    pub engine: EngineOptions,
    pub export: ExportOptions,
    pub ai: AiSettings,
    pub appearance: Appearance,
    pub last_folder: Option<String>,
    pub recursive: bool,
    pub log_level: LogLevel,
    pub training: TrainingSettings,
    /// Use the photos next to one to firm up its date (see services/consensus.rs). On by default; nothing
    /// it does ever accepts a date without you.
    pub neighbors: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Settings {
            engine: EngineOptions::default(),
            export: ExportOptions::default(),
            ai: AiSettings::default(),
            appearance: Appearance::default(),
            last_folder: None,
            recursive: false,
            log_level: LogLevel::default(),
            training: TrainingSettings::default(),
            neighbors: true,
        }
    }
}

const FILE: &str = "settings.json";

/// "#rrggbb"?
fn is_hex_colour(s: &str) -> bool {
    s.len() == 7 && s.starts_with('#') && s[1..].chars().all(|c| c.is_ascii_hexdigit())
}

impl Settings {
    /// The settings with anything that makes no sense put right: the first year is not after the last, the AI batch
    /// is 1-30 photos, an empty model name is the default one, the theme and colour are ones the window knows.
    /// Nothing is refused - a value that cannot be used is replaced, so the app never ends up in a state a person
    /// could not have chosen.
    pub fn sanitized(mut self) -> Settings {
        if self.engine.min_year > self.engine.max_year {
            std::mem::swap(&mut self.engine.min_year, &mut self.engine.max_year);
        }
        self.ai.batch_size = self.ai.batch_size.clamp(1, 30);
        let d = AiSettings::default();
        self.ai.gemini_model = self.ai.gemini_model.trim().to_string();
        if self.ai.gemini_model.is_empty() {
            self.ai.gemini_model = d.gemini_model;
        }
        self.ai.openrouter_model = self.ai.openrouter_model.trim().to_string();
        if self.ai.openrouter_model.is_empty() {
            self.ai.openrouter_model = d.openrouter_model;
        }
        if !matches!(self.appearance.theme.as_str(), "system" | "light" | "dark") {
            self.appearance.theme = "system".into();
        }
        if !is_hex_colour(&self.appearance.seed) {
            self.appearance.seed = Appearance::default().seed;
        }
        self
    }

    /// Read the settings. A missing file is a first run and gives the defaults. A file that cannot be understood is NOT
    /// thrown away: it is renamed to `settings.json.bad-<time>` so it can be looked at (or its keys copied out), and
    /// the defaults are used. Before, one damaged or out-of-date file silently reset every setting, API keys included.
    pub fn load(dir: &Path) -> Settings {
        let path = dir.join(FILE);
        let Ok(text) = fs::read_to_string(&path) else { return Settings::default() };
        match serde_json::from_str::<Settings>(text.trim_start_matches('\u{feff}')) {
            Ok(s) => s.sanitized(),
            Err(e) => {
                let stamp = SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
                let bad = dir.join(format!("{FILE}.bad-{stamp}"));
                let kept = fs::rename(&path, &bad).is_ok();
                eprintln!(
                    "settings.json could not be read ({e}); {}",
                    if kept { format!("it was kept as {}", bad.display()) } else { "it could not be kept aside".to_string() }
                );
                Settings::default()
            }
        }
    }

    /// Write the settings. Through a temporary file and a rename, so a crash or a full disk leaves the old file whole
    /// instead of half a new one.
    pub fn save(&self, dir: &Path) -> Result<(), String> {
        let mut on_disk = self.clone();
        if !on_disk.ai.remember_keys {
            on_disk.ai.gemini_key.clear();
            on_disk.ai.openrouter_key.clear();
        }
        // The remembered stamp spots live in their own file (see state.rs); a copy here would only go stale.
        on_disk.engine.spots.clear();
        fs::create_dir_all(dir).map_err(|e| e.to_string())?;
        let json = serde_json::to_string_pretty(&on_disk).map_err(|e| e.to_string())?;
        registry::atomic_write(&dir.join(FILE), json.as_bytes())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(tag: &str) -> std::path::PathBuf {
        let nanos = SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0);
        let d = std::env::temp_dir().join(format!("ember-settings-{tag}-{}-{nanos}", std::process::id()));
        fs::create_dir_all(&d).expect("a temp folder");
        d
    }

    #[test]
    fn settings_from_before_these_options_load_with_them_on() {
        let s: Settings = serde_json::from_str(r#"{"recursive":true,"ai":{"maxCalls":10}}"#).unwrap();
        assert!(s.recursive);
        assert!(s.neighbors, "neighbouring photos are on unless switched off");
        assert!(s.ai.rotate_with_ai, "auto-rotate used the AI whenever a key was set, and still does");
        assert_eq!(s.ai.max_calls, 10);
        let off: Settings = serde_json::from_str(r#"{"neighbors":false,"ai":{"rotateWithAi":false}}"#).unwrap();
        assert!(!off.neighbors && !off.ai.rotate_with_ai);
        let all: Settings = serde_json::from_str("{}").unwrap();
        assert!(all.neighbors && all.ai.rotate_with_ai);
    }

    #[test]
    fn what_is_saved_is_read_back_and_no_temporary_file_is_left() {
        let dir = temp_dir("roundtrip");
        let mut s = Settings::default();
        s.recursive = true;
        s.ai.max_calls = 42;
        s.ai.gemini_key = "secret".into();
        s.save(&dir).unwrap();
        let back = Settings::load(&dir);
        assert!(back.recursive && back.ai.max_calls == 42);
        assert!(back.ai.gemini_key.is_empty(), "keys are not written unless they are remembered");
        let names: Vec<String> = fs::read_dir(&dir).unwrap().flatten().map(|e| e.file_name().to_string_lossy().to_string()).collect();
        assert_eq!(names, vec!["settings.json".to_string()], "{names:?}");
        s.ai.remember_keys = true;
        s.save(&dir).unwrap();
        assert_eq!(Settings::load(&dir).ai.gemini_key, "secret");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_file_that_cannot_be_read_is_kept_aside_not_lost() {
        let dir = temp_dir("bad");
        fs::write(dir.join(FILE), "{ this is not json").unwrap();
        let s = Settings::load(&dir);
        assert!(s.neighbors, "the defaults are used");
        assert!(!dir.join(FILE).exists(), "the damaged file is out of the way");
        let kept: Vec<String> = fs::read_dir(&dir)
            .unwrap()
            .flatten()
            .map(|e| e.file_name().to_string_lossy().to_string())
            .filter(|n| n.starts_with("settings.json.bad-"))
            .collect();
        assert_eq!(kept.len(), 1, "{kept:?}");
        assert_eq!(fs::read_to_string(dir.join(&kept[0])).unwrap(), "{ this is not json");
        // no file at all is just a first run: nothing is renamed or created
        let empty = temp_dir("first");
        let _ = Settings::load(&empty);
        assert_eq!(fs::read_dir(&empty).unwrap().count(), 0);
        let _ = fs::remove_dir_all(&dir);
        let _ = fs::remove_dir_all(&empty);
    }

    #[test]
    fn values_that_make_no_sense_are_put_right() {
        let mut s = Settings::default();
        s.engine.min_year = s.engine.max_year + 1;
        s.ai.batch_size = 500;
        s.ai.gemini_model = "   ".into();
        s.ai.openrouter_model = "  my/model ".into();
        s.appearance.theme = "purple".into();
        s.appearance.seed = "red".into();
        let s = s.sanitized();
        assert!(s.engine.min_year <= s.engine.max_year);
        assert_eq!(s.ai.batch_size, 30);
        assert_eq!(s.ai.gemini_model, AiSettings::default().gemini_model);
        assert_eq!(s.ai.openrouter_model, "my/model");
        assert_eq!(s.appearance.theme, "system");
        assert_eq!(s.appearance.seed, Appearance::default().seed);
        let low = Settings { ai: AiSettings { batch_size: 0, ..Default::default() }, ..Default::default() }.sanitized();
        assert_eq!(low.ai.batch_size, 1);
        let ok = Settings::default().sanitized();
        assert_eq!(ok.appearance.seed, "#E8590C");
    }

    #[test]
    fn only_real_colours_are_taken() {
        assert!(is_hex_colour("#E8590C") && is_hex_colour("#abcdef"));
        assert!(!is_hex_colour("E8590C") && !is_hex_colour("#E8590") && !is_hex_colour("#GGGGGG") && !is_hex_colour(""));
    }
}
