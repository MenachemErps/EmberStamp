//! Settings, saved as JSON in the app's config folder. API keys are only written to disk when
//! you switch on "Remember keys on this PC"; otherwise they live in memory for this session.

use ember_core::export::ExportOptions;
use ember_core::EngineOptions;
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::Path;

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

impl Settings {
    pub fn load(dir: &Path) -> Settings {
        fs::read_to_string(dir.join(FILE))
            .ok()
            .and_then(|s| serde_json::from_str(&s).ok())
            .unwrap_or_default()
    }

    pub fn save(&self, dir: &Path) -> Result<(), String> {
        let mut on_disk = self.clone();
        if !on_disk.ai.remember_keys {
            on_disk.ai.gemini_key.clear();
            on_disk.ai.openrouter_key.clear();
        }
        fs::create_dir_all(dir).map_err(|e| e.to_string())?;
        let json = serde_json::to_string_pretty(&on_disk).map_err(|e| e.to_string())?;
        fs::write(dir.join(FILE), json).map_err(|e| e.to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
}
