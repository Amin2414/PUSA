//! GUI colour themes.
//!
//! PUSA offers three hand-tuned palettes. The chosen theme and the animation
//! preference are persisted by [`crate::settings`].

use eframe::egui::{self, Color32, Stroke, Visuals};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ThemeKind {
    Midnight,
    Ocean,
    #[default]
    Light,
}

impl ThemeKind {
    pub const ALL: [ThemeKind; 3] = [ThemeKind::Light, ThemeKind::Midnight, ThemeKind::Ocean];

    pub fn label(self) -> &'static str {
        match self {
            ThemeKind::Midnight => "Midnight",
            ThemeKind::Ocean => "Ocean",
            ThemeKind::Light => "Light",
        }
    }

    /// Stable identifier written to `ui-state.json`.
    pub fn key(self) -> &'static str {
        match self {
            ThemeKind::Midnight => "midnight",
            ThemeKind::Ocean => "ocean",
            ThemeKind::Light => "light",
        }
    }

    /// Parse a stored identifier. Unknown values (including themes removed in
    /// an older release, such as `metallic`) fall back to the default.
    pub fn from_key(key: &str) -> Option<ThemeKind> {
        match key.trim().to_ascii_lowercase().as_str() {
            "midnight" => Some(ThemeKind::Midnight),
            "ocean" => Some(ThemeKind::Ocean),
            "light" => Some(ThemeKind::Light),
            _ => None,
        }
    }

    pub fn is_dark(self) -> bool {
        matches!(self, ThemeKind::Midnight | ThemeKind::Ocean)
    }
}

pub fn apply(ctx: &egui::Context, theme: ThemeKind) {
    ctx.set_visuals(visuals(theme));
    // Raise only the small caption style (egui's default is 9 px) so table
    // headers, hints and secondary labels are readable. Body, button, heading
    // and monospace sizes keep their original values.
    ctx.all_styles_mut(|style| {
        use egui::{FontFamily, FontId, TextStyle};
        style.text_styles.insert(
            TextStyle::Small,
            FontId::new(12.0, FontFamily::Proportional),
        );
    });
}

/// Enable or disable every egui-driven transition. With animations off the
/// animation time is zero (so fades and delayed highlights resolve in one
/// frame) and programmatic scrolling jumps straight to its target.
pub fn apply_animations(ctx: &egui::Context, enabled: bool) {
    ctx.all_styles_mut(|style| {
        style.animation_time = if enabled { 0.2 } else { 0.0 };
        style.scroll_animation = if enabled {
            egui::style::ScrollAnimation::default()
        } else {
            egui::style::ScrollAnimation::none()
        };
    });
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
    v.widgets.hovered.bg_stroke = Stroke::new(line, p.accent);
    v.widgets.hovered.fg_stroke = Stroke::new(1.0, p.text);

    v.widgets.active.bg_fill = p.widget_active;
    v.widgets.active.weak_bg_fill = p.widget_active;
    v.widgets.active.bg_stroke = Stroke::new(line, p.accent);
    v.widgets.active.fg_stroke = Stroke::new(1.0, p.text);

    v.widgets.open.bg_fill = p.widget_hover;
    v.widgets.open.weak_bg_fill = p.widget_hover;

    // egui's default widget visuals grow by one pixel on hover. That makes a
    // button change size while the pointer moves over it, which looks like a
    // layout jump and forces the surrounding UI to reflow. PUSA animates the
    // colours instead (see `animated_button` in `app.rs`), so keep every state
    // exactly the same size.
    for visuals in [
        &mut v.widgets.noninteractive,
        &mut v.widgets.inactive,
        &mut v.widgets.hovered,
        &mut v.widgets.active,
        &mut v.widgets.open,
    ] {
        visuals.expansion = 0.0;
    }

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
    fn default_is_light() {
        assert_eq!(ThemeKind::default(), ThemeKind::Light);
        assert_eq!(ThemeKind::ALL.len(), 3);
        assert!(ThemeKind::ALL.contains(&ThemeKind::Light));
    }

    #[test]
    fn metallic_dark_theme_is_gone() {
        for theme in ThemeKind::ALL {
            assert_ne!(theme.label(), "Metallic Dark");
        }
        assert_eq!(ThemeKind::from_key("metallic"), None);
    }

    #[test]
    fn theme_keys_round_trip() {
        for theme in ThemeKind::ALL {
            assert_eq!(ThemeKind::from_key(theme.key()), Some(theme), "{:?}", theme);
        }
        assert_eq!(ThemeKind::from_key("  OCEAN "), Some(ThemeKind::Ocean));
        assert_eq!(ThemeKind::from_key("unknown"), None);
    }

    #[test]
    fn themes_have_distinct_tints() {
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
    fn animation_setting_disables_egui_transitions() {
        let ctx = egui::Context::default();
        apply(&ctx, ThemeKind::Light);
        apply_animations(&ctx, false);
        for theme in [egui::Theme::Light, egui::Theme::Dark] {
            let style = ctx.style_of(theme);
            assert_eq!(style.animation_time, 0.0, "{theme:?}");
            assert!(style.scroll_animation.points_per_second.is_infinite());
            assert_eq!(style.scroll_animation.duration.min, 0.0);
            assert_eq!(style.scroll_animation.duration.max, 0.0);
        }

        apply_animations(&ctx, true);
        let default = egui::Style::default();
        for theme in [egui::Theme::Light, egui::Theme::Dark] {
            let style = ctx.style_of(theme);
            assert_eq!(style.animation_time, default.animation_time, "{theme:?}");
            assert_eq!(
                style.scroll_animation, default.scroll_animation,
                "{theme:?}"
            );
            assert_eq!(style.animation_time, 0.2);
            assert_eq!(
                style.scroll_animation,
                egui::style::ScrollAnimation::default()
            );
        }
    }

    #[test]
    fn disabled_animation_time_switches_egui_bool_immediately() {
        let ctx = egui::Context::default();
        apply_animations(&ctx, false);
        let id = egui::Id::unique("disabled_bool");
        let frame = |time: f64, value: bool| {
            let mut result = 0.0;
            let mut output = ctx.run_pass(
                egui::RawInput {
                    time: Some(time),
                    predicted_dt: 1.0 / 60.0,
                    ..Default::default()
                },
                |ctx| {
                    result = ctx.animate_bool(id, value);
                },
            );
            output.textures_delta.clear();
            result
        };
        assert_eq!(frame(1.0, true), 1.0);
        assert_eq!(frame(1.1, false), 0.0);
        assert_eq!(frame(1.2, true), 1.0);
    }

    #[test]
    fn enabled_animation_time_fades_buttons_gradually() {
        let ctx = egui::Context::default();
        apply(&ctx, ThemeKind::Light);
        apply_animations(&ctx, true);
        let id = egui::Id::unique("enabled_bool");
        let frame = |time: f64, value: bool| {
            let mut result = 0.0;
            let mut output = ctx.run_pass(
                egui::RawInput {
                    time: Some(time),
                    predicted_dt: 1.0 / 60.0,
                    ..Default::default()
                },
                |ctx| {
                    result = ctx.animate_bool(id, value);
                },
            );
            output.textures_delta.clear();
            result
        };
        assert_eq!(frame(1.0, true), 1.0);
        let first = frame(1.1, false);
        assert!(
            first > 0.0 && first < 1.0,
            "expected a gradual fade, got {first}"
        );
        let later = frame(1.2, false);
        assert!(later < first, "expected the fade to continue, got {later}");
    }
}
