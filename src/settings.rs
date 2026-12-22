//! User preferences that survive a restart.
//!
//! The file lives at `%APPDATA%\PickUsSomeApp\ui-state.json` (falling back to
//! the application data folder). Everything is optional: a missing file, a
//! corrupt file or a theme removed in a newer release all fall back to the
//! defaults, so an old `ui-state.json` can never stop PUSA from starting.
//!
//! Defaults on a fresh install: Light theme with animations enabled. The user's
//! choices are written immediately when they change.

use std::collections::BTreeMap;
use std::env;
use std::fs;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use crate::core;
use crate::i18n::Lang;
use crate::theme::ThemeKind;

/// Stable identifiers for the workflow tabs. The GUI maps them to labels;
/// keeping the keys in this module lets an old `ui-state.json` survive a label
/// change or a removed tab. Capture & Back up comes first on a fresh install
/// and UnpackPMA comes last.
pub const DEFAULT_TAB_ORDER: &[&str] = &[
    "capture",
    "restore",
    "leftovers",
    "autoruns",
    "protection",
    "unpack",
];

/// Autoruns, Protection and UnpackPMA are advanced tools and hidden until the
/// user enables them in Settings; Capture, Restore and Leftovers are shown on
/// a fresh install.
pub const DEFAULT_HIDDEN_TABS: &[&str] = &["autoruns", "protection", "unpack"];

/// Bumped when the default tab layout changes so an older `ui-state.json`
/// adopts the new order once (Capture & Back up first, UnpackPMA last and
/// advanced tabs hidden by default).
pub const CURRENT_LAYOUT_VERSION: u32 = 4;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Settings {
    pub theme: ThemeKind,
    /// Interface language. English is the default; Azerbaijani is complete
    /// including the guided hints and dynamic status messages.
    pub language: Lang,
    /// Fade/slide/typing effects. Turning them off makes every screen and the
    /// log update instantly, which is what slow PCs need.
    pub animations: bool,
    /// Folder used by the next file/folder picker and by the output fields, so
    /// the app reopens where the user last saved or opened a file.
    pub last_dir: String,
    /// When true, visible tabs are ordered by `tab_usage` (most used first).
    /// Ties keep the manual order below.
    pub sort_tabs_by_usage: bool,
    /// Manual tab order. Hidden tabs stay in this list so they reappear in the
    /// same place when the user shows them again.
    pub tab_order: Vec<String>,
    /// Tabs the user chose not to show. The active tab can never be the only
    /// hidden tab; the GUI always keeps at least one tab visible.
    pub hidden_tabs: Vec<String>,
    /// Number of times each tab's main action button was pressed. Used only
    /// when `sort_tabs_by_usage` is enabled; switching tabs does not count.
    pub tab_usage: BTreeMap<String, u64>,
    /// Check GitHub for a newer release automatically when PUSA starts.
    pub auto_check_updates: bool,
    /// Guided bubble hints are allowed to run.
    pub hints_enabled: bool,
    /// True after the first-run guided tour has been finished or skipped.
    pub hints_completed: bool,
    /// Start the real-time behavioural monitor when PUSA launches.
    pub realtime_protection: bool,
    /// Let the monitor block, quarantine and remove sources of High/Medium
    /// findings automatically.
    pub auto_block_threats: bool,
    /// Internal schema marker for one-time tab-layout migrations.
    pub layout_version: u32,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            theme: ThemeKind::Light,
            language: Lang::English,
            animations: true,
            last_dir: String::new(),
            sort_tabs_by_usage: true,
            tab_order: DEFAULT_TAB_ORDER
                .iter()
                .map(|key| key.to_string())
                .collect(),
            hidden_tabs: DEFAULT_HIDDEN_TABS
                .iter()
                .map(|key| key.to_string())
                .collect(),
            tab_usage: BTreeMap::new(),
            auto_check_updates: true,
            hints_enabled: true,
            hints_completed: false,
            realtime_protection: true,
            auto_block_threats: true,
            layout_version: CURRENT_LAYOUT_VERSION,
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
    language: Option<String>,
    #[serde(default)]
    animations: Option<bool>,
    #[serde(default)]
    last_dir: Option<String>,
    #[serde(default)]
    sort_tabs_by_usage: Option<bool>,
    #[serde(default)]
    tab_order: Option<Vec<String>>,
    #[serde(default)]
    hidden_tabs: Option<Vec<String>>,
    #[serde(default)]
    tab_usage: Option<BTreeMap<String, u64>>,
    #[serde(default)]
    auto_check_updates: Option<bool>,
    #[serde(default)]
    hints_enabled: Option<bool>,
    #[serde(default)]
    hints_completed: Option<bool>,
    #[serde(default)]
    realtime_protection: Option<bool>,
    #[serde(default)]
    auto_block_threats: Option<bool>,
    #[serde(default)]
    layout_version: Option<u32>,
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

fn clean_keys(values: Vec<String>) -> Vec<String> {
    let mut out = Vec::new();
    for value in values {
        let key = value.trim().to_ascii_lowercase();
        if !key.is_empty() && !out.contains(&key) {
            out.push(key);
        }
    }
    out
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
    if let Some(language) = stored.language.as_deref().and_then(Lang::from_key) {
        settings.language = language;
    }
    if let Some(animations) = stored.animations {
        settings.animations = animations;
    }
    if let Some(dir) = stored.last_dir {
        settings.last_dir = dir.trim().to_string();
    }
    if let Some(sort) = stored.sort_tabs_by_usage {
        settings.sort_tabs_by_usage = sort;
    }
    if let Some(order) = stored.tab_order {
        let order = clean_keys(order);
        if !order.is_empty() {
            settings.tab_order = order;
        }
    }
    if let Some(hidden) = stored.hidden_tabs {
        settings.hidden_tabs = clean_keys(hidden);
    }
    if let Some(usage) = stored.tab_usage {
        settings.tab_usage = usage
            .into_iter()
            .filter_map(|(key, count)| {
                let key = key.trim().to_ascii_lowercase();
                (count > 0 && !key.is_empty()).then_some((key, count))
            })
            .collect();
    }
    if let Some(auto) = stored.auto_check_updates {
        settings.auto_check_updates = auto;
    }
    if let Some(enabled) = stored.hints_enabled {
        settings.hints_enabled = enabled;
    }
    if let Some(completed) = stored.hints_completed {
        settings.hints_completed = completed;
    }
    if let Some(realtime) = stored.realtime_protection {
        settings.realtime_protection = realtime;
    }
    if let Some(auto_block) = stored.auto_block_threats {
        settings.auto_block_threats = auto_block;
    }
    // Older files have no layout_version (or an older one): apply the new
    // default order once so Capture & Back up is first and UnpackPMA is last,
    // and keep advanced tools hidden without discarding any other tabs the
    // user already chose to hide.
    let version = stored.layout_version.unwrap_or(1);
    if version < 3 {
        settings.tab_order = DEFAULT_TAB_ORDER
            .iter()
            .map(|key| key.to_string())
            .collect();
        for key in DEFAULT_HIDDEN_TABS {
            if !settings.hidden_tabs.iter().any(|hidden| hidden == key) {
                settings.hidden_tabs.push((*key).to_string());
            }
        }
        settings.layout_version = CURRENT_LAYOUT_VERSION;
    } else if version < CURRENT_LAYOUT_VERSION {
        // Layout 3 already hid UnpackPMA by default and kept the user's choice
        // for it; hide the tabs that became hidden by default and keep the
        // user's custom order and other hidden tabs.
        for key in ["autoruns", "protection"] {
            if !settings.hidden_tabs.iter().any(|hidden| hidden == key) {
                settings.hidden_tabs.push(key.to_string());
            }
        }
        settings.layout_version = CURRENT_LAYOUT_VERSION;
    } else {
        settings.layout_version = version;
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
        language: &'a str,
        animations: bool,
        last_dir: &'a str,
        sort_tabs_by_usage: bool,
        tab_order: &'a [String],
        hidden_tabs: &'a [String],
        tab_usage: &'a BTreeMap<String, u64>,
        auto_check_updates: bool,
        hints_enabled: bool,
        hints_completed: bool,
        realtime_protection: bool,
        auto_block_threats: bool,
        layout_version: u32,
    }

    let path = config_path();
    if let Some(parent) = path.parent() {
        let _ = fs::create_dir_all(parent);
    }
    let out = Out {
        theme: settings.theme.key(),
        language: settings.language.key(),
        animations: settings.animations,
        last_dir: &settings.last_dir,
        sort_tabs_by_usage: settings.sort_tabs_by_usage,
        tab_order: &settings.tab_order,
        hidden_tabs: &settings.hidden_tabs,
        tab_usage: &settings.tab_usage,
        auto_check_updates: settings.auto_check_updates,
        hints_enabled: settings.hints_enabled,
        hints_completed: settings.hints_completed,
        realtime_protection: settings.realtime_protection,
        auto_block_threats: settings.auto_block_threats,
        layout_version: settings.layout_version,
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
        assert_eq!(defaults.language, Lang::English);
        assert!(defaults.animations);
        assert!(defaults.sort_tabs_by_usage);
        assert_eq!(defaults.tab_order.len(), DEFAULT_TAB_ORDER.len());
        assert_eq!(
            defaults
                .tab_order
                .iter()
                .map(String::as_str)
                .collect::<Vec<_>>(),
            vec![
                "capture",
                "restore",
                "leftovers",
                "autoruns",
                "protection",
                "unpack"
            ]
        );
        assert_eq!(
            defaults.hidden_tabs,
            vec!["autoruns", "protection", "unpack"]
        );
        assert!(defaults.auto_check_updates);
        assert!(defaults.hints_enabled);
        assert!(!defaults.hints_completed);
        assert!(defaults.realtime_protection);
        assert!(defaults.auto_block_threats);
    }

    #[test]
    fn old_layout_migrates_once_to_capture_first_and_advanced_tabs_hidden() {
        let parsed = parse(
            r#"{
                "tab_order": ["unpack", "capture", "restore", "leftovers"],
                "hidden_tabs": ["leftovers"],
                "hints_enabled": false
            }"#,
        );
        assert_eq!(
            parsed.tab_order,
            DEFAULT_TAB_ORDER
                .iter()
                .map(|k| k.to_string())
                .collect::<Vec<_>>()
        );
        assert_eq!(
            parsed.hidden_tabs,
            vec!["leftovers", "autoruns", "protection", "unpack"]
        );
        assert_eq!(parsed.layout_version, CURRENT_LAYOUT_VERSION);
        assert!(!parsed.hints_enabled);

        // A layout-3 file keeps its custom order; Autoruns and Protection
        // become hidden by default, while an explicitly enabled UnpackPMA
        // stays visible.
        let parsed = parse(
            r#"{"layout_version":3,"tab_order":["autoruns","capture","protection","restore","leftovers","unpack"],"hidden_tabs":[]}"#,
        );
        assert_eq!(parsed.tab_order[0], "autoruns");
        assert_eq!(parsed.hidden_tabs, vec!["autoruns", "protection"]);
        assert_eq!(parsed.layout_version, CURRENT_LAYOUT_VERSION);

        // A file already at the current layout keeps the user's hidden tabs,
        // including an empty set when the user enabled every tab.
        let parsed = parse(
            r#"{"layout_version":4,"tab_order":["autoruns","capture","protection","restore","leftovers","unpack"]}"#,
        );
        assert_eq!(parsed.tab_order[0], "autoruns");
        assert_eq!(parsed.hidden_tabs, vec!["autoruns", "protection", "unpack"]);

        let parsed = parse(r#"{"layout_version":4,"hidden_tabs":[]}"#);
        assert!(parsed.hidden_tabs.is_empty());
    }

    #[test]
    fn language_is_persisted_and_unknown_values_fall_back() {
        assert_eq!(parse(r#"{"language":"az"}"#).language, Lang::Azerbaijani);
        assert_eq!(
            parse(r#"{"language":"azerbaycanca"}"#).language,
            Lang::Azerbaijani
        );
        assert_eq!(parse(r#"{"language":"en"}"#).language, Lang::English);
        assert_eq!(parse(r#"{"language":"xx"}"#).language, Lang::English);
        assert_eq!(parse(r#"{"language":12}"#).language, Lang::English);
    }

    #[test]
    fn reads_a_saved_file() {
        let parsed = parse(r#"{"theme":"ocean","language":"az","animations":false}"#);
        assert_eq!(parsed.theme, ThemeKind::Ocean);
        assert_eq!(parsed.language, Lang::Azerbaijani);
        assert!(!parsed.animations);
    }

    #[test]
    fn removed_theme_falls_back_to_light() {
        let parsed = parse(r#"{"theme":"metallic","animations":true}"#);
        assert_eq!(parsed.theme, ThemeKind::Light);
        assert!(parsed.sort_tabs_by_usage);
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
    fn tab_preferences_round_trip() {
        let parsed = parse(
            r#"{
                "layout_version": 4,
                "language": "az",
                "sort_tabs_by_usage": true,
                "tab_order": ["autoruns", "unpack", "capture", "protection", "restore", "leftovers"],
                "hidden_tabs": ["restore", "leftovers"],
                "tab_usage": {"autoruns": 9, "unpack": 2},
                "auto_check_updates": false,
                "hints_enabled": false,
                "hints_completed": true,
                "realtime_protection": false,
                "auto_block_threats": false
            }"#,
        );
        assert!(parsed.sort_tabs_by_usage);
        assert_eq!(parsed.language, Lang::Azerbaijani);
        assert_eq!(parsed.tab_order[0], "autoruns");
        assert_eq!(parsed.hidden_tabs, vec!["restore", "leftovers"]);
        assert_eq!(parsed.tab_usage.get("autoruns"), Some(&9));
        assert_eq!(parsed.tab_usage.get("unpack"), Some(&2));
        assert!(!parsed.auto_check_updates);
        assert!(!parsed.hints_enabled);
        assert!(parsed.hints_completed);
        assert!(!parsed.realtime_protection);
        assert!(!parsed.auto_block_threats);
    }

    #[test]
    fn round_trips_through_disk() {
        let old = env::var_os("APPDATA");
        let root = std::env::temp_dir().join(format!("pusa_settings_test_{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        env::set_var("APPDATA", &root);

        let mut chosen = Settings {
            theme: ThemeKind::Midnight,
            language: Lang::Azerbaijani,
            animations: false,
            last_dir: r"C:\Users\Test\Documents".to_string(),
            ..Settings::default()
        };
        chosen.sort_tabs_by_usage = true;
        chosen.tab_order.swap(0, 1);
        chosen.hidden_tabs.push("leftovers".to_string());
        chosen.tab_usage.insert("capture".to_string(), 12);
        chosen.auto_check_updates = false;
        chosen.hints_completed = true;
        chosen.auto_block_threats = false;
        save(&chosen);
        assert_eq!(load(), chosen);

        match old {
            Some(value) => env::set_var("APPDATA", value),
            None => env::remove_var("APPDATA"),
        }
        let _ = fs::remove_dir_all(&root);
    }
}
