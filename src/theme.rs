//! GUI colour themes and their persistence.
//!
//! PUSA offers a handful of hand-tuned dark and light palettes. The chosen
//! theme is stored under `%APPDATA%\PickUsSomeApp\ui-state.json` (falling back
//! to the application data folder) so the next launch starts where the user
//! left off.

use std::env;
use std::fs;
use std::path::PathBuf;

use eframe::egui::{self, Color32, Stroke, Visuals};
use serde::{Deserialize, Serialize};

use crate::core;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ThemeKind {
    Dark,
    Midnight,
    Ocean,
    #[default]
    Metallic,
    Metallica,
    Light,
    Solarized,
    Sand,
}

impl ThemeKind {
    pub const ALL: [ThemeKind; 8] = [
        ThemeKind::Dark,
        ThemeKind::Midnight,
        ThemeKind::Ocean,
        ThemeKind::Metallic,
        ThemeKind::Metallica,
        ThemeKind::Light,
        ThemeKind::Solarized,
        ThemeKind::Sand,
    ];

    pub fn label(self) -> &'static str {
        match self {
            ThemeKind::Dark => "Dark",
            ThemeKind::Midnight => "Midnight",
            ThemeKind::Ocean => "Ocean",
            ThemeKind::Metallic => "Metallic Dark",
            ThemeKind::Metallica => "Metallica",
            ThemeKind::Light => "Light",
            ThemeKind::Solarized => "Solarized Light",
            ThemeKind::Sand => "Warm Sand",
        }
    }

    pub fn is_dark(self) -> bool {
        matches!(
            self,
            ThemeKind::Dark
                | ThemeKind::Midnight
                | ThemeKind::Ocean
                | ThemeKind::Metallic
                | ThemeKind::Metallica
        )
    }

    /// Whether the theme paints the metal-plate texture behind its panels.
    pub fn uses_metal_plate(self) -> bool {
        self == ThemeKind::Metallic
    }
}

#[derive(Default, Serialize, Deserialize)]
struct UiState {
    #[serde(default)]
    theme: ThemeKind,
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

/// Load the last theme, falling back to Metallic Dark for a fresh install.
pub fn load() -> ThemeKind {
    fs::read_to_string(config_path())
        .ok()
        .and_then(|text| serde_json::from_str::<UiState>(&text).ok())
        .map(|state| state.theme)
        .unwrap_or_default()
}

/// Remember the selected theme for the next launch.
pub fn save(theme: ThemeKind) {
    let path = config_path();
    if let Some(parent) = path.parent() {
        let _ = fs::create_dir_all(parent);
    }
    if let Ok(text) = serde_json::to_string_pretty(&UiState { theme }) {
        let _ = fs::write(path, text);
    }
}

pub fn apply(ctx: &egui::Context, theme: ThemeKind) {
    ctx.set_visuals(visuals(theme));
}

struct Palette {
    dark: bool,
    panel: Color32,
    window: Color32,
    extreme: Color32,
    faint: Color32,
    widget: Color32,
    widget_hover: Color32,
    widget_active: Color32,
    text: Color32,
    weak_text: Color32,
    border: Color32,
    accent: Color32,
}

fn rgb(r: u8, g: u8, b: u8) -> Color32 {
    Color32::from_rgb(r, g, b)
}

fn palette(theme: ThemeKind) -> Palette {
    match theme {
        ThemeKind::Dark => Palette {
            dark: true,
            panel: rgb(0x1e, 0x1f, 0x22),
            window: rgb(0x26, 0x28, 0x2c),
            extreme: rgb(0x14, 0x15, 0x17),
            faint: rgb(0x2b, 0x2d, 0x31),
            widget: rgb(0x30, 0x33, 0x38),
            widget_hover: rgb(0x3a, 0x3e, 0x44),
            widget_active: rgb(0x45, 0x4a, 0x52),
            text: rgb(0xe6, 0xe6, 0xe6),
            weak_text: rgb(0xa8, 0xac, 0xb3),
            border: rgb(0x3d, 0x41, 0x48),
            accent: rgb(0x4f, 0x9d, 0xff),
        },
        ThemeKind::Midnight => Palette {
            dark: true,
            panel: rgb(0x0d, 0x11, 0x17),
            window: rgb(0x16, 0x1b, 0x22),
            extreme: rgb(0x01, 0x04, 0x09),
            faint: rgb(0x21, 0x26, 0x2d),
            widget: rgb(0x21, 0x26, 0x2d),
            widget_hover: rgb(0x2d, 0x33, 0x3b),
            widget_active: rgb(0x39, 0x41, 0x4b),
            text: rgb(0xc9, 0xd1, 0xd9),
            weak_text: rgb(0x8b, 0x94, 0x9e),
            border: rgb(0x30, 0x36, 0x3d),
            accent: rgb(0x58, 0xa6, 0xff),
        },
        ThemeKind::Ocean => Palette {
            dark: true,
            panel: rgb(0x0f, 0x1e, 0x28),
            window: rgb(0x16, 0x30, 0x3f),
            extreme: rgb(0x08, 0x13, 0x1a),
            faint: rgb(0x1d, 0x3a, 0x4b),
            widget: rgb(0x1b, 0x35, 0x45),
            widget_hover: rgb(0x25, 0x46, 0x59),
            widget_active: rgb(0x2f, 0x57, 0x6c),
            text: rgb(0xd9, 0xed, 0xf7),
            weak_text: rgb(0x96, 0xb8, 0xc9),
            border: rgb(0x2a, 0x4c, 0x5f),
            accent: rgb(0x34, 0xc3, 0xc9),
        },
        ThemeKind::Metallic => Palette {
            // Gunmetal and brushed-steel tones sampled from the PUSA icon:
            // near-black shadow, blue-grey panels and the arrow's steel-blue
            // highlight for selection and focus.
            dark: true,
            panel: rgb(0x12, 0x18, 0x1a),
            window: rgb(0x1a, 0x22, 0x25),
            extreme: rgb(0x08, 0x0c, 0x0e),
            faint: rgb(0x21, 0x2b, 0x2f),
            widget: rgb(0x28, 0x34, 0x39),
            widget_hover: rgb(0x35, 0x44, 0x4b),
            widget_active: rgb(0x42, 0x53, 0x5c),
            text: rgb(0xde, 0xe7, 0xeb),
            weak_text: rgb(0xa6, 0xb8, 0xc1),
            border: rgb(0x40, 0x51, 0x59),
            accent: rgb(0x70, 0xba, 0xe8),
        },
        ThemeKind::Metallica => Palette {
            // Inspired by the St. Anger cover: charred brown-black metal,
            // blazing orange highlights and red-hot selection.
            dark: true,
            panel: rgb(0x1b, 0x0f, 0x0b),
            window: rgb(0x2a, 0x14, 0x0d),
            extreme: rgb(0x0c, 0x05, 0x03),
            faint: rgb(0x3a, 0x1a, 0x10),
            widget: rgb(0x4d, 0x1f, 0x12),
            widget_hover: rgb(0x6b, 0x2a, 0x16),
            widget_active: rgb(0x8e, 0x34, 0x19),
            text: rgb(0xff, 0xe4, 0xcf),
            weak_text: rgb(0xd3, 0xa4, 0x88),
            border: rgb(0x7a, 0x34, 0x18),
            accent: rgb(0xff, 0x6b, 0x1a),
        },
        ThemeKind::Light => Palette {
            dark: false,
            panel: rgb(0xf4, 0xf4, 0xf4),
            window: rgb(0xff, 0xff, 0xff),
            extreme: rgb(0xe6, 0xe6, 0xe6),
            faint: rgb(0xed, 0xed, 0xed),
            widget: rgb(0xeb, 0xeb, 0xeb),
            widget_hover: rgb(0xe0, 0xe6, 0xef),
            widget_active: rgb(0xd3, 0xde, 0xee),
            text: rgb(0x20, 0x20, 0x20),
            weak_text: rgb(0x60, 0x60, 0x60),
            border: rgb(0xc8, 0xc8, 0xc8),
            accent: rgb(0x2f, 0x6f, 0xd0),
        },
        ThemeKind::Solarized => Palette {
            dark: false,
            panel: rgb(0xfd, 0xf6, 0xe3),
            window: rgb(0xff, 0xfa, 0xf0),
            extreme: rgb(0xee, 0xe8, 0xd5),
            faint: rgb(0xf5, 0xef, 0xdc),
            widget: rgb(0xf1, 0xea, 0xd6),
            widget_hover: rgb(0xe7, 0xdf, 0xc8),
            widget_active: rgb(0xdd, 0xd4, 0xbb),
            text: rgb(0x3f, 0x51, 0x57),
            weak_text: rgb(0x65, 0x7b, 0x83),
            border: rgb(0xd8, 0xcf, 0xb6),
            accent: rgb(0x26, 0x8b, 0xd2),
        },
        ThemeKind::Sand => Palette {
            dark: false,
            panel: rgb(0xee, 0xe7, 0xdb),
            window: rgb(0xf8, 0xf3, 0xea),
            extreme: rgb(0xe2, 0xd8, 0xc8),
            faint: rgb(0xe8, 0xdf, 0xd2),
            widget: rgb(0xe8, 0xdf, 0xd2),
            widget_hover: rgb(0xde, 0xd3, 0xc2),
            widget_active: rgb(0xd3, 0xc6, 0xb2),
            text: rgb(0x3b, 0x33, 0x2a),
            weak_text: rgb(0x6e, 0x63, 0x56),
            border: rgb(0xcf, 0xc2, 0xae),
            accent: rgb(0xa2, 0x70, 0x3f),
        },
    }
}

fn visuals(theme: ThemeKind) -> Visuals {
    let p = palette(theme);
    let mut v = if p.dark {
        Visuals::dark()
    } else {
        Visuals::light()
    };

    v.dark_mode = p.dark;
    v.panel_fill = p.panel;
    v.window_fill = p.window;
    v.extreme_bg_color = p.extreme;
    v.faint_bg_color = p.faint;
    v.text_edit_bg_color = Some(p.extreme);
    v.weak_text_color = Some(p.weak_text);
    v.hyperlink_color = p.accent;
    v.window_stroke = Stroke::new(1.0, p.border);

    v.selection.bg_fill = p.accent.gamma_multiply(0.35);
    v.selection.stroke = Stroke::new(1.0, p.accent);

    v.widgets.noninteractive.bg_fill = p.window;
    v.widgets.noninteractive.weak_bg_fill = p.panel;
    v.widgets.noninteractive.bg_stroke = Stroke::new(1.0, p.border);
    v.widgets.noninteractive.fg_stroke = Stroke::new(1.0, p.text);

    v.widgets.inactive.bg_fill = p.widget;
    v.widgets.inactive.weak_bg_fill = p.widget;
    v.widgets.inactive.bg_stroke = Stroke::new(1.0, p.border);
    v.widgets.inactive.fg_stroke = Stroke::new(1.0, p.text);

    v.widgets.hovered.bg_fill = p.widget_hover;
    v.widgets.hovered.weak_bg_fill = p.widget_hover;
    v.widgets.hovered.bg_stroke = Stroke::new(1.0, p.accent);
    v.widgets.hovered.fg_stroke = Stroke::new(1.5, p.text);

    v.widgets.active.bg_fill = p.widget_active;
    v.widgets.active.weak_bg_fill = p.widget_active;
    v.widgets.active.bg_stroke = Stroke::new(1.0, p.accent);
    v.widgets.active.fg_stroke = Stroke::new(1.5, p.text);

    v.widgets.open.bg_fill = p.widget_hover;
    v.widgets.open.weak_bg_fill = p.widget_hover;

    v
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_theme_has_a_label() {
        for theme in ThemeKind::ALL {
            assert!(!theme.label().trim().is_empty());
        }
    }

    #[test]
    fn default_is_metallic_dark() {
        assert_eq!(ThemeKind::default(), ThemeKind::Metallic);
    }

    #[test]
    fn metallic_is_a_dark_theme() {
        assert!(ThemeKind::Metallic.is_dark());
        assert_eq!(ThemeKind::Metallic.label(), "Metallic Dark");
        assert_eq!(ThemeKind::ALL.len(), 8);
    }

    #[test]
    fn metallica_is_a_dark_theme() {
        assert!(ThemeKind::Metallica.is_dark());
        assert_eq!(ThemeKind::Metallica.label(), "Metallica");
        assert!(!ThemeKind::Metallica.uses_metal_plate());
    }

    #[test]
    fn only_metallic_uses_the_metal_plate() {
        for theme in ThemeKind::ALL {
            assert_eq!(
                theme.uses_metal_plate(),
                theme == ThemeKind::Metallic,
                "{:?}",
                theme
            );
        }
    }

    #[test]
    fn dark_flags_match_palette() {
        for theme in ThemeKind::ALL {
            assert_eq!(theme.is_dark(), palette(theme).dark, "{:?}", theme);
        }
    }

    #[test]
    fn remembers_the_selected_theme() {
        let old = env::var_os("APPDATA");
        let root = std::env::temp_dir().join(format!("pusa_theme_test_{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        env::set_var("APPDATA", &root);

        save(ThemeKind::Ocean);
        assert_eq!(load(), ThemeKind::Ocean);
        save(ThemeKind::Sand);
        assert_eq!(load(), ThemeKind::Sand);

        match old {
            Some(value) => env::set_var("APPDATA", value),
            None => env::remove_var("APPDATA"),
        }
        let _ = fs::remove_dir_all(&root);
    }
}
