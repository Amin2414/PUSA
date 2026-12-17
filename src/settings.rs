//! User preferences that survive a restart.
//!
//! The file lives at `%APPDATA%\PickUsSomeApp\ui-state.json` (falling back to
//! the application data folder). Everything is optional: a missing file, a
//! corrupt file or a theme removed in a newer release all fall back to the
//! defaults, so an old `ui-state.json` can never stop PUSA from starting.
//!
//! Defaults on a fresh install: Light theme with animations enabled. The user's
//! choices are written immediately when they change.

use std::env;
use std::fs;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use crate::core;
use crate::theme::ThemeKind;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Settings {
    pub theme: ThemeKind,
    /// Fade/slide/typing effects. Turning them off makes every screen and the
    /// log update instantly, which is what slow PCs need.
    pub animations: bool,
    /// Folder used by the next file/folder picker and by the output fields, so
    /// the app reopens where the user last saved or opened a file.
    pub last_dir: String,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            theme: ThemeKind::Light,
            animations: true,
            last_dir: String::new(),
        }
    }
}

/// On-disk shape. The theme is stored as a stable string so themes can be
/// added or removed without breaking older files.
#[derive(Default, Serialize, Deserialize)]
struct Stored {
    #[serde(default)]
    theme: Option<String>,
    #[serde(default)]
    animations: Option<bool>,
    #[serde(default)]
    last_dir: Option<String>,
}

fn config_path() -> PathBuf {
    if let Ok(appdata) = env::var("APPDATA") {
        if !appdata.trim().is_empty() {
            return PathBuf::from(appdata)
                .join("PickUsSomeApp")
                .join("ui-state.json");
        }
    }
    core::data_dir().join("ui-state.json")
}

/// Parse a stored file. Unknown themes (such as the removed `metallic`) and
/// missing fields fall back per-field instead of discarding the whole file.
fn parse(text: &str) -> Settings {
    let Ok(stored) = serde_json::from_str::<Stored>(text) else {
        return Settings::default();
    };
    let mut settings = Settings::default();
    if let Some(theme) = stored.theme.as_deref().and_then(ThemeKind::from_key) {
        settings.theme = theme;
    }
    if let Some(animations) = stored.animations {
        settings.animations = animations;
    }
    if let Some(dir) = stored.last_dir {
        settings.last_dir = dir.trim().to_string();
    }
    settings
}

/// Load the saved preferences, or the defaults on the first launch.
pub fn load() -> Settings {
    fs::read_to_string(config_path())
        .map(|text| parse(&text))
        .unwrap_or_default()
}

/// Remember the current preferences for the next launch.
pub fn save(settings: &Settings) {
    #[derive(Serialize)]
    struct Out<'a> {
        theme: &'a str,
        animations: bool,
        last_dir: &'a str,
    }

    let path = config_path();
    if let Some(parent) = path.parent() {
        let _ = fs::create_dir_all(parent);
    }
    let out = Out {
        theme: settings.theme.key(),
        animations: settings.animations,
        last_dir: &settings.last_dir,
    };
    if let Ok(text) = serde_json::to_string_pretty(&out) {
        let _ = fs::write(path, text);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_are_light_with_animations() {
        let defaults = Settings::default();
        assert_eq!(defaults.theme, ThemeKind::Light);
        assert!(defaults.animations);
    }

    #[test]
    fn reads_a_saved_file() {
        let parsed = parse(r#"{"theme":"ocean","animations":false}"#);
        assert_eq!(parsed.theme, ThemeKind::Ocean);
        assert!(!parsed.animations);
    }

    #[test]
    fn removed_theme_falls_back_to_light() {
        let parsed = parse(r#"{"theme":"metallic","animations":true}"#);
        assert_eq!(parsed.theme, ThemeKind::Light);
        assert!(parsed.animations);
    }

    #[test]
    fn partial_and_corrupt_files_keep_defaults() {
        let parsed = parse(r#"{"animations":false}"#);
        assert_eq!(parsed.theme, ThemeKind::Light);
        assert!(!parsed.animations);

        let parsed = parse("not json");
        assert_eq!(parsed, Settings::default());
    }

    #[test]
    fn round_trips_through_disk() {
        let old = env::var_os("APPDATA");
        let root = std::env::temp_dir().join(format!("pusa_settings_test_{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        env::set_var("APPDATA", &root);

        let chosen = Settings {
            theme: ThemeKind::Midnight,
            animations: false,
            last_dir: r"C:\Users\Test\Documents".to_string(),
        };
        save(&chosen);
        assert_eq!(load(), chosen);

        match old {
            Some(value) => env::set_var("APPDATA", value),
            None => env::remove_var("APPDATA"),
        }
        let _ = fs::remove_dir_all(&root);
    }
}
