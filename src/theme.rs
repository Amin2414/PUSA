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
    Midnight,
    Ocean,
    #[default]
    Metallic,
    Light,
}

impl ThemeKind {
    pub const ALL: [ThemeKind; 4] = [
        ThemeKind::Metallic,
        ThemeKind::Midnight,
        ThemeKind::Ocean,
        ThemeKind::Light,
    ];

    pub fn label(self) -> &'static str {
        match self {
            ThemeKind::Midnight => "Midnight",
            ThemeKind::Ocean => "Ocean",
            ThemeKind::Metallic => "Metallic Dark",
            ThemeKind::Light => "Light",
        }
    }

    pub fn is_dark(self) -> bool {
        matches!(
            self,
            ThemeKind::Midnight | ThemeKind::Ocean | ThemeKind::Metallic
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
        ThemeKind::Midnight => Palette {
            // Indigo night sky: violet-blue panels and a lavender accent, so
            // this theme is clearly distinct from the teal Ocean theme.
            dark: true,
            panel: rgb(0x0e, 0x10, 0x20),
            window: rgb(0x16, 0x1a, 0x30),
            extreme: rgb(0x07, 0x08, 0x12),
            faint: rgb(0x1b, 0x20, 0x38),
            widget: rgb(0x1c, 0x22, 0x40),
            widget_hover: rgb(0x27, 0x2f, 0x52),
            widget_active: rgb(0x33, 0x3d, 0x68),
            text: rgb(0xd6, 0xd9, 0xf2),
            weak_text: rgb(0x9a, 0xa0, 0xc8),
            border: rgb(0x33, 0x3a, 0x60),
            accent: rgb(0x8c, 0x7d, 0xff),
        },
        ThemeKind::Ocean => Palette {
            // Deep sea green rather than the old blue-grey: green-tinted
            // panels with an aqua accent separate it from Midnight.
            dark: true,
            panel: rgb(0x07, 0x1b, 0x1c),
            window: rgb(0x0d, 0x2a, 0x2b),
            extreme: rgb(0x03, 0x10, 0x0f),
            faint: rgb(0x12, 0x33, 0x32),
            widget: rgb(0x12, 0x3a, 0x38),
            widget_hover: rgb(0x1a, 0x4a, 0x47),
            widget_active: rgb(0x23, 0x60, 0x59),
            text: rgb(0xd2, 0xf2, 0xea),
            weak_text: rgb(0x8b, 0xc4, 0xb8),
            border: rgb(0x23, 0x54, 0x50),
            accent: rgb(0x35, 0xd6, 0xb0),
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
        ThemeKind::Light => Palette {
            // Near-white paper with cool grey panels. The darker text, borders
            // and accent keep every line and label readable on a bright screen.
            dark: false,
            panel: rgb(0xf3, 0xf5, 0xf7),
            window: rgb(0xff, 0xff, 0xff),
            extreme: rgb(0xee, 0xf1, 0xf4),
            faint: rgb(0xe9, 0xed, 0xf1),
            widget: rgb(0xe4, 0xe8, 0xec),
            widget_hover: rgb(0xd8, 0xe2, 0xee),
            widget_active: rgb(0xc9, 0xd7, 0xe6),
            text: rgb(0x15, 0x1b, 0x22),
            weak_text: rgb(0x4a, 0x55, 0x63),
            border: rgb(0x9f, 0xb0, 0xc0),
            accent: rgb(0x1d, 0x5f, 0xa8),
        },
    }
}

/// Colour used for section headlines. The accent keeps headings clearly
/// separated from body text while staying readable in every theme.
pub fn heading_color(theme: ThemeKind) -> Color32 {
    palette(theme).accent
}

/// Fill and border for the frame that holds the workflow tabs. The window
/// colour lifts the strip above the panel behind it in every palette.
pub fn tab_strip_colors(theme: ThemeKind) -> (Color32, Color32) {
    let p = palette(theme);
    (p.window, p.border)
}

/// Fill and border used to group related controls into their own section.
pub fn section_colors(theme: ThemeKind) -> (Color32, Color32) {
    let p = palette(theme);
    (p.faint, p.border)
}

fn visuals(theme: ThemeKind) -> Visuals {
    let p = palette(theme);
    let mut v = if p.dark {
        Visuals::dark()
    } else {
        Visuals::light()
    };
    // The Light theme uses slightly heavier outlines so panels, group frames
    // and separators stay visible on a bright screen.
    let line = if theme == ThemeKind::Light { 1.3 } else { 1.0 };

    v.dark_mode = p.dark;
    v.panel_fill = p.panel;
    v.window_fill = p.window;
    v.extreme_bg_color = p.extreme;
    v.faint_bg_color = p.faint;
    v.text_edit_bg_color = Some(p.extreme);
    v.weak_text_color = Some(p.weak_text);
    v.hyperlink_color = p.accent;
    v.window_stroke = Stroke::new(line, p.border);

    v.selection.bg_fill = p.accent.gamma_multiply(0.35);
    v.selection.stroke = Stroke::new(line, p.accent);

    v.widgets.noninteractive.bg_fill = p.window;
    v.widgets.noninteractive.weak_bg_fill = p.panel;
    v.widgets.noninteractive.bg_stroke = Stroke::new(line, p.border);
    v.widgets.noninteractive.fg_stroke = Stroke::new(1.0, p.text);

    v.widgets.inactive.bg_fill = p.widget;
    v.widgets.inactive.weak_bg_fill = p.widget;
    v.widgets.inactive.bg_stroke = Stroke::new(line, p.border);
    v.widgets.inactive.fg_stroke = Stroke::new(1.0, p.text);

    v.widgets.hovered.bg_fill = p.widget_hover;
    v.widgets.hovered.weak_bg_fill = p.widget_hover;
    v.widgets.hovered.bg_stroke = Stroke::new(line + 0.2, p.accent);
    v.widgets.hovered.fg_stroke = Stroke::new(1.5, p.text);

    v.widgets.active.bg_fill = p.widget_active;
    v.widgets.active.weak_bg_fill = p.widget_active;
    v.widgets.active.bg_stroke = Stroke::new(line + 0.2, p.accent);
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
        assert_eq!(ThemeKind::ALL.len(), 4);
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
    fn remaining_themes_have_distinct_tints() {
        for (i, a) in ThemeKind::ALL.iter().enumerate() {
            for b in &ThemeKind::ALL[i + 1..] {
                let (pa, pb) = (palette(*a), palette(*b));
                assert_ne!(pa.accent, pb.accent, "{:?} and {:?}", a, b);
                assert_ne!(pa.panel, pb.panel, "{:?} and {:?}", a, b);
            }
        }
    }

    #[test]
    fn light_theme_uses_darker_text_and_borders() {
        let light = palette(ThemeKind::Light);
        assert!(light.text.r() < 0x30 && light.text.g() < 0x30 && light.text.b() < 0x30);
        assert!(light.border.r() < 0xb0);
        assert_eq!(heading_color(ThemeKind::Light), light.accent);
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
        save(ThemeKind::Light);
        assert_eq!(load(), ThemeKind::Light);

        match old {
            Some(value) => env::set_var("APPDATA", value),
            None => env::remove_var("APPDATA"),
        }
        let _ = fs::remove_dir_all(&root);
    }
}
