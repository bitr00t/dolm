//! The settings file: a few choices, and never any text.
//!
//! The struct below is the whole file. Every field is a choice from a short
//! list, a number or a path the user picked, so there's nowhere for source
//! or target text to end up. `Settings` has no string field that holds
//! free text, and the test at the bottom fails if one appears.

use std::path::{Path, PathBuf};

use dolm_core::Lang;
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "kebab-case", deny_unknown_fields)]
pub struct Settings {
    /// The model to load at start, by manifest id.
    pub model: Option<String>,
    /// Where the model files are. Unset means the app's data directory.
    pub models_dir: Option<PathBuf>,
    /// Layers on the GPU. Unset means all of them.
    pub gpu_layers: Option<u32>,
    /// Prompt and answer together, per job.
    pub context_tokens: u32,
    /// The direction when there's nothing to detect it from.
    #[serde(with = "lang_code")]
    pub from: Lang,
    #[serde(with = "lang_code")]
    pub to: Lang,
    /// Switch the direction when the source turns out to be the other
    /// language.
    pub detect: bool,
    pub theme: Theme,
    /// Seconds until a copied translation is cleared from the clipboard
    /// again, if it's still there. Zero keeps it. Windows only.
    pub clipboard_clear_seconds: u32,
    /// Let screenshots and screen sharing see the window. Off by default,
    /// so the text stays out of them.
    pub screen_capture: bool,
    /// A glossary file, CSV or TBX. The app reads it for every job and never
    /// writes it.
    pub glossary: Option<PathBuf>,
    /// Translate a paragraph that missed a glossary term once more, right
    /// away, with the term pinned.
    pub pin_missed_terms: bool,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Theme {
    /// Follow the operating system.
    #[default]
    System,
    Light,
    Dark,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            model: Some("hy-mt2-7b-q4_k_m".into()),
            models_dir: None,
            gpu_layers: None,
            context_tokens: 4096,
            from: Lang::En,
            to: Lang::De,
            detect: true,
            theme: Theme::System,
            clipboard_clear_seconds: 30,
            screen_capture: false,
            glossary: None,
            pin_missed_terms: false,
        }
    }
}

impl Settings {
    /// Read the file, or start from the defaults if there's none. A file that
    /// doesn't parse also gives the defaults, and the error, so the app can
    /// say so instead of refusing to start.
    pub fn load(path: &Path) -> (Self, Option<String>) {
        match std::fs::read_to_string(path) {
            Ok(text) => match toml::from_str(&text) {
                Ok(settings) => (settings, None),
                Err(e) => (
                    Self::default(),
                    Some(format!(
                        "{} doesn't parse, using defaults: {e}",
                        path.display()
                    )),
                ),
            },
            Err(_) => (Self::default(), None),
        }
    }

    pub fn save(&self, path: &Path) -> Result<(), String> {
        let text = toml::to_string(self).map_err(|e| e.to_string())?;
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
        }
        std::fs::write(path, text).map_err(|e| format!("{}: {e}", path.display()))
    }

    /// Whether the choices make sense together.
    pub fn validate(&self) -> Result<(), String> {
        if self.from == self.to {
            return Err("the two languages have to differ".into());
        }
        if !(512..=32768).contains(&self.context_tokens) {
            return Err("the context size has to be between 512 and 32768 tokens".into());
        }
        if self.clipboard_clear_seconds > 3600 {
            return Err("the clipboard delay can be an hour at most".into());
        }
        Ok(())
    }
}

/// A language as its two-letter code, the way the file and the UI write it.
pub(crate) mod lang_code {
    use dolm_core::Lang;
    use serde::{Deserialize, Deserializer, Serializer};

    pub fn serialize<S: Serializer>(lang: &Lang, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_str(lang.code())
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<Lang, D::Error> {
        String::deserialize(d)?
            .parse()
            .map_err(serde::de::Error::custom)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settings_round_trip_through_the_file() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("sub").join("settings.toml");
        let settings = Settings {
            model: Some("mock".into()),
            models_dir: Some(dir.path().join("models")),
            gpu_layers: Some(28),
            theme: Theme::Dark,
            ..Settings::default()
        };
        settings.save(&path).unwrap();
        assert_eq!(Settings::load(&path), (settings, None));
    }

    #[test]
    fn a_missing_or_broken_file_gives_the_defaults() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("settings.toml");
        assert_eq!(Settings::load(&path), (Settings::default(), None));
        std::fs::write(&path, "theme = 3").unwrap();
        let (settings, error) = Settings::load(&path);
        assert_eq!(settings, Settings::default());
        assert!(error.unwrap().contains("doesn't parse"));
    }

    #[test]
    fn the_file_has_no_place_for_text() {
        // Every key the file can hold. A new field has to be added here on
        // purpose, and a field for free text doesn't belong in this list.
        let text = toml::to_string(&Settings {
            models_dir: Some("/models".into()),
            gpu_layers: Some(1),
            glossary: Some("/terms.csv".into()),
            ..Settings::default()
        })
        .unwrap();
        let mut keys: Vec<&str> = text
            .lines()
            .filter_map(|l| l.split_once(" = ").map(|(k, _)| k))
            .collect();
        keys.sort_unstable();
        assert_eq!(
            keys,
            [
                "clipboard-clear-seconds",
                "context-tokens",
                "detect",
                "from",
                "glossary",
                "gpu-layers",
                "model",
                "models-dir",
                "pin-missed-terms",
                "screen-capture",
                "theme",
                "to"
            ]
        );
        // And nothing else sneaks in: unknown keys don't parse.
        assert!(toml::from_str::<Settings>("source = \"Kündigung\"").is_err());
    }

    #[test]
    fn nonsense_is_refused() {
        let same = Settings {
            to: Lang::En,
            ..Settings::default()
        };
        assert!(same.validate().is_err());
        let tiny = Settings {
            context_tokens: 100,
            ..Settings::default()
        };
        assert!(tiny.validate().is_err());
        let forever = Settings {
            clipboard_clear_seconds: 86_400,
            ..Settings::default()
        };
        assert!(forever.validate().is_err());
        assert!(Settings::default().validate().is_ok());
    }
}
