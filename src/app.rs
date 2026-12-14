//! The egui front-end: two tabs mirroring the original tkinter layout.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::Arc;
use std::time::Duration;

use eframe::egui;

use crate::backup::{self, BackupApp};
use crate::capture::{self, AppInfo};
use crate::core::{self, Log};
use crate::icon;
use crate::progress;
use crate::theme::{self, ThemeKind};
use crate::unpack;

enum Msg {
    Log(String),
    Done {
        error_title: &'static str,
        result: Result<String, String>,
        open: Option<PathBuf>,
    },
    BackupDone {
        result: Result<String, String>,
    },
    ImportDone {
        result: Result<String, String>,
    },
}

pub struct PusaApp {
    tab: usize,
    tab_anim_start: Option<f64>,
    tab_anim_dir: f32,
    opened_at: Option<f64>,
    // Tab 1
    t1_in: String,
    t1_app: String,
    t1_scope: String,
    t1_out: String,
    t1_status: String,
    t1_busy: bool,
    // Tab 2
    apps: Vec<AppInfo>,
    filtered: Vec<usize>,
    search: String,
    last_search: String,
    show_all_apps: bool,
    selected: Option<usize>,
    icons: HashMap<usize, egui::TextureHandle>,
    icon_attempted: HashSet<usize>,
    t2_folder: String,
    t2_app: String,
    t2_scope: String,
    t2_out: String,
    cap_appdata: bool,
    cap_reg: bool,
    cap_shortcuts: bool,
    extra_keys: String,
    t2_busy: bool,
    // Tab 2 - "Capture an installed app" or "Back up apps"
    t2_backup: bool,
    // Tab 3 - restore from a backup
    b3_all: bool,
    b3_selected: HashSet<usize>,
    b3_search: String,
    b3_appdata: bool,
    b3_reg: bool,
    b3_out: String,
    b3_busy: bool,
    b3_status: String,
    imp_path: String,
    imp_created: String,
    imp_apps: Vec<BackupApp>,
    imp_selected: HashSet<usize>,
    imp_busy: bool,
    imp_status: String,
    // Shared
    theme: ThemeKind,
    metal_texture: Option<egui::TextureHandle>,
    log_text: String,
    /// Text currently painted by the log panel; catches up with `log_text`
    /// one character at a time.
    log_display: String,
    /// While true the log is being erased before the next content is typed.
    log_wipe: bool,
    /// Installed-app list refresh animation.
    list_anim_start: Option<f64>,
    list_anim_phase: u8,
    list_anim_phase_start: f64,
    list_anim_old_len: usize,
    list_anim_new_len: usize,
    log_sink: Log,
    tx: Sender<Msg>,
    rx: Receiver<Msg>,
}

impl PusaApp {
    pub fn new(cc: &eframe::CreationContext<'_>, startup_file: Option<PathBuf>) -> Self {
        let theme = theme::load();
        theme::apply(&cc.egui_ctx, theme);
        cc.egui_ctx.all_styles_mut(|style| {
            style.spacing.item_spacing = egui::vec2(6.0, 6.0);
        });

        let (tx, rx) = channel::<Msg>();
        let log_tx = tx.clone();
        let log_sink: Log = Arc::new(move |line: &str| {
            let _ = log_tx.send(Msg::Log(line.to_string()));
        });

        let mut app = Self {
            tab: 0,
            tab_anim_start: None,
            tab_anim_dir: 1.0,
            opened_at: None,
            t1_in: String::new(),
            t1_app: String::new(),
            t1_scope: "user".to_string(),
            t1_out: desktop_dir(),
            t1_status: String::new(),
            t1_busy: false,
            apps: Vec::new(),
            filtered: Vec::new(),
            search: String::new(),
            last_search: String::new(),
            show_all_apps: false,
            selected: None,
            icons: HashMap::new(),
            icon_attempted: HashSet::new(),
            t2_folder: String::new(),
            t2_app: String::new(),
            t2_scope: "user".to_string(),
            t2_out: desktop_dir(),
            cap_appdata: true,
            cap_reg: true,
            cap_shortcuts: true,
            extra_keys: String::new(),
            t2_busy: false,
            t2_backup: false,
            b3_all: true,
            b3_selected: HashSet::new(),
            b3_search: String::new(),
            b3_appdata: true,
            b3_reg: true,
            b3_out: default_backup_path(),
            b3_busy: false,
            b3_status: String::new(),
            imp_path: String::new(),
            imp_created: String::new(),
            imp_apps: Vec::new(),
            imp_selected: HashSet::new(),
            imp_busy: false,
            imp_status: String::new(),
            theme,
            metal_texture: None,
            log_text: String::new(),
            log_display: String::new(),
            log_wipe: false,
            list_anim_start: None,
            list_anim_phase: 0,
            list_anim_phase_start: 0.0,
            list_anim_old_len: 0,
            list_anim_new_len: 0,
            log_sink,
            tx,
            rx,
        };
        app.load_apps();
        // Point `.psbu` at the running executable and install the backup icon,
        // so double-clicking a backup always opens this build. Successful
        // registration stays silent; only problems are worth reporting.
        if let Err(e) = crate::file_assoc::register() {
            app.write_log(&format!("WARNING: cannot register .psbu files: {}", e));
        }
        // Uninstallers written by older PUSA builds cannot close a running app
        // before deleting its files. Refresh them in the background so Control
        // Panel picks up the fixed cleanup logic without reinstalling.
        let repair_log = app.log_sink.clone();
        std::thread::spawn(move || {
            crate::maintenance::refresh_uninstallers(&repair_log);
        });
        if let Some(path) = startup_file {
            if backup::is_backup_path(&path) {
                app.load_backup(path);
                app.tab = 2;
            } else {
                app.write_log(&format!(
                    "Ignoring startup file {}: only .psbu backups open in PUSA.",
                    path.display()
                ));
            }
        }
        app
    }

    /// Load the metal plate the first time the Metallic Dark theme is used.
    /// The texture is kept for the life of the process so switching themes
    /// back and forth does not regenerate it.
    fn ensure_metal_texture(&mut self, ctx: &egui::Context) {
        if self.theme.uses_metal_plate() && self.metal_texture.is_none() {
            let image = crate::metal::metallic_plate();
            let options =
                egui::TextureOptions::LINEAR.with_mipmap_mode(Some(egui::TextureFilter::Linear));
            self.metal_texture = Some(ctx.load_texture("pusa-metallic-plate", image, options));
        }
    }

    /// Bold, theme-coloured headline used by every panel. A short accent bar
    /// and a larger face make the section titles read as headings rather than
    /// ordinary labels.
    fn headline(&self, ui: &mut egui::Ui, text: &str) {
        let color = theme::heading_color(self.theme);
        ui.horizontal(|ui| {
            let (bar, _) = ui.allocate_exact_size(egui::vec2(4.0, 24.0), egui::Sense::hover());
            ui.painter().rect_filled(bar, 2, color);
            ui.add_space(3.0);
            ui.label(egui::RichText::new(text).size(26.0).strong().color(color));
        });
    }

    /// Theme picker, kept compact so it never crowds the tab row.
    fn theme_selector(&mut self, ui: &mut egui::Ui) {
        let before = self.theme;
        ui.label("Theme:");
        egui::ComboBox::from_id_salt("theme_combo")
            .selected_text(self.theme.label())
            .width(112.0)
            .show_ui(ui, |ui| {
                for option in ThemeKind::ALL {
                    ui.selectable_value(&mut self.theme, option, option.label());
                }
            });
        if self.theme != before {
            theme::apply(ui.ctx(), self.theme);
            theme::save(self.theme);
        }
    }

    /// Primary action for the current tab, placed on the right side of the log
    /// panel so it stays visible and clickable even when the window is short.
    fn action_pane(&mut self, ui: &mut egui::Ui) {
        ui.label(
            egui::RichText::new("Action")
                .strong()
                .color(theme::heading_color(self.theme)),
        );
        ui.add_space(4.0);
        match self.tab {
            0 => {
                if ui
                    .add_enabled(
                        !self.t1_busy,
                        egui::Button::new("Unpack & repack as standalone setup"),
                    )
                    .clicked()
                {
                    self.run_repack();
                }
                self.action_status(ui, self.t1_status.clone());
            }
            1 if self.t2_backup => {
                let label = if self.b3_all {
                    format!(
                        "Create backup ({} applications)",
                        self.backup_candidates().len()
                    )
                } else {
                    format!("Create backup ({} selected)", self.b3_selected.len())
                };
                if ui
                    .add_enabled(!self.b3_busy, egui::Button::new(label))
                    .clicked()
                {
                    self.run_backup();
                }
                self.action_status(ui, self.b3_status.clone());
            }
            1 => {
                if ui
                    .add_enabled(!self.t2_busy, egui::Button::new("Capture & build setup"))
                    .clicked()
                {
                    self.run_capture();
                }
            }
            _ => {
                let enabled = !self.imp_busy && !self.imp_selected.is_empty();
                let label = format!("Install selected apps ({})", self.imp_selected.len());
                if ui.add_enabled(enabled, egui::Button::new(label)).clicked() {
                    self.run_import();
                }
                self.action_status(ui, self.imp_status.clone());
            }
        }

        // Refresh sits under the primary action on every tab. It rescans the
        // installed applications, drops the current selection and clears the
        // log so the new scan starts from a clean slate.
        let busy = self.t1_busy || self.t2_busy || self.b3_busy || self.imp_busy;
        ui.add_space(10.0);
        if ui
            .add_enabled(!busy, egui::Button::new("Refresh"))
            .on_hover_text(
                "Rescan the installed applications, clear the log and drop the current selection.",
            )
            .clicked()
        {
            let now = ui.input(|i| i.time);
            self.refresh_apps(now);
        }
    }

    /// Green progress note shown under the primary action.
    fn action_status(&self, ui: &mut egui::Ui, text: String) {
        if !text.is_empty() {
            ui.add_space(6.0);
            ui.label(egui::RichText::new(text).color(egui::Color32::from_rgb(0, 140, 80)));
        }
    }

    /// Bordered frame that groups a set of related controls.
    fn section_frame(&self) -> egui::Frame {
        let (fill, border) = theme::section_colors(self.theme);
        let line = if self.theme == ThemeKind::Light {
            1.3
        } else {
            1.0
        };
        egui::Frame::new()
            .fill(fill)
            .stroke(egui::Stroke::new(line, border))
            .corner_radius(6)
            .inner_margin(egui::Margin::same(8))
    }

    /// Monospace log view. Error and warning lines are tinted so they stand
    /// out from ordinary progress messages in every theme.
    fn log_view(&self, ui: &mut egui::Ui) {
        let dark = self.theme.is_dark();
        let error_color = if dark {
            egui::Color32::from_rgb(255, 122, 122)
        } else {
            egui::Color32::from_rgb(168, 32, 32)
        };
        let warning_color = if dark {
            egui::Color32::from_rgb(240, 192, 92)
        } else {
            egui::Color32::from_rgb(138, 92, 0)
        };
        let normal_color = ui.visuals().text_color();
        let font = egui::FontId::monospace(12.0);
        let mut job = egui::text::LayoutJob::default();
        for (i, line) in self.log_display.lines().enumerate() {
            if i > 0 {
                job.append(
                    "\n",
                    0.0,
                    egui::text::TextFormat {
                        font_id: font.clone(),
                        color: normal_color,
                        ..Default::default()
                    },
                );
            }
            let color = if line.contains("ERROR") {
                error_color
            } else if line.contains("WARNING") {
                warning_color
            } else {
                normal_color
            };
            job.append(
                line,
                0.0,
                egui::text::TextFormat {
                    font_id: font.clone(),
                    color,
                    ..Default::default()
                },
            );
        }
        ui.label(job);
    }

    /// Erase or type the log one chunk of characters at a time, so a refresh
    /// rewinds the old text before the new content appears.
    fn animate_log(&mut self, ctx: &egui::Context) {
        let mut animating = false;
        if self.log_wipe {
            if self.log_display.is_empty() {
                self.log_wipe = false;
            } else {
                let remove = (self.log_display.len() / 40).max(1);
                let keep = floor_char_boundary(
                    &self.log_display,
                    self.log_display.len().saturating_sub(remove),
                );
                self.log_display.truncate(keep);
                animating = true;
            }
        }
        if !self.log_wipe {
            if self.log_text.starts_with(&self.log_display) {
                if self.log_display.len() < self.log_text.len() {
                    let add = (self.log_text.len() / 50).max(1);
                    let end = ceil_char_boundary(
                        &self.log_text,
                        (self.log_display.len() + add).min(self.log_text.len()),
                    );
                    self.log_display
                        .push_str(&self.log_text[self.log_display.len()..end]);
                    animating = true;
                }
            } else {
                self.log_wipe = true;
                animating = true;
            }
        }
        if animating {
            ctx.request_repaint();
        }
    }

    /// Advance the two-phase app-list refresh animation and perform the
    /// registry rescan between the collapse and grow phases.
    fn animate_list(&mut self, now: f64) {
        if self.list_anim_start.is_none() {
            return;
        }
        if self.list_anim_phase == 1 {
            let n = self.list_anim_old_len.max(1) as f64;
            let step = (0.55 / n).clamp(0.004, 0.045);
            if now - self.list_anim_phase_start >= n * step + 0.02 {
                self.load_apps();
                self.list_anim_phase = 2;
                self.list_anim_phase_start = now;
                self.list_anim_new_len = self.filtered.len();
            }
        } else if self.list_anim_phase == 2 {
            let n = self.list_anim_new_len.max(1) as f64;
            let step = (0.7 / n).clamp(0.005, 0.05);
            if now - self.list_anim_phase_start >= n * step + 0.02 {
                self.list_anim_start = None;
                self.list_anim_phase = 0;
            }
        }
    }

    /// Vertical scale for one list row: bottom rows collapse first, then the
    /// fresh list grows from the top down.
    fn list_row_factor(&self, row: usize, total: usize, now: f64) -> f32 {
        if self.list_anim_start.is_none() {
            return 1.0;
        }
        if self.list_anim_phase == 1 {
            if total != self.list_anim_old_len {
                return 1.0;
            }
            let n = self.list_anim_old_len.max(1) as f64;
            let step = (0.55 / n).clamp(0.004, 0.045);
            let start = (self.list_anim_old_len.saturating_sub(1 + row)) as f64 * step;
            let t = ((now - self.list_anim_phase_start - start) / step).clamp(0.0, 1.0) as f32;
            1.0 - ease_out_cubic(t)
        } else if self.list_anim_phase == 2 {
            let n = self.list_anim_new_len.max(1) as f64;
            let step = (0.7 / n).clamp(0.005, 0.05);
            let start = row as f64 * step;
            let t = ((now - self.list_anim_phase_start - start) / step).clamp(0.0, 1.0) as f32;
            ease_out_cubic(t)
        } else {
            1.0
        }
    }

    fn switch_tab(&mut self, tab: usize, now: f64) {
        if tab == self.tab {
            return;
        }
        self.tab_anim_dir = if tab > self.tab { 1.0 } else { -1.0 };
        self.tab = tab;
        self.tab_anim_start = Some(now);
    }

    fn write_log(&mut self, line: &str) {
        self.log_text.push_str(line);
        self.log_text.push('\n');
        if self.log_text.len() > 1_000_000 {
            let keep = self.log_text.len() - 500_000;
            self.log_text.drain(..keep);
        }
        core::file_log(line);
    }

    /// Write an error to the log panel and show the matching message box, so
    /// problems stay visible after the dialog is dismissed.
    fn log_error(&mut self, title: &str, text: &str) {
        self.write_log(&format!("ERROR: {}", text));
        error_dialog(title, text);
    }

    /// Drop the current selection, rewind the log and start the app-list
    /// collapse/grow animation; the actual rescan happens between phases.
    fn refresh_apps(&mut self, now: f64) {
        self.selected = None;
        self.t2_app.clear();
        self.t2_folder.clear();
        self.log_text.clear();
        self.log_wipe = true;
        self.list_anim_old_len = self.filtered.len();
        self.list_anim_new_len = 0;
        self.list_anim_phase = 1;
        self.list_anim_phase_start = now;
        self.list_anim_start = Some(now);
    }

    fn load_apps(&mut self) {
        match capture::list_installed_apps() {
            Ok(apps) => {
                self.apps = apps;
                self.icons.clear();
                self.icon_attempted.clear();
                self.selected = None;
                self.b3_selected.clear();
                self.rebuild_filter();
                let total = self.apps.len();
                let installed = self
                    .apps
                    .iter()
                    .filter(|a| !a.system_component && !is_system_dependency(a))
                    .count();
                self.write_log(&format!(
                    "Loaded {} application(s): {} installed, {} system component(s).",
                    total,
                    installed,
                    total - installed
                ));
            }
            Err(e) => {
                self.apps.clear();
                self.filtered.clear();
                self.log_error("Error listing applications", &e);
            }
        }
    }

    fn rebuild_filter(&mut self) {
        let q = self.search.to_lowercase();
        self.filtered = self
            .apps
            .iter()
            .enumerate()
            .filter(|(_, a)| {
                (self.show_all_apps || (!a.system_component && !is_system_dependency(a)))
                    && (q.is_empty()
                        || a.name.to_lowercase().contains(&q)
                        || a.publisher.to_lowercase().contains(&q))
            })
            .map(|(i, _)| i)
            .collect();
        self.last_search = self.search.clone();
    }

    fn select_app(&mut self, idx: usize) {
        self.selected = Some(idx);
        let a = self.apps[idx].clone();
        self.t2_app = a.name.clone();
        self.t2_out = desktop_dir();
        let folder = capture::guess_install_folder(&a);
        self.t2_folder = folder.clone();
        let low = folder.to_lowercase();
        let pf = std::env::var("ProgramFiles")
            .unwrap_or_default()
            .to_lowercase();
        let pf86 = std::env::var("ProgramFiles(x86)")
            .unwrap_or_default()
            .to_lowercase();
        if (!pf.is_empty() && low.starts_with(&pf)) || (!pf86.is_empty() && low.starts_with(&pf86))
        {
            self.t2_scope = "admin".to_string();
        }
    }

    fn ensure_icon(&mut self, ctx: &egui::Context, idx: usize) {
        if self.icon_attempted.contains(&idx) {
            return;
        }
        self.icon_attempted.insert(idx);
        let app = self.apps[idx].clone();
        if let Some(path) = icon::extract_app_icon(&app.display_icon, Some(&app), &self.log_sink) {
            if let Ok(img) = image::open(&path) {
                let rgba = img.to_rgba8();
                let size = [rgba.width() as usize, rgba.height() as usize];
                let color = egui::ColorImage::from_rgba_unmultiplied(size, rgba.as_raw());
                let tex = ctx.load_texture(
                    format!("app_icon_{}", idx),
                    color,
                    egui::TextureOptions::LINEAR,
                );
                self.icons.insert(idx, tex);
            }
        }
    }

    fn run_repack(&mut self) {
        let packed = self.t1_in.trim().to_string();
        if packed.is_empty() || !Path::new(&packed).is_file() {
            self.log_error("Error", "Choose a valid setup file first.");
            return;
        }
        let app = if self.t1_app.trim().is_empty() {
            core::app_name_from_file(Path::new(&packed))
        } else {
            self.t1_app.trim().to_string()
        };
        let out_dir = PathBuf::from(self.t1_out.trim());
        let out_exe = out_dir.join(format!("{}_Setup.exe", app));
        core::ensure_dir(&out_dir);
        self.t1_busy = true;
        self.t1_status = "Working...".to_string();
        self.write_log("==== Repack job started ====");

        let log = self.log_sink.clone();
        let tx = self.tx.clone();
        let scope = self.t1_scope.clone();
        std::thread::spawn(move || {
            progress::begin("repack", "Unpacking the PickMeApp setup");
            let packed = PathBuf::from(packed);
            let result =
                unpack::repack_packed_installer(&packed, &out_exe, Some(&app), &scope, &log);
            progress::finish("repack");
            let open = result.as_ref().ok().map(PathBuf::from);
            let _ = tx.send(Msg::Done {
                error_title: "Repack failed",
                result,
                open,
            });
        });
    }

    fn run_capture(&mut self) {
        let Some(idx) = self.selected else {
            self.log_error("Error", "Select an installed application first.");
            return;
        };
        let a = self.apps[idx].clone();
        let app = if self.t2_app.trim().is_empty() {
            a.name.clone()
        } else {
            self.t2_app.trim().to_string()
        };
        let out_dir = PathBuf::from(self.t2_out.trim());
        let out_exe = out_dir.join(format!("{}_Setup.exe", core::sanitize_name(&app)));
        core::ensure_dir(&out_dir);
        let folder = self.t2_folder.trim().to_string();
        let install_folder = if !folder.is_empty() && Path::new(&folder).is_dir() {
            Some(folder)
        } else {
            None
        };
        let extra: Vec<String> = self
            .extra_keys
            .lines()
            .map(str::trim)
            .filter(|l| !l.is_empty())
            .map(str::to_string)
            .collect();
        let use_reg = self.cap_reg;
        let include_appdata = self.cap_appdata;
        let shortcuts = self.cap_shortcuts;
        let scope = self.t2_scope.clone();

        self.t2_busy = true;
        self.write_log(&format!("==== Capture job started: {} ====", app));

        let log = self.log_sink.clone();
        let tx = self.tx.clone();
        std::thread::spawn(move || {
            progress::begin("capture", format!("Capturing {}", app));
            let mut keys: Vec<String> = Vec::new();
            if use_reg {
                keys = capture::candidate_registry_keys(&a);
                keys.retain(|k| capture::key_exists(k));
            }
            keys.extend(extra);
            let result = capture::capture_app(
                &a,
                &out_exe,
                &app,
                &scope,
                include_appdata,
                shortcuts,
                Some(keys),
                &log,
                install_folder,
                use_reg,
            );
            progress::finish("capture");
            let open = result.as_ref().ok().map(PathBuf::from);
            let _ = tx.send(Msg::Done {
                error_title: "Capture failed",
                result,
                open,
            });
        });
    }

    fn tab1(&mut self, ui: &mut egui::Ui) {
        // Match the 22 px inset of the tab row and tab 2 so the workflow does
        // not sit flush against the panel edge.
        egui::Frame::NONE
            .inner_margin(egui::Margin {
                left: 22,
                right: 22,
                top: 0,
                bottom: 0,
            })
            .show(ui, |ui| {
                self.headline(ui, "Unpack a PickMeApp setup");
                ui.label(
                    "Step 1: choose the PickMeApp-packed setup, then rebuild its payload as a \
             standalone installer.",
                );
                ui.add_space(8.0);
                self.section_frame().show(ui, |ui| {
                    ui.label(egui::RichText::new("Setup source").strong());
                    ui.horizontal(|ui| {
                        if ui.button("Choose a PickMeApp setup file...").clicked() {
                            if let Some(path) = rfd::FileDialog::new()
                                .set_title("Pick the PickMeApp-packed setup file")
                                .add_filter("PickMeApp setup", &["exe"])
                                .add_filter("Executable", &["exe"])
                                .add_filter("All files", &["*"])
                                .pick_file()
                            {
                                self.t1_in = path.to_string_lossy().to_string();
                                self.t1_app = core::app_name_from_file(&path);
                            }
                        }
                        ui.add(
                            egui::TextEdit::singleline(&mut self.t1_in)
                                .desired_width(420.0)
                                .hint_text(r"C:\path\to\App_packed_1.exe"),
                        );
                    });
                    ui.separator();
                    ui.horizontal(|ui| {
                        ui.label("App name:");
                        ui.add(egui::TextEdit::singleline(&mut self.t1_app).desired_width(200.0));
                        ui.add_space(12.0);
                        ui.label("Install scope:");
                        ui.radio_value(
                            &mut self.t1_scope,
                            "user".to_string(),
                            "Per-user (no admin)",
                        );
                        ui.radio_value(
                            &mut self.t1_scope,
                            "admin".to_string(),
                            "All users (admin)",
                        );
                    });
                    ui.separator();
                    ui.label(egui::RichText::new("Output").strong());
                    ui.horizontal(|ui| {
                        ui.label("Output setup file:");
                        ui.add(egui::TextEdit::singleline(&mut self.t1_out).desired_width(420.0));
                        if ui.button("Browse...").clicked() {
                            if let Some(dir) = rfd::FileDialog::new().pick_folder() {
                                self.t1_out = dir.to_string_lossy().to_string();
                            }
                        }
                    });
                });
            });
    }

    fn tab2(&mut self, ui: &mut egui::Ui) {
        egui::Frame::NONE
            .inner_margin(egui::Margin {
                left: 22,
                right: 22,
                top: 0,
                bottom: 0,
            })
            .show(ui, |ui| {
                self.headline(ui, "Capture & back up applications");
                ui.label(
                    "Build a standalone setup for one installed application, or package \
                     applications into a single .psbu backup file.",
                );
                ui.add_space(4.0);
                ui.horizontal(|ui| {
                    if ui
                        .selectable_label(
                            !self.t2_backup,
                            egui::RichText::new("  Capture an installed app  ").strong(),
                        )
                        .clicked()
                    {
                        self.t2_backup = false;
                    }
                    if ui
                        .selectable_label(
                            self.t2_backup,
                            egui::RichText::new("  Back up apps to one file  ").strong(),
                        )
                        .clicked()
                    {
                        self.t2_backup = true;
                    }
                });
                ui.separator();
                if self.t2_backup {
                    self.backup_view(ui);
                } else {
                    self.capture_view(ui);
                }
            });
    }

    fn capture_view(&mut self, ui: &mut egui::Ui) {
        egui::Frame::NONE
            .inner_margin(egui::Margin {
                left: 16,
                right: 0,
                top: 0,
                bottom: 0,
            })
            .show(ui, |ui| {
                self.section_frame().show(ui, |ui| {
                    ui.horizontal(|ui| {
                        ui.label("Search:");
                        let resp = ui.add(
                            egui::TextEdit::singleline(&mut self.search)
                                .desired_width(300.0)
                                .hint_text("name or publisher"),
                        );
                        if resp.changed() {
                            self.rebuild_filter();
                        }
                        if ui.button("Refresh app list").clicked() {
                            let now = ui.input(|i| i.time);
                            self.refresh_apps(now);
                        }
                        if self.last_search != self.search {
                            self.rebuild_filter();
                        }
                    });
                    ui.horizontal(|ui| {
                        ui.label("Show:");
                        let before = self.show_all_apps;
                        ui.radio_value(&mut self.show_all_apps, false, "Installed applications");
                        ui.radio_value(&mut self.show_all_apps, true, "All applications")
                            .on_hover_text(
                                "Also shows runtimes, SDKs and other system components.",
                            );
                        if self.show_all_apps != before {
                            self.rebuild_filter();
                            if self.show_all_apps {
                                self.write_log(&format!(
                                    "Showing all applications ({} total).",
                                    self.apps.len()
                                ));
                            } else {
                                self.write_log(&format!(
                                    "Showing {} installed application(s) ({} total).",
                                    self.filtered.len(),
                                    self.apps.len()
                                ));
                            }
                        }
                    });
                });
                ui.add_space(4.0);

                let available = ui.available_height();
                // Left: installed applications list. A resizable panel keeps the list
                // width fixed while scrolling, and still lets the user drag the edge.
                egui::Panel::left("app_list_panel")
                    .resizable(true)
                    .default_size(330.0)
                    .size_range(240.0..=620.0)
                    .frame(self.section_frame().inner_margin(egui::Margin {
                        left: 12,
                        right: 10,
                        top: 8,
                        bottom: 8,
                    }))
                    .show(ui, |ui| {
                        ui.label(egui::RichText::new("Installed applications").strong());
                        ui.separator();
                        let row_h = 22.0;
                        let now = ui.input(|i| i.time);
                        let total = self.filtered.len();
                        egui::ScrollArea::vertical()
                            .id_salt("app_list")
                            .auto_shrink([false, false])
                            .max_height(ui.available_height())
                            .show(ui, |ui| {
                                if total == 0 {
                                    ui.label("No applications match the filter.");
                                }
                                ui.spacing_mut().item_spacing.y = 0.0;
                                for row in 0..total {
                                    let factor = self.list_row_factor(row, total, now);
                                    if factor <= 0.01 {
                                        continue;
                                    }
                                    let idx = self.filtered[row];
                                    self.ensure_icon(ui.ctx(), idx);
                                    let selected = self.selected == Some(idx);
                                    let width = ui.available_width();
                                    let (_id, rect) =
                                        ui.allocate_space(egui::vec2(width, row_h * factor));
                                    let mut response = None;
                                    ui.scope_builder(
                                        egui::UiBuilder::new().max_rect(rect).layout(
                                            egui::Layout::left_to_right(egui::Align::Center),
                                        ),
                                        |ui| {
                                            if let Some(tex) = self.icons.get(&idx) {
                                                let icon = (16.0 * factor).clamp(2.0, 16.0);
                                                ui.add(egui::Image::new(
                                                    egui::load::SizedTexture::new(
                                                        tex.id(),
                                                        egui::vec2(icon, icon),
                                                    ),
                                                ));
                                            }
                                            let name = &self.apps[idx].name;
                                            let label_width = ui.available_width();
                                            let button_h = (row_h - 3.0) * factor;
                                            response = Some(
                                                ui.add(
                                                    egui::Button::selectable(
                                                        selected,
                                                        (name, egui::Atom::grow()),
                                                    )
                                                    .min_size(egui::vec2(
                                                        label_width,
                                                        button_h.max(1.0),
                                                    ))
                                                    .truncate(),
                                                ),
                                            );
                                        },
                                    );
                                    if factor > 0.6
                                        && self.list_anim_start.is_none()
                                        && response.map(|r| r.clicked()).unwrap_or(false)
                                    {
                                        self.select_app(idx);
                                    }
                                }
                            });
                    });

                // Right: selected app and capture options.
                ui.allocate_ui_with_layout(
                    egui::vec2(ui.available_width(), available),
                    egui::Layout::top_down(egui::Align::Min),
                    |ui| {
                        egui::ScrollArea::vertical()
                            .id_salt("capture_details_scroll")
                            .auto_shrink([false, false])
                            .show(ui, |ui| {
                                self.section_frame().show(ui, |ui| {
                                    ui.label(egui::RichText::new("Selected application").strong());
                                    match self.selected {
                                        Some(idx) => {
                                            let a = &self.apps[idx];
                                            let mut title = a.name.clone();
                                            if !a.version.is_empty() {
                                                title.push_str(&format!("  (v{})", a.version));
                                            }
                                            ui.label(egui::RichText::new(title).strong());
                                            ui.label(
                                                egui::RichText::new(format!(
                                                    "Publisher: {}\nLocation: {}",
                                                    if a.publisher.is_empty() {
                                                        "-"
                                                    } else {
                                                        &a.publisher
                                                    },
                                                    if a.install_location.is_empty() {
                                                        "-"
                                                    } else {
                                                        &a.install_location
                                                    }
                                                ))
                                                .color(ui.visuals().weak_text_color()),
                                            );
                                        }
                                        None => {
                                            ui.label("(none)");
                                        }
                                    }
                                    ui.separator();

                                    ui.horizontal(|ui| {
                                        ui.label("App folder (auto):");
                                        let field_w = (ui.available_width() - 92.0).max(120.0);
                                        ui.add(
                                            egui::TextEdit::singleline(&mut self.t2_folder)
                                                .desired_width(field_w),
                                        );
                                        if ui.button("Browse...").clicked() {
                                            if let Some(dir) = rfd::FileDialog::new().pick_folder()
                                            {
                                                self.t2_folder = dir.to_string_lossy().to_string();
                                            }
                                        }
                                    });
                                    ui.add_space(4.0);

                                    self.section_frame().show(ui, |ui| {
                                        ui.label(egui::RichText::new("Capture options").strong());
                                        ui.checkbox(
                                            &mut self.cap_appdata,
                                            "Also capture AppData (settings)",
                                        );
                                        ui.checkbox(
                                            &mut self.cap_reg,
                                            "Auto-detect & capture registry keys",
                                        );
                                        ui.checkbox(
                                            &mut self.cap_shortcuts,
                                            "Create Desktop & Start-Menu shortcut to main app",
                                        );
                                        ui.separator();
                                        ui.label(
                                            "Extra registry keys (one per line, e.g. \
                                             HKCU\\Software\\X):",
                                        );
                                        ui.add(
                                            egui::TextEdit::multiline(&mut self.extra_keys)
                                                .desired_rows(2)
                                                .desired_width(ui.available_width())
                                                .code_editor(),
                                        );
                                    });
                                    ui.add_space(4.0);
                                    ui.separator();
                                    ui.label(egui::RichText::new("Output").strong());
                                    ui.horizontal(|ui| {
                                        ui.label("App display name:");
                                        ui.add(
                                            egui::TextEdit::singleline(&mut self.t2_app)
                                                .desired_width(180.0),
                                        );
                                    });
                                    ui.horizontal(|ui| {
                                        ui.radio_value(
                                            &mut self.t2_scope,
                                            "user".to_string(),
                                            "Per-user",
                                        );
                                        ui.radio_value(
                                            &mut self.t2_scope,
                                            "admin".to_string(),
                                            "All users",
                                        );
                                    });
                                    ui.horizontal(|ui| {
                                        ui.label("Output setup file:");
                                        let field_w = (ui.available_width() - 92.0).max(120.0);
                                        ui.add(
                                            egui::TextEdit::singleline(&mut self.t2_out)
                                                .desired_width(field_w),
                                        );
                                        if ui.button("Browse...").clicked() {
                                            if let Some(dir) = rfd::FileDialog::new().pick_folder()
                                            {
                                                self.t2_out = dir.to_string_lossy().to_string();
                                            }
                                        }
                                    });
                                });
                            });
                    },
                );
            });
    }

    fn backup_candidates(&self) -> Vec<usize> {
        self.apps
            .iter()
            .enumerate()
            .filter(|(_, a)| !a.system_component && !is_system_dependency(a))
            .map(|(i, _)| i)
            .collect()
    }

    fn backup_view(&mut self, ui: &mut egui::Ui) {
        egui::ScrollArea::vertical()
            .id_salt("backup_scroll")
            .auto_shrink([false, false])
            .show(ui, |ui| {
                self.headline(ui, "Back up installed applications");
                ui.label(
                    "Package installed applications into one .psbu file, then restore them on \
                     another PC without an internet connection.",
                );
                ui.add_space(6.0);

                let candidates = self.backup_candidates();
                ui.horizontal(|ui| {
                    ui.radio_value(&mut self.b3_all, true, "All installed applications");
                    ui.radio_value(&mut self.b3_all, false, "Selected applications");
                });
                ui.add_space(6.0);

                let query = if self.b3_all {
                    String::new()
                } else {
                    self.b3_search.trim().to_lowercase()
                };
                let rows: Vec<(usize, String, String)> = candidates
                    .iter()
                    .filter_map(|&idx| {
                        let app = &self.apps[idx];
                        if !query.is_empty()
                            && !app.name.to_lowercase().contains(&query)
                            && !app.publisher.to_lowercase().contains(&query)
                        {
                            return None;
                        }
                        let label = if app.version.is_empty() {
                            app.name.clone()
                        } else {
                            format!("{}  (v{})", app.name, app.version)
                        };
                        Some((idx, label, app.publisher.clone()))
                    })
                    .collect();

                let full_w = ui.available_width();
                let options_w = 300.0_f32.min((full_w * 0.42).max(220.0));
                let list_w = (full_w - options_w - 18.0).max(160.0);
                ui.horizontal_top(|ui| {
                    ui.allocate_ui_with_layout(
                        egui::vec2(list_w, 0.0),
                        egui::Layout::top_down(egui::Align::Min),
                        |ui| {
                            ui.set_min_width(list_w);
                            self.section_frame().show(ui, |ui| {
                                ui.label(egui::RichText::new("Applications").strong());
                                if !self.b3_all {
                                    ui.horizontal(|ui| {
                                        ui.label("Search:");
                                        ui.add(
                                            egui::TextEdit::singleline(&mut self.b3_search)
                                                .desired_width(180.0)
                                                .hint_text("name or publisher"),
                                        );
                                        if ui.button("Select all").clicked() {
                                            self.b3_selected = candidates.iter().copied().collect();
                                        }
                                        if ui.button("Select none").clicked() {
                                            self.b3_selected.clear();
                                        }
                                        ui.label(format!("{} selected", self.b3_selected.len()));
                                    });
                                } else {
                                    ui.label(
                                        egui::RichText::new(format!(
                                            "All {} installed applications will be included.",
                                            candidates.len()
                                        ))
                                        .color(ui.visuals().weak_text_color()),
                                    );
                                }
                                ui.separator();
                                egui::ScrollArea::vertical()
                                    .id_salt("backup_app_list")
                                    .max_height(240.0)
                                    .auto_shrink([false, true])
                                    .show(ui, |ui| {
                                        if rows.is_empty() {
                                            ui.label("No applications match the search.");
                                        }
                                        for (idx, label, publisher) in &rows {
                                            self.ensure_icon(ui.ctx(), *idx);
                                            ui.horizontal(|ui| {
                                                if let Some(tex) = self.icons.get(idx) {
                                                    ui.add(egui::Image::new(
                                                        egui::load::SizedTexture::new(
                                                            tex.id(),
                                                            egui::vec2(16.0, 16.0),
                                                        ),
                                                    ));
                                                }
                                                if self.b3_all {
                                                    ui.label(label).on_hover_text(
                                                        if publisher.is_empty() {
                                                            label.as_str()
                                                        } else {
                                                            publisher.as_str()
                                                        },
                                                    );
                                                } else {
                                                    let mut checked =
                                                        self.b3_selected.contains(idx);
                                                    let response = ui
                                                        .checkbox(&mut checked, label)
                                                        .on_hover_text(if publisher.is_empty() {
                                                            label.as_str()
                                                        } else {
                                                            publisher.as_str()
                                                        });
                                                    if response.changed() {
                                                        if checked {
                                                            self.b3_selected.insert(*idx);
                                                        } else {
                                                            self.b3_selected.remove(idx);
                                                        }
                                                    }
                                                }
                                            });
                                        }
                                    });
                            });
                        },
                    );
                    ui.add_space(12.0);
                    ui.separator();
                    ui.add_space(12.0);
                    ui.allocate_ui_with_layout(
                        egui::vec2(options_w, 0.0),
                        egui::Layout::top_down(egui::Align::Min),
                        |ui| {
                            ui.set_min_width(options_w);
                            self.section_frame().show(ui, |ui| {
                                ui.label(egui::RichText::new("Backup contents").strong());
                                ui.checkbox(
                                    &mut self.b3_appdata,
                                    "Include AppData (application settings and user data)",
                                );
                                ui.checkbox(&mut self.b3_reg, "Include registry data");
                                ui.separator();
                                ui.label(
                                    egui::RichText::new(
                                        "AppData carries application settings and user data; \
                                         registry data carries the keys the applications use.",
                                    )
                                    .color(ui.visuals().weak_text_color()),
                                );
                            });
                            ui.add_space(6.0);
                            self.section_frame().show(ui, |ui| {
                                ui.label(egui::RichText::new("Output").strong());
                                ui.horizontal(|ui| {
                                    ui.add(
                                        egui::TextEdit::singleline(&mut self.b3_out).desired_width(
                                            (ui.available_width() - 84.0).max(120.0),
                                        ),
                                    );
                                    if ui.button("Browse...").clicked() {
                                        let file_name = Path::new(self.b3_out.trim())
                                            .file_name()
                                            .map(|n| n.to_string_lossy().to_string())
                                            .unwrap_or_else(|| {
                                                format!("PUSA-backup.{}", backup::BACKUP_EXT)
                                            });
                                        if let Some(path) = rfd::FileDialog::new()
                                            .set_title("Save the PUSA backup file")
                                            .set_file_name(file_name)
                                            .add_filter("PUSA backup", &[backup::BACKUP_EXT])
                                            .save_file()
                                        {
                                            self.b3_out = path.to_string_lossy().to_string();
                                        }
                                    }
                                });
                            });
                        },
                    );
                });
                ui.add_space(6.0);
                ui.label(
                    egui::RichText::new(
                        "Restore the file from the \"Restore from a backup\" tab, or by \
                         double-clicking it.",
                    )
                    .color(ui.visuals().weak_text_color()),
                );
                ui.add_space(2.0);
            });
    }

    fn restore_tab(&mut self, ui: &mut egui::Ui) {
        egui::Frame::NONE
            .inner_margin(egui::Margin {
                left: 22,
                right: 22,
                top: 0,
                bottom: 0,
            })
            .show(ui, |ui| {
                egui::ScrollArea::vertical()
                    .id_salt("restore_scroll")
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        self.headline(ui, "Restore from a backup");
                        ui.label(
                            "Open a .psbu backup produced by PUSA, choose the applications, and \
                             install them offline. Double-clicking a .psbu file also opens it here.",
                        );
                        ui.add_space(6.0);
                        self.drop_zone(ui);
                        ui.add_space(6.0);

                        ui.separator();
                        ui.add_space(6.0);

                        self.section_frame().show(ui, |ui| {
                            ui.label(egui::RichText::new("Backup file").strong());
                            ui.horizontal(|ui| {
                                ui.label("File:");
                                ui.add(
                                    egui::TextEdit::singleline(&mut self.imp_path)
                                        .desired_width(340.0)
                                        .hint_text("drag & drop a .psbu here"),
                                );
                                if ui.button("Choose .psbu file...").clicked() {
                                    self.choose_backup_file();
                                }
                            });
                            if !self.imp_created.is_empty() {
                                ui.separator();
                                ui.label(format!("Backup created: {}", self.imp_created));
                            }
                            if !self.imp_apps.is_empty() {
                                ui.separator();
                                let rows: Vec<(usize, BackupApp)> =
                                    self.imp_apps.iter().cloned().enumerate().collect();
                                ui.horizontal(|ui| {
                                    ui.label(
                                        egui::RichText::new("Applications in this backup").strong(),
                                    );
                                    if ui.button("Select all").clicked() {
                                        self.imp_selected = (0..self.imp_apps.len()).collect();
                                    }
                                    if ui.button("Select none").clicked() {
                                        self.imp_selected.clear();
                                    }
                                    ui.label(format!("{} selected", self.imp_selected.len()));
                                });
                                egui::ScrollArea::vertical()
                                    .id_salt("restore_app_list")
                                    .max_height(210.0)
                                    .auto_shrink([false, true])
                                    .show(ui, |ui| {
                                        for (idx, app) in &rows {
                                            let mut label = app.name.clone();
                                            if !app.version.is_empty() {
                                                label.push_str(&format!("  v{}", app.version));
                                            }
                                            if app.is_admin() {
                                                label.push_str("  [admin]");
                                            }
                                            if app.include_appdata {
                                                label.push_str("  [AppData]");
                                            }
                                            if app.include_registry {
                                                label.push_str("  [registry]");
                                            }
                                            let mut checked = self.imp_selected.contains(idx);
                                            let response = ui.checkbox(&mut checked, label).on_hover_text(
                                                if app.publisher.is_empty() {
                                                    app.name.as_str()
                                                } else {
                                                    app.publisher.as_str()
                                                },
                                            );
                                            if response.changed() {
                                                if checked {
                                                    self.imp_selected.insert(*idx);
                                                } else {
                                                    self.imp_selected.remove(idx);
                                                }
                                            }
                                        }
                                    });
                            }
                        });
                    });
            });
    }

    fn drop_zone(&mut self, ui: &mut egui::Ui) {
        let hovered = ui.input(|i| {
            i.raw.hovered_files.iter().any(|f| {
                f.path
                    .as_deref()
                    .map(backup::is_backup_path)
                    .unwrap_or(false)
            })
        });
        let color = if hovered {
            egui::Color32::from_rgb(0, 170, 90)
        } else {
            ui.visuals().weak_text_color()
        };
        let text = if hovered {
            "Release to open this backup in PUSA"
        } else {
            "Drag & drop a .psbu backup file here"
        };
        let (rect, _) =
            ui.allocate_exact_size(egui::vec2(ui.available_width(), 62.0), egui::Sense::hover());
        let painter = ui.painter();
        painter.rect_stroke(
            rect,
            8.0,
            egui::Stroke::new(1.5, color),
            egui::StrokeKind::Inside,
        );
        painter.text(
            rect.center(),
            egui::Align2::CENTER_CENTER,
            text,
            egui::FontId::proportional(14.0),
            color,
        );
    }

    fn run_backup(&mut self) {
        let candidates = self.backup_candidates();
        let targets: Vec<usize> = if self.b3_all {
            candidates
        } else {
            let mut picked: Vec<usize> = candidates
                .into_iter()
                .filter(|idx| self.b3_selected.contains(idx))
                .collect();
            picked.sort_unstable();
            picked
        };
        if targets.is_empty() {
            self.log_error("Backup", "Select at least one application to back up.");
            return;
        }
        let raw = self.b3_out.trim();
        if raw.is_empty() {
            self.log_error("Backup", "Choose an output file for the backup.");
            return;
        }
        let requested = backup::ensure_extension(Path::new(raw));
        let out = backup::unique_backup_path(&requested);
        if out != requested {
            self.write_log(&format!(
                "A backup named {} already exists; saving this one as {}.",
                requested
                    .file_name()
                    .map(|name| name.to_string_lossy().to_string())
                    .unwrap_or_default(),
                out.file_name()
                    .map(|name| name.to_string_lossy().to_string())
                    .unwrap_or_default()
            ));
        }
        self.b3_out = out.to_string_lossy().to_string();
        let apps: Vec<AppInfo> = targets.iter().map(|&idx| self.apps[idx].clone()).collect();
        let include_appdata = self.b3_appdata;
        let include_registry = self.b3_reg;
        self.b3_busy = true;
        self.b3_status = format!("Backing up {} application(s)...", apps.len());
        self.write_log(&format!(
            "==== Backup started: {} application(s) ====",
            apps.len()
        ));

        let log = self.log_sink.clone();
        let tx = self.tx.clone();
        std::thread::spawn(move || {
            progress::begin("backup", "Creating the backup file");
            let result =
                backup::create_backup(&apps, &out, include_appdata, include_registry, &log);
            progress::finish("backup");
            let _ = tx.send(Msg::BackupDone { result });
        });
    }

    fn choose_backup_file(&mut self) {
        if let Some(path) = rfd::FileDialog::new()
            .set_title("Choose a PUSA backup file")
            .add_filter("PUSA backup", &[backup::BACKUP_EXT])
            .add_filter("All files", &["*"])
            .pick_file()
        {
            self.load_backup(path);
        }
    }

    fn load_backup(&mut self, path: PathBuf) {
        self.imp_path = path.to_string_lossy().to_string();
        self.imp_status.clear();
        match backup::read_manifest(&path) {
            Ok(manifest) => {
                self.imp_created = manifest.created.clone();
                self.imp_apps = manifest.apps;
                self.imp_selected = (0..self.imp_apps.len()).collect();
                self.imp_status = format!("{} application(s) in this backup.", self.imp_apps.len());
                self.write_log(&format!(
                    "Opened backup {}: {} application(s).",
                    path.display(),
                    self.imp_apps.len()
                ));
            }
            Err(e) => {
                self.imp_created.clear();
                self.imp_apps.clear();
                self.imp_selected.clear();
                self.write_log(&format!("ERROR reading backup: {}", e));
                error_dialog("Cannot read backup", &e);
            }
        }
    }

    fn run_import(&mut self) {
        let path = PathBuf::from(self.imp_path.trim());
        if !path.is_file() {
            self.log_error("Restore", "Choose a valid backup file first.");
            return;
        }
        let selected: Vec<BackupApp> = self
            .imp_apps
            .iter()
            .enumerate()
            .filter(|(idx, _)| self.imp_selected.contains(idx))
            .map(|(_, app)| app.clone())
            .collect();
        if selected.is_empty() {
            self.log_error("Restore", "Select at least one application to install.");
            return;
        }
        self.imp_busy = true;
        self.imp_status = format!("Installing {} application(s)...", selected.len());
        self.write_log(&format!(
            "==== Restore started: {} application(s) ====",
            selected.len()
        ));

        let log = self.log_sink.clone();
        let tx = self.tx.clone();
        std::thread::spawn(move || {
            progress::begin("restore", "Restoring applications");
            let result = backup::restore_apps(&path, &selected, &log);
            progress::finish("restore");
            let _ = tx.send(Msg::ImportDone { result });
        });
    }

    fn drain_messages(&mut self) {
        while let Ok(msg) = self.rx.try_recv() {
            match msg {
                Msg::Log(line) => self.write_log(&line),
                Msg::Done {
                    error_title,
                    result,
                    open,
                } => {
                    self.t1_busy = false;
                    self.t2_busy = false;
                    self.t1_status.clear();
                    match result {
                        Ok(value) => {
                            self.write_log(&format!("DONE: {}", value));
                            if let Some(path) = open {
                                core::open_in_explorer(&path);
                            }
                        }
                        Err(e) => {
                            self.write_log(&format!("ERROR: {}", e));
                            error_dialog(error_title, &e);
                        }
                    }
                }
                Msg::BackupDone { result } => {
                    self.b3_busy = false;
                    match result {
                        Ok(message) => {
                            self.b3_status = message.clone();
                            self.write_log(&format!("DONE: {}", message));
                        }
                        Err(e) => {
                            self.b3_status.clear();
                            self.write_log(&format!("ERROR: {}", e));
                            error_dialog("Backup failed", &e);
                        }
                    }
                }
                Msg::ImportDone { result } => {
                    self.imp_busy = false;
                    match result {
                        Ok(message) => {
                            self.imp_status = message.clone();
                            self.write_log(&format!("DONE: {}", message));
                            // Restored setups may embed an uninstaller built by
                            // an older PUSA that cannot close a running app.
                            // Refresh them now so Control Panel works straight
                            // away instead of after the next PUSA launch.
                            let repair_log = self.log_sink.clone();
                            std::thread::spawn(move || {
                                crate::maintenance::refresh_uninstallers(&repair_log);
                            });
                        }
                        Err(e) => {
                            self.imp_status.clear();
                            self.write_log(&format!("ERROR: {}", e));
                            error_dialog("Restore failed", &e);
                        }
                    }
                }
            }
        }
    }
}

/// Source rectangle of the square metal texture that covers `rect` without
/// stretching it, so the brushed grain keeps its proportions on wide or short
/// panels.
fn cover_uv(rect: egui::Rect) -> egui::Rect {
    let aspect = rect.width() / rect.height().max(1.0);
    if aspect >= 1.0 {
        let height = 1.0 / aspect;
        let top = (1.0 - height) * 0.5;
        egui::Rect::from_min_max(egui::pos2(0.0, top), egui::pos2(1.0, top + height))
    } else {
        let width = aspect;
        let left = (1.0 - width) * 0.5;
        egui::Rect::from_min_max(egui::pos2(left, 0.0), egui::pos2(left + width, 1.0))
    }
}

/// A recessed screw head drawn at panel corners, crisp at any window size.
fn paint_screw(painter: &egui::Painter, center: egui::Pos2, radius: f32) {
    use egui::{Color32, Stroke, Vec2};

    painter.circle_filled(center, radius + 1.6, Color32::from_black_alpha(110));
    painter.circle_filled(center, radius + 0.4, Color32::from_rgb(0x1a, 0x22, 0x26));
    painter.circle_filled(
        center + Vec2::new(-0.35, -0.35),
        radius,
        Color32::from_rgb(0x6f, 0x80, 0x8a),
    );
    painter.circle_filled(center, radius * 0.82, Color32::from_rgb(0x48, 0x57, 0x60));
    painter.circle_stroke(
        center,
        radius * 0.82,
        Stroke::new(0.7, Color32::from_rgb(0xa6, 0xb9, 0xc4)),
    );
    painter.line_segment(
        [
            center + Vec2::new(-radius * 0.55, -radius * 0.2),
            center + Vec2::new(radius * 0.55, radius * 0.2),
        ],
        Stroke::new(1.2, Color32::from_black_alpha(210)),
    );
    painter.line_segment(
        [
            center + Vec2::new(-radius * 0.55, -radius * 0.2 + 1.2),
            center + Vec2::new(radius * 0.55, radius * 0.2 + 1.2),
        ],
        Stroke::new(0.7, Color32::from_white_alpha(70)),
    );
}

/// A faint brushed grain plus construction lines for the flat Dark theme, so it
/// reads like a machined panel instead of a solid fill. Everything is drawn
/// procedurally with very low alpha so body text stays readable.
fn paint_dark_mode(ui: &egui::Ui) {
    let rect = ui.max_rect();
    let painter = ui.painter();

    // Horizontal brushed grain: alternating light and dark hairlines with
    // deterministic noise so the pattern does not shimmer between frames.
    let mut y = rect.top();
    let mut row = 0u32;
    while y < rect.bottom() {
        let noise = dark_hash(row);
        let color = if row % 2 == 0 {
            egui::Color32::from_white_alpha(3 + (noise * 6.0) as u8)
        } else {
            egui::Color32::from_black_alpha(6 + (noise * 9.0) as u8)
        };
        painter.line_segment(
            [egui::pos2(rect.left(), y), egui::pos2(rect.right(), y)],
            egui::Stroke::new(1.0, color),
        );
        y += 3.0;
        row += 1;
    }

    // Sparse diagonal hairlines give the panel a technical, engraved look.
    let step = 58.0;
    let mut x = rect.left() - rect.height();
    let mut index = 0i32;
    while x < rect.right() {
        let alpha = if index % 4 == 0 { 14 } else { 7 };
        painter.line_segment(
            [
                egui::pos2(x, rect.top()),
                egui::pos2(x + rect.height(), rect.bottom()),
            ],
            egui::Stroke::new(0.8, egui::Color32::from_white_alpha(alpha)),
        );
        x += step;
        index += 1;
    }

    // Faint vertical construction lines complete the panel grid.
    let mut vx = rect.left() + 30.0;
    while vx < rect.right() {
        painter.line_segment(
            [egui::pos2(vx, rect.top()), egui::pos2(vx, rect.bottom())],
            egui::Stroke::new(0.7, egui::Color32::from_white_alpha(5)),
        );
        vx += 112.0;
    }

    // Bevelled edge: light on the top/left, shadow on the bottom/right.
    let light = egui::Color32::from_rgba_unmultiplied(210, 216, 224, 22);
    let dark = egui::Color32::from_black_alpha(70);
    painter.line_segment(
        [rect.left_top(), rect.right_top()],
        egui::Stroke::new(1.0, light),
    );
    painter.line_segment(
        [rect.left_top(), rect.left_bottom()],
        egui::Stroke::new(1.0, light),
    );
    painter.line_segment(
        [rect.left_bottom(), rect.right_bottom()],
        egui::Stroke::new(1.0, dark),
    );
    painter.line_segment(
        [rect.right_top(), rect.right_bottom()],
        egui::Stroke::new(1.0, dark),
    );
}

fn dark_hash(n: u32) -> f32 {
    let mut h = n.wrapping_mul(0x9e37_79b1);
    h ^= h >> 16;
    h = h.wrapping_mul(0x7feb_352d);
    h ^= h >> 15;
    (h & 0xffff) as f32 / 65_535.0
}

/// Paint the metallic plate behind the contents of a panel. The texture is
/// cropped to cover the panel, then a bevelled edge and corner screws are drawn
/// on top so the plate reads as a piece of machined metal at any window size.
fn paint_metal_plate(ui: &egui::Ui, texture: Option<egui::TextureId>) {
    let Some(texture) = texture else {
        return;
    };
    let rect = ui.max_rect();
    let painter = ui.painter();
    painter.image(texture, rect, cover_uv(rect), egui::Color32::WHITE);

    let light = egui::Color32::from_rgba_unmultiplied(196, 220, 234, 58);
    let dark = egui::Color32::from_rgba_unmultiplied(0, 0, 0, 165);
    let faint_light = egui::Color32::from_rgba_unmultiplied(196, 220, 234, 26);
    let faint_dark = egui::Color32::from_rgba_unmultiplied(0, 0, 0, 90);

    // Outer bevel: the top and left catch the light, the bottom and right fall
    // into shadow. A second pair of lines just inside makes the seam read as a
    // deep groove instead of a plain border.
    painter.line_segment(
        [rect.left_top(), rect.right_top()],
        egui::Stroke::new(1.2, light),
    );
    painter.line_segment(
        [rect.left_top(), rect.left_bottom()],
        egui::Stroke::new(1.2, light),
    );
    painter.line_segment(
        [rect.left_bottom(), rect.right_bottom()],
        egui::Stroke::new(1.2, dark),
    );
    painter.line_segment(
        [rect.right_top(), rect.right_bottom()],
        egui::Stroke::new(1.2, dark),
    );

    let seam = rect.shrink(3.5);
    painter.line_segment(
        [seam.left_top(), seam.right_top()],
        egui::Stroke::new(0.8, faint_dark),
    );
    painter.line_segment(
        [seam.left_top(), seam.left_bottom()],
        egui::Stroke::new(0.8, faint_dark),
    );
    painter.line_segment(
        [seam.left_bottom(), seam.right_bottom()],
        egui::Stroke::new(0.8, faint_light),
    );
    painter.line_segment(
        [seam.right_top(), seam.right_bottom()],
        egui::Stroke::new(0.8, faint_light),
    );

    let inset = 13.0;
    let radius = 4.4;
    for center in [
        egui::pos2(rect.left() + inset, rect.top() + inset),
        egui::pos2(rect.right() - inset, rect.top() + inset),
        egui::pos2(rect.left() + inset, rect.bottom() - inset),
        egui::pos2(rect.right() - inset, rect.bottom() - inset),
    ] {
        paint_screw(painter, center, radius);
    }
}

impl eframe::App for PusaApp {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        self.drain_messages();
        self.ensure_metal_texture(ui.ctx());
        // Only paint the plate for the Metallic Dark theme. Other themes must
        // keep their own flat panel colours even after Metallic has been used.
        let metal_texture = if self.theme.uses_metal_plate() {
            self.metal_texture.as_ref().map(|texture| texture.id())
        } else {
            None
        };
        let dark_mode_texture = self.theme.is_dark() && !self.theme.uses_metal_plate();
        if self.t1_busy || self.t2_busy || self.b3_busy || self.imp_busy || progress::any() {
            ui.ctx().request_repaint_after(Duration::from_millis(120));
        }

        let now = ui.input(|i| i.time);
        self.animate_list(now);
        self.animate_log(ui.ctx());
        if self.list_anim_start.is_some() {
            ui.ctx().request_repaint();
        }

        // A `.psbu` dropped anywhere on the window opens in the restore tab.
        let dropped: Vec<PathBuf> = ui.input(|i| {
            i.raw
                .dropped_files
                .iter()
                .map(|file| file.path().to_path_buf())
                .collect()
        });
        if !dropped.is_empty() {
            if let Some(path) = dropped.into_iter().find(|p| backup::is_backup_path(p)) {
                self.load_backup(path);
                self.switch_tab(2, now);
            } else {
                self.write_log("Ignored a dropped file: only .psbu backups open in PUSA.");
            }
        }

        let opened_at = *self.opened_at.get_or_insert(now);
        let open_t = (((now - opened_at) / OPEN_ANIM_SECS) as f32).clamp(0.0, 1.0);
        let open_eased = ease_out_cubic(open_t);
        if open_t < 1.0 {
            ui.ctx().request_repaint();
        }

        egui::Panel::bottom("log_panel")
            .resizable(true)
            .default_size(170.0)
            .min_size(110.0)
            .show(ui, |ui| {
                paint_metal_plate(ui, metal_texture);
                if dark_mode_texture {
                    paint_dark_mode(ui);
                }
                // Keep the log text clear of the corner screws that the
                // Metallic Dark plate draws along the panel edges.
                egui::Frame::NONE
                    .inner_margin(egui::Margin {
                        left: 22,
                        right: 22,
                        top: 18,
                        bottom: 18,
                    })
                    .show(ui, |ui| {
                        ui.scope(|ui| {
                            ui.set_opacity(open_eased);
                            ui.with_visual_transform(
                                egui::emath::TSTransform::from_translation(egui::vec2(
                                    0.0,
                                    (1.0 - open_eased) * 8.0,
                                )),
                                |ui| {
                                    ui.add_space(2.0);
                                    // The log takes all leftover width and
                                    // the action pane stays a narrow strip on
                                    // the right, so buttons remain reachable
                                    // without squeezing the log.
                                    const ACTION_WIDTH: f32 = 240.0;
                                    const COLUMN_GAP: f32 = 26.0;
                                    let full_w = ui.available_width();
                                    let full_h = ui.available_height();
                                    let action_w = ACTION_WIDTH.min((full_w * 0.45).max(150.0));
                                    let log_w = (full_w - action_w - COLUMN_GAP).max(80.0);
                                    ui.horizontal_top(|ui| {
                                        ui.allocate_ui_with_layout(
                                            egui::vec2(log_w, full_h),
                                            egui::Layout::top_down(egui::Align::Min),
                                            |ui| {
                                                ui.set_min_width(log_w);
                                                self.section_frame().show(ui, |ui| {
                                                    ui.horizontal(|ui| {
                                                        ui.label(
                                                            egui::RichText::new("Log")
                                                                .strong()
                                                                .color(theme::heading_color(
                                                                    self.theme,
                                                                )),
                                                        );
                                                        if ui.button("Clear log").clicked() {
                                                            self.log_text.clear();
                                                            self.log_wipe = true;
                                                        }
                                                    });
                                                    // Every active worker reports into this list;
                                                    // drawing one bar per job makes concurrent capture
                                                    // and backup work visible at the same time.
                                                    let jobs = progress::snapshots();
                                                    for job in &jobs {
                                                        let percent =
                                                            (job.fraction * 100.0).round() as i32;
                                                        ui.add(
                                                            egui::ProgressBar::new(job.fraction)
                                                                .desired_width(ui.available_width())
                                                                .text(format!(
                                                                    "{}  {}%",
                                                                    job.label, percent
                                                                )),
                                                        );
                                                    }
                                                    ui.add_space(if jobs.is_empty() {
                                                        2.0
                                                    } else {
                                                        6.0
                                                    });
                                                    let log_height = ui.available_height();
                                                    egui::ScrollArea::vertical()
                                                        .id_salt("log_scroll")
                                                        .auto_shrink([false, false])
                                                        .stick_to_bottom(true)
                                                        .max_height(log_height)
                                                        .show(ui, |ui| {
                                                            self.log_view(ui);
                                                        });
                                                });
                                            },
                                        );
                                        ui.add_space(COLUMN_GAP / 2.0);
                                        ui.separator();
                                        ui.add_space(COLUMN_GAP / 2.0);
                                        ui.allocate_ui_with_layout(
                                            egui::vec2(action_w, full_h),
                                            egui::Layout::top_down(egui::Align::Min),
                                            |ui| {
                                                ui.set_min_width(action_w);
                                                self.section_frame().show(ui, |ui| {
                                                    self.action_pane(ui);
                                                });
                                            },
                                        );
                                    });
                                },
                            );
                        });
                    });
            });

        egui::CentralPanel::default().show(ui, |ui| {
            paint_metal_plate(ui, metal_texture);
            if dark_mode_texture {
                paint_dark_mode(ui);
            }
            // Drop the tab row below the top edge so it clears the plate screws,
            // then frame it so the tabs read as the top bar in every theme.
            ui.add_space(14.0);
            let (strip_fill, strip_border) = theme::tab_strip_colors(self.theme);
            let strip_line = if self.theme == ThemeKind::Light {
                1.3
            } else {
                1.0
            };
            // Keep the theme selector on the same row only when there is room
            // for it; on a narrow window it moves to its own row instead of
            // overlapping the "Restore from a backup" tab. The label and combo
            // are right-aligned by inserting the leftover space explicitly,
            // which avoids a right-to-left child consuming the whole content
            // area or being pushed off-screen.
            const THEME_SELECTOR_WIDTH: f32 = 172.0;
            const EDGE_INSET: f32 = 4.0;
            egui::Frame::new()
                .fill(strip_fill)
                .stroke(egui::Stroke::new(strip_line, strip_border))
                .corner_radius(8)
                .inner_margin(egui::Margin {
                    left: 10,
                    right: 10,
                    top: 6,
                    bottom: 6,
                })
                .show(ui, |ui| {
                    ui.set_min_width(ui.available_width());
                    let inline_theme = ui.available_width() >= 900.0;
                    ui.horizontal(|ui| {
                        ui.add_space(EDGE_INSET);
                        if ui
                            .selectable_label(
                                self.tab == 0,
                                egui::RichText::new("  1. Open a PickMeApp setup  ").strong(),
                            )
                            .clicked()
                        {
                            self.switch_tab(0, now);
                        }
                        if ui
                            .selectable_label(
                                self.tab == 1,
                                egui::RichText::new("  2. Capture & back up apps  ").strong(),
                            )
                            .clicked()
                        {
                            self.switch_tab(1, now);
                        }
                        if ui
                            .selectable_label(
                                self.tab == 2,
                                egui::RichText::new("  3. Restore from a backup  ").strong(),
                            )
                            .clicked()
                        {
                            self.switch_tab(2, now);
                        }

                        if inline_theme {
                            let gap =
                                (ui.available_width() - THEME_SELECTOR_WIDTH - EDGE_INSET).max(0.0);
                            ui.add_space(gap);
                            self.theme_selector(ui);
                        }
                    });
                    if !inline_theme {
                        ui.horizontal(|ui| {
                            let gap =
                                (ui.available_width() - THEME_SELECTOR_WIDTH - EDGE_INSET).max(0.0);
                            ui.add_space(gap);
                            self.theme_selector(ui);
                        });
                    }
                });
            ui.add_space(6.0);
            ui.separator();

            let tab_t = self
                .tab_anim_start
                .map(|start| (((now - start) / TAB_ANIM_SECS) as f32).clamp(0.0, 1.0))
                .unwrap_or(1.0);
            if tab_t >= 1.0 {
                self.tab_anim_start = None;
            } else {
                ui.ctx().request_repaint();
            }
            let tab_eased = ease_out_cubic(tab_t);
            let opacity = open_eased * tab_eased;
            let offset = egui::vec2(
                (1.0 - tab_eased) * 18.0 * self.tab_anim_dir,
                (1.0 - open_eased) * 10.0,
            );
            ui.scope(|ui| {
                ui.set_opacity(opacity);
                ui.with_visual_transform(
                    egui::emath::TSTransform::from_translation(offset),
                    |ui| match self.tab {
                        0 => self.tab1(ui),
                        1 => self.tab2(ui),
                        _ => self.restore_tab(ui),
                    },
                );
            });
        });
    }
}

const OPEN_ANIM_SECS: f64 = 0.40;
const TAB_ANIM_SECS: f64 = 0.22;

fn ease_out_cubic(t: f32) -> f32 {
    1.0 - (1.0 - t).powi(3)
}

/// Largest char boundary at or below `index`.
fn floor_char_boundary(text: &str, mut index: usize) -> usize {
    if index >= text.len() {
        return text.len();
    }
    while index > 0 && !text.is_char_boundary(index) {
        index -= 1;
    }
    index
}

/// Smallest char boundary at or above `index`.
fn ceil_char_boundary(text: &str, mut index: usize) -> usize {
    if index >= text.len() {
        return text.len();
    }
    while index < text.len() && !text.is_char_boundary(index) {
        index += 1;
    }
    index
}

fn desktop_dir() -> String {
    std::env::var("USERPROFILE")
        .map(|p| format!(r"{}\Desktop", p))
        .unwrap_or_else(|_| r"C:\Users\Public\Desktop".to_string())
}

/// Default backup name. The time is included so backups made on the same day
/// do not start from the same path; the save path is made unique again when
/// the backup is created.
fn default_backup_path() -> String {
    format!(
        "{}\\PUSA-backup-{}.{}",
        desktop_dir(),
        chrono::Local::now().format("%Y-%m-%d-%H%M"),
        backup::BACKUP_EXT
    )
}

/// Whether an entry is a runtime, SDK, redistributable or other system
/// component that most people do not want to see in the installed-app list.
/// These entries remain available through the "All applications" filter.
fn is_system_dependency(app: &AppInfo) -> bool {
    let name = app.name.to_lowercase();
    let publisher = app.publisher.to_lowercase();
    const MARKERS: &[&str] = &[
        ".net",
        "dotnet",
        "asp.net",
        "openjdk",
        "windows desktop runtime",
        "windows app runtime",
        "windows app sdk",
        "windows software development kit",
        "windows sdk",
        "windows driver kit",
        "windows assessment and deployment kit",
        "application verifier",
        "diagnosticshub",
        "microsoft 365",
        "office 365",
        "click-to-run",
        "webview2",
        "edge webview",
        "edge update",
        "teams meeting add-in",
        "visual c++",
        "vc_redist",
        "vcredist",
        "microsoft visual studio installer",
        "microsoft visual studio setup",
        "visual studio tools",
        "visual studio build tools",
        "visual basic for applications",
        "microsoft update health",
        "microsoft xna",
        "microsoft silverlight",
        "microsoft directx",
        "microsoft xml parser",
        "msxml",
        "sql server",
        "odbc driver",
        "ole db driver",
        "system clr types",
        "application compatibility",
        "compatibility fix",
        "windows installer xml",
        "windows subsystem for",
        "windows 11 installation assistant",
        "pywin32",
        "setuptools",
        "android sdk",
        "fast node manager",
        "node.js",
        "npcap",
        "tap-windows",
        "kits configuration",
        "msi development tools",
        "vs script debugging",
        "vcpp_crt",
        "universal crt",
        "winappdeploy",
        "windows app certification kit",
        "extension sdk",
        "winrt intellisense",
        "sdk arm64",
        "update_server",
    ];
    if MARKERS.iter().any(|marker| name.contains(marker)) {
        return true;
    }
    // `vs_communitymsires` and friends are internal Visual Studio packages.
    if name.starts_with("vs_") {
        return true;
    }
    // Short tokens use word matching so names like "JavaScript" and
    // "Thrustmaster" are not mistaken for Java and Rust components.
    [
        "java", "jre", "jdk", "python", "pip", "rust", "rustup", "cargo",
    ]
    .iter()
    .any(|word| contains_word(&name, word))
        || (publisher == "microsoft corporation"
            && ["runtime", "redistributable", "sdk", "framework"]
                .iter()
                .any(|word| contains_word(&name, word)))
}

fn contains_word(haystack: &str, needle: &str) -> bool {
    haystack
        .split(|c: char| !c.is_alphanumeric())
        .any(|word| word == needle)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn app(name: &str) -> AppInfo {
        AppInfo {
            name: name.to_string(),
            ..Default::default()
        }
    }

    #[test]
    fn system_dependencies_are_hidden_from_the_installed_filter() {
        for name in [
            "Microsoft .NET Host - 8.0.22 (x64)",
            "Java 8 Update 503 (64-bit)",
            "Application Verifier x64 External Package",
            "DiagnosticsHub_CollectionService",
            "Microsoft 365 - en-us",
            "Microsoft ASP.NET Core 8.0.11 Shared Framework",
            "Microsoft Edge WebView2 Runtime",
            "Microsoft Teams Meeting Add-in for Microsoft Office",
            "Microsoft Visual C++ 2015-2022 Redistributable (x64)",
            "Microsoft Office 16 Click-to-Run Extensibility Component",
            "Python 3.13.5 (64-bit)",
            "Rustup",
            "Windows Software Development Kit - Windows 10.0.26100.3916",
            "Android SDK Platform-Tools",
            "Fast Node Manager",
            "Node.js",
            "Npcap",
            "Universal CRT Tools x64",
            "WinRT Intellisense Desktop - en-us",
            "Visual Studio Build Tools 2022",
            "vs_communitymsires",
        ] {
            assert!(is_system_dependency(&app(name)), "{name}");
        }
    }

    #[test]
    fn ordinary_apps_survive_the_installed_filter() {
        for name in [
            "7-Zip 26.03 (x64 edition)",
            "Brave",
            "Git",
            "Google Drive",
            "Microsoft Visual Studio Code",
            "Visual Studio Code",
        ] {
            assert!(!is_system_dependency(&app(name)), "{name}");
        }
    }

    #[test]
    fn short_tokens_use_word_boundaries() {
        assert!(!is_system_dependency(&app("Thrustmaster Control Panel")));
        assert!(!is_system_dependency(&app("JavaScript IDE")));
    }
}

fn error_dialog(title: &str, text: &str) {
    let _ = rfd::MessageDialog::new()
        .set_level(rfd::MessageLevel::Error)
        .set_title(title)
        .set_description(text)
        .show();
}
