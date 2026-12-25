//! The egui front-end: two tabs mirroring the original tkinter layout.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::Arc;
use std::time::Duration;

use eframe::egui;

use crate::autoruns::{self, AutorunEntry, AutorunRisk};
use crate::backup::{self, BackupApp};
use crate::capture::{self, AppInfo};
use crate::core::{self, Log};
use crate::i18n::{self, Lang};
use crate::icon;
use crate::leftovers::{self, AppTrace, TraceKind, TraceStatus};
use crate::progress;
use crate::protection::{self, Alert, Finding, QuarantineEntry, Severity};
use crate::settings;
use crate::shell_open;
use crate::theme::{self, ThemeKind};
use crate::unpack;
use crate::update;

/// Background state for the GitHub update check.
enum UpdateState {
    Checking,
    Idle,
    Available(update::Release),
    Downloading(update::Release),
    /// The setup has been downloaded and is being launched.
    Installing,
    Failed(String),
}

enum Msg {
    Log {
        feature: Feature,
        line: String,
    },
    Apps {
        scan_id: u64,
        refresh: bool,
        /// False for scans started only to refresh the base list for the
        /// leftovers audit; those must not append another "Loaded ..." line
        /// to the Capture & Back up log.
        log_result: bool,
        result: Result<Vec<AppInfo>, String>,
    },
    Icon {
        key: String,
        image: Option<egui::ColorImage>,
    },
    Done {
        feature: Feature,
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
    Leftovers {
        result: Result<leftovers::Report, String>,
    },
    CleanDone {
        result: leftovers::CleanSummary,
    },
    Autoruns {
        result: Result<Vec<AutorunEntry>, String>,
    },
    ProtectionScanDone {
        report: protection::ScanReport,
    },
    ProtectionAlert(protection::Alert),
    ProtectionInspectDone {
        path: PathBuf,
        result: Result<protection::InspectionReport, String>,
    },
    TaskPrompt {
        app: String,
        candidate: capture::TaskCandidate,
        reply: Sender<bool>,
    },
    UpdateChecked {
        result: Result<Option<update::Release>, String>,
        auto: bool,
    },
    UpdateDownloaded {
        release: update::Release,
        result: Result<PathBuf, String>,
    },
}

/// Which audit rows the Registry, AppData & services tab shows.
#[derive(Clone, Copy, PartialEq, Eq)]
enum TraceFilter {
    All,
    Leftovers,
    Installed,
}

impl TraceFilter {
    /// Display order of the radio buttons, used to pick the slide direction
    /// when the filter changes.
    fn order(self) -> usize {
        match self {
            Self::Leftovers => 0,
            Self::Installed => 1,
            Self::All => 2,
        }
    }
}

/// Fade-and-slide transition for switching between inner tabs or filters.
/// Mirrors the main tab transition; with animations disabled it resolves
/// immediately.
#[derive(Clone, Copy, Debug)]
struct SwapAnim {
    start: Option<f64>,
    dir: f32,
}

impl SwapAnim {
    const IDLE: Self = Self {
        start: None,
        dir: 1.0,
    };

    fn trigger(&mut self, animations: bool, now: f64, dir: f32) {
        if animations {
            self.start = Some(now);
            self.dir = dir;
        } else {
            self.start = None;
        }
    }

    fn finish(&mut self) {
        self.start = None;
    }

    /// Opacity and slide offset for the entering pane.
    fn sample(&mut self, ctx: &egui::Context, animations: bool, now: f64) -> (f32, egui::Vec2) {
        if !animations {
            self.start = None;
            return (1.0, egui::Vec2::ZERO);
        }
        let Some(start) = self.start else {
            return (1.0, egui::Vec2::ZERO);
        };
        let t = (((now - start) / TAB_ANIM_SECS) as f32).clamp(0.0, 1.0);
        if t >= 1.0 {
            self.start = None;
            return (1.0, egui::Vec2::ZERO);
        }
        ctx.request_repaint();
        let eased = ease_out_cubic(t);
        (eased, egui::vec2((1.0 - eased) * 18.0 * self.dir, 0.0))
    }
}

/// One of the six workflow features. Tabs can be reordered, hidden and sorted
/// by use, so the UI works with feature identities rather than fixed indices.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Feature {
    UnpackPma,
    CaptureBackup,
    Restore,
    Leftovers,
    Autoruns,
    Protection,
}

const FEATURE_COUNT: usize = 6;

impl Feature {
    const ALL: [Feature; FEATURE_COUNT] = [
        Feature::UnpackPma,
        Feature::CaptureBackup,
        Feature::Restore,
        Feature::Leftovers,
        Feature::Autoruns,
        Feature::Protection,
    ];

    fn index(self) -> usize {
        match self {
            Feature::UnpackPma => 0,
            Feature::CaptureBackup => 1,
            Feature::Restore => 2,
            Feature::Leftovers => 3,
            Feature::Autoruns => 4,
            Feature::Protection => 5,
        }
    }

    fn key(self) -> &'static str {
        match self {
            Feature::UnpackPma => "unpack",
            Feature::CaptureBackup => "capture",
            Feature::Restore => "restore",
            Feature::Leftovers => "leftovers",
            Feature::Autoruns => "autoruns",
            Feature::Protection => "protection",
        }
    }

    fn from_key(key: &str) -> Option<Feature> {
        match key {
            "unpack" => Some(Feature::UnpackPma),
            "capture" => Some(Feature::CaptureBackup),
            "restore" => Some(Feature::Restore),
            "leftovers" => Some(Feature::Leftovers),
            "autoruns" => Some(Feature::Autoruns),
            "protection" => Some(Feature::Protection),
            _ => None,
        }
    }

    fn label(self) -> &'static str {
        match self {
            Feature::UnpackPma => crate::i18n::tr("UnpackPMA"),
            Feature::CaptureBackup => crate::i18n::tr("Capture & Back up"),
            Feature::Restore => crate::i18n::tr("Restore from a backup"),
            Feature::Leftovers => crate::i18n::tr("Registry, AppData & services"),
            Feature::Autoruns => crate::i18n::tr("Autoruns"),
            Feature::Protection => crate::i18n::tr("Protection"),
        }
    }

    fn short_label(self) -> &'static str {
        match self {
            Feature::UnpackPma => crate::i18n::tr("Unpack"),
            Feature::CaptureBackup => crate::i18n::tr("Capture"),
            Feature::Restore => crate::i18n::tr("Restore"),
            Feature::Leftovers => crate::i18n::tr("Leftovers"),
            Feature::Autoruns => crate::i18n::tr("Autoruns"),
            Feature::Protection => crate::i18n::tr("Protection"),
        }
    }

    /// Narrowest caption used when the window is very small. UnpackPMA and
    /// AppData are already short technical names users recognise.
    fn mini_label(self) -> &'static str {
        match self {
            Feature::UnpackPma => crate::i18n::tr("Unpack"),
            Feature::CaptureBackup => crate::i18n::tr("Capture"),
            Feature::Restore => crate::i18n::tr("Restore"),
            Feature::Leftovers => crate::i18n::tr("Leftovers"),
            Feature::Autoruns => crate::i18n::tr("Startup"),
            Feature::Protection => crate::i18n::tr("Protection"),
        }
    }
}

/// Target of a guided hint bubble. Rects are recorded while the UI paints and
/// the bubble is drawn afterwards over the current frame.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum HintKey {
    TabStrip,
    Tab(Feature),
    Content,
    ClearLog,
    Refresh,
    PrimaryAction,
    LogPanel,
    SettingsButton,
    SettingsAppearance,
    SettingsPerformance,
    SettingsTabs,
    SettingsProtection,
    SettingsUpdates,
    SettingsHints,
    ProtectionMonitor,
    ProtectionQuickScan,
    ProtectionScanFolder,
    ProtectionFindings,
    ProtectionQuarantine,
    ProtectionAlerts,
    ProtectionGuidance,
}

impl HintKey {
    fn is_settings(self) -> bool {
        matches!(
            self,
            HintKey::SettingsAppearance
                | HintKey::SettingsPerformance
                | HintKey::SettingsTabs
                | HintKey::SettingsProtection
                | HintKey::SettingsUpdates
                | HintKey::SettingsHints
        )
    }

    fn is_protection(self) -> bool {
        matches!(
            self,
            HintKey::ProtectionMonitor
                | HintKey::ProtectionQuickScan
                | HintKey::ProtectionScanFolder
                | HintKey::ProtectionFindings
                | HintKey::ProtectionQuarantine
                | HintKey::ProtectionAlerts
                | HintKey::ProtectionGuidance
        )
    }
}

/// One step of the first-run guided tour.
struct HintStep {
    key: HintKey,
    title: &'static str,
    body: String,
}

/// Cache key and shaped galley for the log panel: text length, theme, pixels
/// per point and rounded wrap width.
type LogGalley = Option<((usize, ThemeKind, u32, i32), Arc<egui::Galley>)>;

/// A scheduled task the capture worker is waiting to hear about. The modal
/// answers No by default, so dismissing it never adds an unconfirmed task.
struct PendingTaskPrompt {
    app: String,
    candidate: capture::TaskCandidate,
    reply: Sender<bool>,
}

pub struct PusaApp {
    current: Feature,
    /// Manual tab order. Hidden tabs stay in this list so showing them again
    /// puts them back where the user arranged them.
    tab_order: Vec<Feature>,
    hidden: [bool; FEATURE_COUNT],
    /// Visible tabs in the order painted right now. Computed at startup and
    /// when the user changes tab settings, never on a main-action click, so
    /// tabs do not jump around while the app is in use.
    tab_display: Vec<Feature>,
    /// When true, visible tabs are sorted by `tab_usage` (most used first)
    /// when the order is computed.
    sort_tabs_by_usage: bool,
    /// Number of times each feature's main action button was pressed,
    /// persisted in settings.
    tab_usage: [u64; FEATURE_COUNT],
    /// Latest release check and download progress.
    update_state: UpdateState,
    /// Set when the user presses "Later" on the update banner; a manual check
    /// in Settings brings the banner back.
    update_banner_hidden: bool,
    /// Ask at startup whether to install a newly found update.
    auto_check_updates: bool,
    update_prompt_open: bool,
    update_prompt_shown: bool,
    /// Automatic check found an update while the first-run tour is still on
    /// screen; the prompt opens as soon as the tour ends.
    update_prompt_pending: bool,
    // First-run guided hints
    hints_enabled: bool,
    hints_completed: bool,
    hint_step: usize,
    hint_forced_settings: bool,
    hint_rects: HashMap<HintKey, egui::Rect>,
    // Protection tab
    prot_findings: Vec<Finding>,
    prot_selected: HashSet<PathBuf>,
    prot_scanning: bool,
    prot_scan_counter: Arc<AtomicUsize>,
    prot_cancel: Arc<AtomicBool>,
    prot_status: String,
    prot_alerts: Vec<Alert>,
    prot_quarantine: Vec<QuarantineEntry>,
    prot_monitor_on: bool,
    prot_auto_block: bool,
    prot_auto_block_flag: Arc<AtomicBool>,
    prot_monitor_stop: Arc<AtomicBool>,
    prot_delete_pending: Vec<PathBuf>,
    prot_delete_confirm: bool,
    prot_quarantine_delete: Option<String>,
    /// File for which the user is being asked to allow a detailed inspection.
    prot_inspect_request: Option<PathBuf>,
    /// File currently being inspected on a worker thread (only after consent).
    prot_inspecting: Option<PathBuf>,
    /// Last completed inspection report, shown in its own modal.
    prot_inspect_report: Option<protection::InspectionReport>,
    tab_anim_start: Option<f64>,
    tab_anim_dir: f32,
    /// Inner tab transitions: Capture vs Backup, the capture app filter,
    /// the backup scope selector and the leftovers filter.
    capture_subtab_anim: SwapAnim,
    capture_filter_anim: SwapAnim,
    backup_scope_anim: SwapAnim,
    leftover_filter_anim: SwapAnim,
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
    /// Icons keyed by a stable description of the application, so a refresh
    /// keeps the bitmaps that are already on the GPU.
    icons: HashMap<String, egui::TextureHandle>,
    /// Icon keys requested from the background icon worker.
    icon_pending: HashSet<String>,
    icon_tx: Sender<(String, AppInfo)>,
    t2_folder: String,
    t2_app: String,
    t2_scope: String,
    t2_out: String,
    /// True after the user typed or browsed to a capture output folder.
    /// Until then every freshly selected app starts on the Desktop.
    t2_out_manual: bool,
    cap_appdata: bool,
    cap_reg: bool,
    cap_shortcuts: bool,
    cap_tasks: bool,
    extra_keys: String,
    t2_busy: bool,
    t2_status: String,
    // Tab 2 - "Capture an installed app" or "Back up apps"
    t2_backup: bool,
    // Tab 3 - restore from a backup
    b3_all: bool,
    b3_selected: HashSet<usize>,
    b3_search: String,
    b3_appdata: bool,
    b3_reg: bool,
    b3_tasks: bool,
    b3_out: String,
    b3_busy: bool,
    b3_status: String,
    imp_path: String,
    imp_created: String,
    imp_apps: Vec<BackupApp>,
    imp_selected: HashSet<usize>,
    imp_busy: bool,
    imp_status: String,
    // Tab 4 - registry and AppData audit
    leftovers: Vec<AppTrace>,
    leftovers_loaded: bool,
    leftovers_loading: bool,
    leftovers_selected: HashSet<String>,
    leftover_filter: TraceFilter,
    leftover_search: String,
    leftover_confirm: bool,
    leftover_busy: bool,
    leftover_status: String,
    /// Cached filter result; recomputed only when the filter, search text or
    /// audit data changes instead of on every painted frame.
    leftover_rows: Vec<usize>,
    leftover_view_key: Option<(TraceFilter, String, u64)>,
    leftover_gen: u64,
    // Tab 5 - read-only autoruns
    autoruns: Vec<AutorunEntry>,
    autoruns_loaded: bool,
    autoruns_loading: bool,
    autoruns_search: String,
    autoruns_status: String,
    autorun_rows: Vec<usize>,
    autorun_view_key: Option<(String, u64)>,
    autorun_gen: u64,
    /// Index into `autoruns` for the detail dialog opened by clicking a row.
    autorun_selected: Option<usize>,
    autorun_detail_open: bool,
    // Shared
    theme: ThemeKind,
    language: Lang,
    /// Mirrors the "Enable animations" preference in Settings.
    animations: bool,
    /// Last folder used by a picker or an output field; persisted in
    /// `ui-state.json` so the next launch starts there.
    last_dir: String,
    settings_open: bool,
    settings_button_rect: Option<egui::Rect>,
    settings_rect: Option<egui::Rect>,
    /// True until the background scan of installed applications reports back.
    apps_loading: bool,
    /// Incremented for every scan, so a slow, superseded scan can never
    /// overwrite the list produced by a newer one.
    scan_id: u64,
    /// Per-feature log buffers. The visible log panel only shows the buffer of
    /// the active tab, so an autoruns scan never displays application counts
    /// and a leftovers scan never displays capture output.
    tab_logs: [String; FEATURE_COUNT],
    log_text: String,
    /// Text currently painted by the log panel; catches up with `log_text`
    /// one character at a time.
    log_display: String,
    /// Cached layout of `log_display` so an idle window does not re-shape the
    /// whole log every frame.
    log_galley: LogGalley,
    /// While true the log is being erased before the next content is typed.
    log_wipe: bool,
    /// Installed-app list refresh animation.
    list_anim_start: Option<f64>,
    list_anim_phase: u8,
    list_anim_phase_start: f64,
    list_anim_old_len: usize,
    list_anim_new_len: usize,
    task_prompt: Option<PendingTaskPrompt>,
    tx: Sender<Msg>,
    rx: Receiver<Msg>,
}

fn tagged_log(tx: &Sender<Msg>, feature: Feature) -> Log {
    let tx = tx.clone();
    Arc::new(move |line: &str| {
        let _ = tx.send(Msg::Log {
            feature,
            line: line.to_string(),
        });
    })
}

/// Ask the UI about a scheduled task whose relation to the app is uncertain.
/// The worker blocks until the modal answers, and treats cancellation or a
/// closed channel as No.
fn task_confirmer(tx: Sender<Msg>) -> impl Fn(&str, &capture::TaskCandidate) -> bool {
    move |app: &str, candidate: &capture::TaskCandidate| {
        if progress::cancelled() {
            return false;
        }
        let (reply_tx, reply_rx) = channel::<bool>();
        if tx
            .send(Msg::TaskPrompt {
                app: app.to_string(),
                candidate: candidate.clone(),
                reply: reply_tx,
            })
            .is_err()
        {
            return false;
        }
        loop {
            match reply_rx.recv_timeout(Duration::from_millis(100)) {
                Ok(answer) => return answer,
                Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {
                    if progress::cancelled() {
                        return false;
                    }
                }
                Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => return false,
            }
        }
    }
}

/// Each tab keeps its own log buffer. Switching tabs returns the buffer of the
/// tab being entered so the log panel can rebuild and show that tab's output
/// (including any lines produced while it was in the background) without
/// clearing the tab that was left.
fn switch_log_buffers(
    tab_logs: &mut [String; FEATURE_COUNT],
    _leaving: Feature,
    entering: Feature,
) -> String {
    tab_logs[entering.index()].clone()
}

/// Use Windows' Segoe UI as the primary interface font while keeping egui's
/// bundled fallbacks for symbols and emoji. If the font cannot be read, the
/// default fonts stay in place.
fn install_segoe_ui_fonts(ctx: &egui::Context) {
    let mut candidates = Vec::new();
    if let Some(windir) = std::env::var_os("WINDIR") {
        candidates.push(PathBuf::from(windir).join("Fonts").join("segoeui.ttf"));
    }
    candidates.push(PathBuf::from(r"C:\Windows\Fonts\segoeui.ttf"));
    if let Some(local) = std::env::var_os("LOCALAPPDATA") {
        candidates.push(
            PathBuf::from(local)
                .join("Microsoft")
                .join("Windows")
                .join("Fonts")
                .join("segoeui.ttf"),
        );
    }
    let Some(bytes) = candidates.iter().find_map(|path| std::fs::read(path).ok()) else {
        return;
    };
    let mut fonts = egui::FontDefinitions::default();
    // Segoe UI has a tall hhea ascent compared with its descent, so egui's
    // line-box centering leaves glyphs sitting low inside buttons and labels.
    // A small upward tweak (~0.11em) puts capitals and the x-height on the
    // visual centre of the box without changing layout.
    let font = egui::FontData::from_owned(bytes).tweak(egui::FontTweak {
        y_offset_factor: -0.11,
        ..Default::default()
    });
    fonts
        .font_data
        .insert("segoe-ui".to_owned(), Arc::new(font));
    for family in [egui::FontFamily::Proportional, egui::FontFamily::Monospace] {
        fonts
            .families
            .entry(family)
            .or_default()
            .insert(0, "segoe-ui".to_owned());
    }
    ctx.set_fonts(fonts);
}

impl PusaApp {
    pub fn new(cc: &eframe::CreationContext<'_>, startup_file: Option<PathBuf>) -> Self {
        let preferences = settings::load();
        i18n::set_active(preferences.language);
        let theme = preferences.theme;
        install_segoe_ui_fonts(&cc.egui_ctx);
        theme::apply(&cc.egui_ctx, theme);
        theme::apply_animations(&cc.egui_ctx, preferences.animations);
        cc.egui_ctx.all_styles_mut(|style| {
            style.spacing.item_spacing = egui::vec2(6.0, 6.0);
        });

        let (tx, rx) = channel::<Msg>();

        let mut tab_order: Vec<Feature> = preferences
            .tab_order
            .iter()
            .filter_map(|key| Feature::from_key(key))
            .collect();
        for feature in Feature::ALL {
            if !tab_order.contains(&feature) {
                tab_order.push(feature);
            }
        }
        let mut hidden = [false; FEATURE_COUNT];
        for key in &preferences.hidden_tabs {
            if let Some(feature) = Feature::from_key(key) {
                hidden[feature.index()] = true;
            }
        }
        // Never start with every tab hidden, even if an old preferences file
        // somehow contains every key.
        if hidden.iter().all(|is_hidden| *is_hidden) {
            hidden = [false; FEATURE_COUNT];
        }
        let mut tab_usage = [0u64; FEATURE_COUNT];
        for (key, count) in &preferences.tab_usage {
            if let Some(feature) = Feature::from_key(key) {
                tab_usage[feature.index()] = *count;
            }
        }
        let sort_tabs_by_usage = preferences.sort_tabs_by_usage;
        let tab_display =
            Self::order_visible_tabs(&tab_order, &hidden, sort_tabs_by_usage, &tab_usage);
        let current = Feature::ALL
            .iter()
            .copied()
            .find(|feature| !hidden[feature.index()])
            .unwrap_or(Feature::CaptureBackup);

        // Icon extraction reads files, runs shell APIs and decodes PNGs. Doing
        // that on the UI thread made the first visit to the app list and every
        // refresh stall; the worker returns ready-to-upload bitmaps instead.
        let (icon_tx, icon_rx) = channel::<(String, AppInfo)>();
        let icon_msg_tx = tx.clone();
        let icon_log = tagged_log(&tx, Feature::CaptureBackup);
        std::thread::spawn(move || {
            while let Ok((key, app)) = icon_rx.recv() {
                let image = load_icon_image(&app, &icon_log);
                let _ = icon_msg_tx.send(Msg::Icon { key, image });
            }
        });

        // Remember the folder from the previous session. Only reuse it while
        // it still exists; a deleted folder falls back to the Desktop.
        let saved_dir = preferences.last_dir.trim().to_string();
        let start_dir = if !saved_dir.is_empty() && Path::new(&saved_dir).is_dir() {
            saved_dir
        } else {
            desktop_dir()
        };
        let backup_out = default_backup_path_in(&start_dir);
        update::cleanup_downloads();
        let auto_block_flag = Arc::new(AtomicBool::new(preferences.auto_block_threats));
        let mut app = Self {
            current,
            tab_order,
            hidden,
            tab_display,
            sort_tabs_by_usage,
            tab_usage,
            update_state: UpdateState::Idle,
            update_banner_hidden: false,
            auto_check_updates: preferences.auto_check_updates,
            update_prompt_open: false,
            update_prompt_shown: false,
            update_prompt_pending: false,
            hints_enabled: preferences.hints_enabled,
            hints_completed: preferences.hints_completed,
            hint_step: 0,
            hint_forced_settings: false,
            hint_rects: HashMap::new(),
            prot_findings: Vec::new(),
            prot_selected: HashSet::new(),
            prot_scanning: false,
            prot_scan_counter: Arc::new(AtomicUsize::new(0)),
            prot_cancel: Arc::new(AtomicBool::new(false)),
            prot_status: String::new(),
            prot_alerts: Vec::new(),
            prot_quarantine: protection::list_quarantine(),
            prot_monitor_on: false,
            prot_auto_block: preferences.auto_block_threats,
            prot_auto_block_flag: auto_block_flag,
            prot_monitor_stop: Arc::new(AtomicBool::new(false)),
            prot_delete_pending: Vec::new(),
            prot_delete_confirm: false,
            prot_quarantine_delete: None,
            prot_inspect_request: None,
            prot_inspecting: None,
            prot_inspect_report: None,
            tab_anim_start: None,
            tab_anim_dir: 1.0,
            capture_subtab_anim: SwapAnim::IDLE,
            capture_filter_anim: SwapAnim::IDLE,
            backup_scope_anim: SwapAnim::IDLE,
            leftover_filter_anim: SwapAnim::IDLE,
            opened_at: None,
            t1_in: String::new(),
            t1_app: String::new(),
            t1_scope: "user".to_string(),
            t1_out: start_dir.clone(),
            t1_status: String::new(),
            t1_busy: false,
            apps: Vec::new(),
            filtered: Vec::new(),
            search: String::new(),
            last_search: String::new(),
            show_all_apps: false,
            selected: None,
            icons: HashMap::new(),
            icon_pending: HashSet::new(),
            icon_tx,
            t2_folder: String::new(),
            t2_app: String::new(),
            t2_scope: "user".to_string(),
            t2_out: desktop_dir(),
            t2_out_manual: false,
            cap_appdata: true,
            cap_reg: true,
            cap_shortcuts: true,
            cap_tasks: false,
            extra_keys: String::new(),
            t2_busy: false,
            t2_status: String::new(),
            t2_backup: false,
            b3_all: true,
            b3_selected: HashSet::new(),
            b3_search: String::new(),
            b3_appdata: true,
            b3_reg: true,
            b3_tasks: false,
            b3_out: backup_out,
            b3_busy: false,
            b3_status: String::new(),
            imp_path: String::new(),
            imp_created: String::new(),
            imp_apps: Vec::new(),
            imp_selected: HashSet::new(),
            imp_busy: false,
            imp_status: String::new(),
            leftovers: Vec::new(),
            leftovers_loaded: false,
            leftovers_loading: false,
            leftovers_selected: HashSet::new(),
            leftover_filter: TraceFilter::Leftovers,
            leftover_search: String::new(),
            leftover_confirm: false,
            leftover_busy: false,
            leftover_status: String::new(),
            leftover_rows: Vec::new(),
            leftover_view_key: None,
            leftover_gen: 0,
            autoruns: Vec::new(),
            autoruns_loaded: false,
            autoruns_loading: false,
            autoruns_search: String::new(),
            autoruns_status: String::new(),
            autorun_rows: Vec::new(),
            autorun_view_key: None,
            autorun_gen: 0,
            autorun_selected: None,
            autorun_detail_open: false,
            theme,
            language: preferences.language,
            animations: preferences.animations,
            last_dir: start_dir,
            settings_open: false,
            settings_button_rect: None,
            settings_rect: None,
            apps_loading: false,
            scan_id: 0,
            tab_logs: std::array::from_fn(|_| String::new()),
            log_text: String::new(),
            log_display: String::new(),
            log_galley: None,
            log_wipe: false,
            list_anim_start: None,
            list_anim_phase: 0,
            list_anim_phase_start: 0.0,
            list_anim_old_len: 0,
            list_anim_new_len: 0,
            task_prompt: None,
            tx,
            rx,
        };
        app.current = app
            .visible_features()
            .first()
            .copied()
            .unwrap_or(Feature::CaptureBackup);
        // Sweep the registry on a worker thread so the window paints
        // immediately even on a slow machine.
        app.start_app_scan(false, true);
        // The first visible tab may already be Registry, AppData & services,
        // Autoruns or Protection; no tab switch happens in that case, so start
        // its work here as well.
        match app.current {
            Feature::Leftovers => app.start_leftover_scan(),
            Feature::Autoruns => app.start_autorun_scan(),
            _ => {}
        }
        // Start the live behavioural monitor when the user has it enabled.
        if preferences.realtime_protection {
            app.start_monitor();
        }
        // Check GitHub in the background; a slow or offline network must not
        // delay the window or the first scan. When automatic checks are off
        // the user can still check manually from Settings.
        if app.auto_check_updates {
            app.start_update_check(true);
        }
        // Point `.psbu` at the running executable and install the backup icon,
        // so double-clicking a backup always opens this build. Successful
        // registration stays silent; only problems are worth reporting.
        if let Err(e) = crate::file_assoc::register() {
            app.write_log(&crate::i18n::trf(
                "WARNING: cannot register .psbu files: {}",
                &[&e.to_string()],
            ));
        }
        // Uninstallers written by older PUSA builds cannot close a running app
        // before deleting its files. Refresh them in the background so Control
        // Panel picks up the fixed cleanup logic without reinstalling.
        let repair_log = app.log_sink_for(Feature::Restore);
        std::thread::spawn(move || {
            crate::maintenance::refresh_uninstallers(&repair_log);
        });
        if let Some(path) = startup_file {
            if backup::is_backup_path(&path) {
                app.load_backup(path);
                app.switch_feature(Feature::Restore, 0.0);
            } else {
                app.write_log_for(
                    Feature::Restore,
                    &crate::i18n::trf(
                        "Ignoring startup file {}: only .psbu backups open in PUSA.",
                        &[&path.display().to_string()],
                    ),
                );
            }
        }
        app
    }

    /// Log buffers hold already-rendered text, so after a language change the
    /// old-language lines are replaced with a fresh buffer for the new
    /// language. The installed-app count is emitted again immediately so the
    /// Capture & Back up log never stays in the previous language.
    fn refresh_logs_for_language(&mut self) {
        for buffer in &mut self.tab_logs {
            buffer.clear();
        }
        self.log_text.clear();
        self.log_display.clear();
        self.log_wipe = false;
        self.log_galley = None;
        if self.apps.is_empty() {
            return;
        }
        let total = self.apps.len();
        let installed = self
            .apps
            .iter()
            .filter(|a| !a.system_component && !is_system_dependency(a))
            .count();
        self.write_log_for(
            Feature::CaptureBackup,
            &crate::i18n::trf(
                "Loaded {} application(s): {} installed, {} system component(s).",
                &[
                    &total.to_string(),
                    &installed.to_string(),
                    &(total - installed).to_string(),
                ],
            ),
        );
    }

    /// A log sink that tags every line with the feature it belongs to. Worker
    /// threads use this so their output lands in the right tab's log buffer.
    fn log_sink_for(&self, feature: Feature) -> Log {
        tagged_log(&self.tx, feature)
    }

    /// Visible tabs in the order they should be painted and numbered.
    fn visible_features(&self) -> Vec<Feature> {
        self.tab_display.clone()
    }

    /// Build the visible tab list from the manual order, hidden flags and
    /// main-action use counters. Only called at startup and when the user
    /// edits tab settings, so usage counts never move tabs mid-session.
    fn order_visible_tabs(
        tab_order: &[Feature],
        hidden: &[bool; FEATURE_COUNT],
        sort_by_usage: bool,
        usage: &[u64; FEATURE_COUNT],
    ) -> Vec<Feature> {
        let mut visible: Vec<Feature> = tab_order
            .iter()
            .copied()
            .filter(|feature| !hidden[feature.index()])
            .collect();
        if visible.is_empty() {
            visible.push(Feature::CaptureBackup);
        }
        if sort_by_usage {
            // Stable sort: equal usage keeps the user's manual order.
            visible.sort_by(|a, b| usage[b.index()].cmp(&usage[a.index()]));
        }
        visible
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

    /// Settings entry point, shown at the end of the tab row. The theme lives
    /// inside Settings now, so there is no separate picker in the top bar.
    fn settings_button(&mut self, ui: &mut egui::Ui) {
        let response = animated_button(
            ui,
            true,
            Some(self.settings_open),
            egui::Button::selectable(
                self.settings_open,
                egui::RichText::new(crate::i18n::tr("Settings")).strong(),
            ),
        );
        self.settings_button_rect = Some(response.rect);
        self.hint_rects
            .insert(HintKey::SettingsButton, response.rect);
        if response.clicked() {
            self.settings_open = !self.settings_open;
            ui.ctx().request_repaint();
        }
    }

    /// Settings panel: appearance and performance. Every change is written to
    /// `ui-state.json` immediately, so the next launch starts with the same
    /// theme and animation choice. Closing (X or a click anywhere outside)
    /// fades the panel out; the panel also animates while opening. With
    /// animations off both opening and closing are instant.
    fn settings_window(&mut self, ctx: &egui::Context) {
        let open = if self.animations {
            ctx.animate_bool_with_time_and_easing(
                egui::Id::unique("settings_panel_fade"),
                self.settings_open,
                SETTINGS_ANIM_SECS,
                egui::emath::easing::cubic_in_out,
            )
        } else if self.settings_open {
            1.0
        } else {
            0.0
        };
        if open <= 0.001 {
            self.settings_rect = None;
            return;
        }

        let mut close = false;
        let mut changed = false;
        let mut tabs_changed = false;
        let area = egui::Area::new(egui::Id::unique("settings_area"))
            .order(egui::Order::Foreground)
            .fade_in(false)
            .anchor(egui::Align2::RIGHT_TOP, egui::vec2(-16.0, 64.0))
            .show(ctx, |ui| {
                let window_fill = ui.visuals().window_fill;
                let border = ui.visuals().window_stroke;
                egui::Frame::window(ui.style())
                    .fill(window_fill.gamma_multiply(open))
                    .stroke(egui::Stroke::new(
                        border.width,
                        border.color.gamma_multiply(open),
                    ))
                    .inner_margin(egui::Margin::same(12))
                    .show(ui, |ui| {
                        ui.set_opacity(open);
                        ui.with_visual_transform(
                            egui::emath::TSTransform::from_translation(egui::vec2(
                                0.0,
                                (1.0 - open) * -10.0,
                            )),
                            |ui| {
                                ui.set_width(390.0);
                                ui.horizontal(|ui| {
                                    ui.label(
                                        egui::RichText::new(crate::i18n::tr("Settings"))
                                            .size(18.0)
                                            .strong()
                                            .color(theme::heading_color(self.theme)),
                                    );
                                    ui.with_layout(
                                        egui::Layout::right_to_left(egui::Align::Center),
                                        |ui| {
                                            if animated_button(
                                                ui,
                                                true,
                                                None,
                                                egui::Button::new("✕"),
                                            )
                                            .clicked()
                                            {
                                                close = true;
                                            }
                                        },
                                    );
                                });
                                ui.add_space(4.0);
                                ui.separator();
                                ui.add_space(6.0);

                                // The panel can grow past the window height on
                                // small screens; the header stays fixed and the
                                // sections scroll underneath it.
                                let hint_key = self.current_hint_key();
                                let scroll_h = (ctx.content_rect().height() - 150.0).max(180.0);
                                egui::ScrollArea::vertical()
                                    .id_salt("settings_scroll").animated(self.animations)
                                    .max_height(scroll_h)
                                    .auto_shrink([false, true])
                                    .show(ui, |ui| {
                                let appearance = ui
                                    .scope(|ui| {
                                        ui.label(egui::RichText::new(crate::i18n::tr("Appearance")).strong());
                                        ui.horizontal(|ui| {
                                            ui.label(crate::i18n::tr("Theme:"));
                                            for option in ThemeKind::ALL {
                                                let selected = self.theme == option;
                                                let response = animated_button(
                                                    ui,
                                                    true,
                                                    Some(selected),
                                                    egui::Button::selectable(selected, option.label()),
                                                );
                                                if response.clicked() && !selected {
                                                    self.theme = option;
                                                    theme::apply(ctx, option);
                                                    changed = true;
                                                }
                                            }
                                        });
                                        ui.horizontal(|ui| {
                                            ui.label(crate::i18n::tr("Language:"));
                                            for option in Lang::ALL {
                                                let selected = self.language == option;
                                                let response = animated_button(
                                                    ui,
                                                    true,
                                                    Some(selected),
                                                    egui::Button::selectable(selected, option.label()),
                                                );
                                                if response.clicked() && !selected {
                                                    self.language = option;
                                                    i18n::set_active(option);
                                                    self.refresh_logs_for_language();
                                                    changed = true;
                                                }
                                            }
                                        });
                                    })
                                    .response;
                                self.hint_rects
                                    .insert(HintKey::SettingsAppearance, appearance.rect);

                                ui.add_space(10.0);
                                ui.separator();
                                ui.add_space(6.0);
                                let performance = ui
                                    .scope(|ui| {
                                        ui.label(egui::RichText::new(crate::i18n::tr("Performance")).strong());
                                        if ui
                                            .checkbox(&mut self.animations, crate::i18n::tr("Enable animations"))
                                            .changed()
                                        {
                                            changed = true;
                                            theme::apply_animations(ctx, self.animations);
                                            if !self.animations {
                                                ctx.clear_animations();
                                                self.finish_animations();
                                            }
                                        }
                                        ui.label(
                                            egui::RichText::new(
                                                crate::i18n::tr("Turn animations off on older PCs: screens open instantly \
                                                 and the log updates without the typing effect."),
                                            )
                                            .small()
                                            .color(ui.visuals().weak_text_color()),
                                        );
                                    })
                                    .response;
                                self.hint_rects
                                    .insert(HintKey::SettingsPerformance, performance.rect);

                                ui.add_space(10.0);
                                ui.separator();
                                ui.add_space(6.0);
                                let tabs = ui
                                    .scope(|ui| {
                                        ui.label(egui::RichText::new(crate::i18n::tr("Tabs")).strong());
                                        if ui
                                            .checkbox(
                                                &mut self.sort_tabs_by_usage,
                                                crate::i18n::tr("Order tabs by most used"),
                                            )
                                            .on_hover_text(
                                                crate::i18n::tr("The most used tab moves to position 1, the second most \
                                                 used to position 2, and so on. Only presses of a tab's \
                                                 main action button count, and the order applies from the \
                                                 next launch so tabs never move while you work."),
                                            )
                                            .changed()
                                        {
                                            changed = true;
                                            tabs_changed = true;
                                        }
                                        ui.label(
                                            egui::RichText::new(
                                                crate::i18n::tr("Reorder with ↑/↓, uncheck Show to hide a tab. Usage \
                                                 counts presses of each tab's main action button (not \
                                                 visits), and ties keep your manual order."),
                                            )
                                            .small()
                                            .color(ui.visuals().weak_text_color()),
                                        );
                                        ui.add_space(4.0);
                                        let visible_count = Feature::ALL
                                            .iter()
                                            .filter(|feature| !self.hidden[feature.index()])
                                            .count();
                                        for index in 0..self.tab_order.len() {
                                            let feature = self.tab_order[index];
                                            ui.horizontal(|ui| {
                                                ui.label(format!("{}.", index + 1));
                                                ui.add_sized(
                                                    [175.0, 20.0],
                                                    egui::Label::new(feature.label()).truncate(),
                                                );
                                                if animated_button(
                                                    ui,
                                                    index > 0,
                                                    None,
                                                    egui::Button::new("↑").small(),
                                                )
                                                .on_hover_text(crate::i18n::tr("Move this tab up"))
                                                .clicked()
                                                {
                                                    self.tab_order.swap(index, index - 1);
                                                    changed = true;
                                                    tabs_changed = true;
                                                }
                                                if animated_button(
                                                    ui,
                                                    index + 1 < self.tab_order.len(),
                                                    None,
                                                    egui::Button::new("↓").small(),
                                                )
                                                .on_hover_text(crate::i18n::tr("Move this tab down"))
                                                .clicked()
                                                {
                                                    self.tab_order.swap(index, index + 1);
                                                    changed = true;
                                                    tabs_changed = true;
                                                }
                                                let mut shown = !self.hidden[feature.index()];
                                                let can_toggle = shown || visible_count > 1;
                                                if ui
                                                    .add_enabled(
                                                        can_toggle,
                                                        egui::Checkbox::new(&mut shown, crate::i18n::tr("Show")),
                                                    )
                                                    .on_hover_text(if visible_count == 1 && shown {
                                                        crate::i18n::tr("At least one tab must stay visible.")
                                                    } else {
                                                        crate::i18n::tr("Show or hide this tab in the tab strip.")
                                                    })
                                                    .changed()
                                                {
                                                    self.hidden[feature.index()] = !shown;
                                                    changed = true;
                                                    tabs_changed = true;
                                                }
                                            });
                                        }
                                        ui.add_space(4.0);
                                        if animated_button(
                                            ui,
                                            true,
                                            None,
                                            egui::Button::new(crate::i18n::tr("Reset tab order & usage")),
                                        )
                                        .on_hover_text(
                                            crate::i18n::tr(
                                                "Restore the default tab order, keep Autoruns, Protection and \
                                                 UnpackPMA hidden and clear the use counters.",
                                            ),
                                        )
                                        .clicked()
                                        {
                                            let mut order = Vec::new();
                                            for key in settings::DEFAULT_TAB_ORDER {
                                                if let Some(feature) = Feature::from_key(key) {
                                                    order.push(feature);
                                                }
                                            }
                                            for feature in Feature::ALL {
                                                if !order.contains(&feature) {
                                                    order.push(feature);
                                                }
                                            }
                                            self.tab_order = order;
                                            self.hidden = [false; FEATURE_COUNT];
                                            for key in settings::DEFAULT_HIDDEN_TABS {
                                                if let Some(feature) = Feature::from_key(key) {
                                                    self.hidden[feature.index()] = true;
                                                }
                                            }
                                            self.tab_usage = [0; FEATURE_COUNT];
                                            self.sort_tabs_by_usage = true;
                                            changed = true;
                                            tabs_changed = true;
                                        }
                                    })
                                    .response;
                                self.hint_rects.insert(HintKey::SettingsTabs, tabs.rect);

                                ui.add_space(10.0);
                                ui.separator();
                                ui.add_space(6.0);
                                let protection = ui
                                    .scope(|ui| {
                                        ui.label(egui::RichText::new(crate::i18n::tr("Protection")).strong());
                                        let mut realtime = self.prot_monitor_on;
                                        if ui
                                            .checkbox(&mut realtime, crate::i18n::tr("Real-time protection"))
                                            .on_hover_text(
                                                crate::i18n::tr("Monitor running processes, core Windows modules and \
                                                 startup entries while PUSA is open."),
                                            )
                                            .changed()
                                        {
                                            if realtime {
                                                self.start_monitor();
                                            } else {
                                                self.stop_monitor();
                                            }
                                            changed = true;
                                        }
                                        if ui
                                            .checkbox(
                                                &mut self.prot_auto_block,
                                                crate::i18n::tr("Block & quarantine threats automatically"),
                                            )
                                            .on_hover_text(
                                                crate::i18n::tr("Terminate suspicious processes, quarantine their \
                                                 files and remove malicious startup entries outside \
                                                 Windows and Program Files."),
                                            )
                                            .changed()
                                        {
                                            self.prot_auto_block_flag
                                                .store(self.prot_auto_block, Ordering::Relaxed);
                                            changed = true;
                                        }
                                        ui.label(
                                            egui::RichText::new(
                                                crate::i18n::tr("Real-time protection starts with PUSA when enabled. \
                                                 Windows and Program Files are never modified; locked \
                                                 files are scheduled for deletion at the next restart."),
                                            )
                                            .small()
                                            .color(ui.visuals().weak_text_color()),
                                        );
                                    })
                                    .response;
                                self.hint_rects
                                    .insert(HintKey::SettingsProtection, protection.rect);

                                ui.add_space(10.0);
                                ui.separator();
                                ui.add_space(6.0);
                                self.update_settings_section(ui, &mut changed);

                                ui.add_space(10.0);
                                ui.separator();
                                ui.add_space(6.0);
                                let hints = ui
                                    .scope(|ui| {
                                        ui.label(egui::RichText::new(crate::i18n::tr("Guided hints")).strong());
                                        let mut enabled = self.hints_enabled;
                                        if ui
                                            .checkbox(&mut enabled, crate::i18n::tr("Show guided hints"))
                                            .on_hover_text(
                                                crate::i18n::tr("Bubble hints explain every tab, button and Settings \
                                                 feature. They run once on first launch; re-enable \
                                                 them here to see the tour again."),
                                            )
                                            .changed()
                                        {
                                            self.hints_enabled = enabled;
                                            if enabled {
                                                // Re-enabling starts the tour from the beginning.
                                                self.hints_completed = false;
                                                self.hint_step = 0;
                                                self.hint_forced_settings = self.settings_open;
                                            } else {
                                                self.hints_completed = true;
                                                self.hint_step = 0;
                                                self.hint_forced_settings = false;
                                            }
                                            changed = true;
                                        }
                                        if animated_button(
                                            ui,
                                            true,
                                            None,
                                            egui::Button::new(crate::i18n::tr("Replay guided hints")),
                                        )
                                        .on_hover_text(
                                            crate::i18n::tr("Show the guided tour again from the first step."),
                                        )
                                        .clicked()
                                        {
                                            self.hints_enabled = true;
                                            self.hints_completed = false;
                                            self.hint_step = 0;
                                            self.hint_forced_settings = self.settings_open;
                                            changed = true;
                                        }
                                    })
                                    .response;
                                self.hint_rects.insert(HintKey::SettingsHints, hints.rect);

                                // If the active hint points at a Settings section
                                // that scrolled out of view, bring it back so the
                                // highlight and bubble are always visible.
                                if let Some(key) = hint_key {
                                    if key.is_settings() {
                                        if let Some(rect) = self.hint_rects.get(&key).copied() {
                                            if !ui.clip_rect().contains(rect.center()) {
                                                ui.scroll_to_rect(rect, Some(egui::Align::Center));
                                                ctx.request_repaint();
                                            }
                                        }
                                    }
                                }
                                    });
                            },
                        );
                    });
            });
        self.settings_rect = Some(area.response.rect);

        if self.settings_open
            && !close
            && !self.hint_forced_settings
            && ctx.input(|i| i.pointer.any_click())
        {
            let inside = ctx.input(|i| i.pointer.interact_pos()).is_some_and(|pos| {
                self.settings_rect.is_some_and(|rect| rect.contains(pos))
                    || self
                        .settings_button_rect
                        .is_some_and(|rect| rect.contains(pos))
            });
            if !inside {
                close = true;
            }
        }
        if close {
            self.settings_open = false;
            // Start the fade-out continuation on the next frame immediately;
            // waiting for unrelated input would make closing stutter.
            ctx.request_repaint();
        }
        if changed {
            self.save_settings();
            ctx.request_repaint();
            if tabs_changed {
                self.tab_display = Self::order_visible_tabs(
                    &self.tab_order,
                    &self.hidden,
                    self.sort_tabs_by_usage,
                    &self.tab_usage,
                );
            }
            if self.hidden[self.current.index()] {
                let next = self
                    .visible_features()
                    .first()
                    .copied()
                    .unwrap_or(Feature::CaptureBackup);
                if next != self.current {
                    let now = ctx.input(|i| i.time);
                    self.switch_feature(next, now);
                }
            }
        }
    }

    fn save_settings(&self) {
        let mut tab_usage = std::collections::BTreeMap::new();
        for feature in Feature::ALL {
            let count = self.tab_usage[feature.index()];
            if count > 0 {
                tab_usage.insert(feature.key().to_string(), count);
            }
        }
        settings::save(&settings::Settings {
            theme: self.theme,
            language: self.language,
            animations: self.animations,
            last_dir: self.last_dir.clone(),
            sort_tabs_by_usage: self.sort_tabs_by_usage,
            tab_order: self
                .tab_order
                .iter()
                .map(|feature| feature.key().to_string())
                .collect(),
            hidden_tabs: Feature::ALL
                .iter()
                .filter(|feature| self.hidden[feature.index()])
                .map(|feature| feature.key().to_string())
                .collect(),
            tab_usage,
            auto_check_updates: self.auto_check_updates,
            hints_enabled: self.hints_enabled,
            hints_completed: self.hints_completed,
            realtime_protection: self.prot_monitor_on,
            auto_block_threats: self.prot_auto_block,
            layout_version: settings::CURRENT_LAYOUT_VERSION,
        });
    }

    /// Start a file/folder picker in the folder the user last used.
    fn picker_dir(&self) -> Option<PathBuf> {
        let path = PathBuf::from(self.last_dir.trim());
        path.is_dir().then_some(path)
    }

    /// Remember a folder chosen in a picker or an output field. Files resolve
    /// to their parent folder. The preference is written immediately.
    fn remember_dir(&mut self, path: &Path) {
        let dir = if path.is_dir() {
            path
        } else {
            path.parent().unwrap_or(path)
        };
        if !dir.is_dir() {
            return;
        }
        let text = dir.to_string_lossy().to_string();
        if self.last_dir != text {
            self.last_dir = text;
            self.save_settings();
        }
    }

    /// Remember the parent of an output file typed by hand.
    fn remember_output_dir(&mut self, output: &str) {
        let text = output.trim();
        if text.is_empty() {
            return;
        }
        let path = PathBuf::from(text);
        if let Some(parent) = path.parent() {
            if parent.is_dir() {
                self.remember_dir(parent);
            }
        }
    }

    /// Finish every running animation at once, used when animations are
    /// switched off while a transition is in progress.
    fn finish_animations(&mut self) {
        self.opened_at = None;
        self.tab_anim_start = None;
        self.capture_subtab_anim.finish();
        self.capture_filter_anim.finish();
        self.backup_scope_anim.finish();
        self.leftover_filter_anim.finish();
        self.list_anim_start = None;
        self.list_anim_phase = 0;
        self.log_wipe = false;
        self.log_display = self.log_text.clone();
        self.log_galley = None;
    }

    /// Primary action for the current tab, placed on the right side of the log
    /// panel so it stays visible and clickable even when the window is short.
    fn action_pane(&mut self, ui: &mut egui::Ui) {
        ui.label(
            egui::RichText::new(crate::i18n::tr("Action"))
                .strong()
                .color(theme::heading_color(self.theme)),
        );
        ui.add_space(2.0);

        // Utility buttons come first: Clear log on top, Refresh under it.
        // Clearing only empties the panel; the log file keeps its history.
        let clear_response = animated_button(
            ui,
            true,
            None,
            egui::Button::new(crate::i18n::tr("Clear log")),
        )
        .on_hover_text(crate::i18n::tr(
            "Empty the log panel. The log file on disk keeps its history.",
        ));
        self.hint_rects
            .insert(HintKey::ClearLog, clear_response.rect);
        if clear_response.clicked() {
            self.tab_logs[self.current.index()].clear();
            self.log_text.clear();
            self.log_galley = None;
            if self.animations {
                self.log_wipe = true;
            } else {
                self.log_display.clear();
                self.log_wipe = false;
            }
        }

        // Refresh rescans the current tab. The installed-app list is the base
        // for the audit, so the audit tabs also refresh that list.
        let busy = self.t1_busy || self.t2_busy || self.b3_busy || self.imp_busy;
        ui.add_space(6.0);
        let refresh_response = animated_button(
            ui,
            !busy,
            None,
            egui::Button::new(crate::i18n::tr("Refresh")),
        )
        .on_hover_text(crate::i18n::tr(
            "Rescan the data shown on this tab, clear the log and drop the current selection.",
        ));
        self.hint_rects
            .insert(HintKey::Refresh, refresh_response.rect);
        if refresh_response.clicked() {
            let now = ui.input(|i| i.time);
            match self.current {
                Feature::Leftovers => {
                    self.clear_log_panel();
                    self.start_app_scan(true, false);
                    self.start_leftover_scan();
                }
                Feature::Autoruns => {
                    self.clear_log_panel();
                    self.start_autorun_scan();
                }
                Feature::Protection => {
                    self.clear_log_panel();
                    self.prot_quarantine = protection::list_quarantine();
                    self.prot_status = crate::i18n::tr("Quarantine list refreshed.").to_string();
                }
                _ => self.refresh_apps(now),
            }
        }

        // The tab's main action sits at the bottom, below Clear log and
        // Refresh, and is filled with the accent colour so it is easy to tell
        // apart from the utility buttons.
        ui.add_space(6.0);
        match self.current {
            Feature::UnpackPma => {
                let response = primary_button(
                    ui,
                    !self.t1_busy,
                    crate::i18n::tr("Unpack & repack as standalone setup"),
                );
                self.hint_rects
                    .insert(HintKey::PrimaryAction, response.rect);
                if response.clicked() {
                    self.record_tab_use(Feature::UnpackPma);
                    self.run_repack();
                }
                Self::action_status(ui, self.t1_status.clone());
            }
            Feature::CaptureBackup if self.t2_backup => {
                let count = if self.b3_all {
                    self.backup_candidate_count()
                } else {
                    self.b3_selected.len()
                };
                let count_text = count.to_string();
                let label = if self.b3_all {
                    i18n::trf("Create backup ({} applications)", &[&count_text])
                } else {
                    i18n::trf("Create backup ({} selected)", &[&count_text])
                };
                let response = primary_button(ui, !self.b3_busy, label);
                self.hint_rects
                    .insert(HintKey::PrimaryAction, response.rect);
                if response.clicked() {
                    self.record_tab_use(Feature::CaptureBackup);
                    self.run_backup();
                }
                if self.b3_busy {
                    self.cancel_job_button(ui);
                }
                Self::action_status(ui, self.b3_status.clone());
            }
            Feature::CaptureBackup => {
                let response =
                    primary_button(ui, !self.t2_busy, crate::i18n::tr("Capture & build setup"));
                self.hint_rects
                    .insert(HintKey::PrimaryAction, response.rect);
                if response.clicked() {
                    self.record_tab_use(Feature::CaptureBackup);
                    self.run_capture();
                }
                if self.t2_busy {
                    self.cancel_job_button(ui);
                }
                Self::action_status(ui, self.t2_status.clone());
            }
            Feature::Restore => {
                let enabled = !self.imp_busy && !self.imp_selected.is_empty();
                let label = i18n::trf(
                    "Install selected apps ({})",
                    &[&self.imp_selected.len().to_string()],
                );
                let response = primary_button(ui, enabled, label);
                self.hint_rects
                    .insert(HintKey::PrimaryAction, response.rect);
                if response.clicked() {
                    self.record_tab_use(Feature::Restore);
                    self.run_import();
                }
                if self.imp_busy {
                    self.cancel_job_button(ui);
                }
                Self::action_status(ui, self.imp_status.clone());
            }
            Feature::Leftovers => {
                let total = leftovers::leftover_count(&self.leftovers);
                let count = self.leftovers_selected.len();
                // With nothing checked, the accent button offers the full
                // cleanup: it checks every leftover and opens the same
                // confirmation dialog as a manual selection.
                let (label, enabled) = if count > 0 {
                    (
                        i18n::trf("Clean selected leftovers ({})", &[&count.to_string()]),
                        !self.leftover_busy,
                    )
                } else {
                    (
                        i18n::trf("Clean all leftovers ({})", &[&total.to_string()]),
                        !self.leftover_busy && !self.leftovers_loading && total > 0,
                    )
                };
                let response = primary_button(ui, enabled, label);
                self.hint_rects
                    .insert(HintKey::PrimaryAction, response.rect);
                if response.clicked() {
                    self.record_tab_use(Feature::Leftovers);
                    if count == 0 {
                        self.leftovers_selected = self
                            .leftovers
                            .iter()
                            .filter(|trace| trace.cleanable)
                            .map(AppTrace::key)
                            .collect();
                    }
                    self.leftover_confirm = true;
                }
                Self::action_status(ui, self.leftover_status.clone());
            }
            Feature::Autoruns => {
                let response = primary_button(
                    ui,
                    !self.autoruns_loading,
                    crate::i18n::tr("Rescan autoruns"),
                );
                self.hint_rects
                    .insert(HintKey::PrimaryAction, response.rect);
                if response.clicked() {
                    self.record_tab_use(Feature::Autoruns);
                    self.start_autorun_scan();
                }
                Self::action_status(ui, self.autoruns_status.clone());
            }
            Feature::Protection => {
                let count = self.prot_selected.len();
                let label = if count > 0 {
                    i18n::trf("Quarantine selected ({})", &[&count.to_string()])
                } else {
                    crate::i18n::tr("Quick scan").to_string()
                };
                let response = primary_button(ui, !self.prot_scanning, label);
                self.hint_rects
                    .insert(HintKey::PrimaryAction, response.rect);
                if response.clicked() {
                    self.record_tab_use(Feature::Protection);
                    if count > 0 {
                        let paths: Vec<PathBuf> = self
                            .prot_findings
                            .iter()
                            .filter(|finding| self.prot_selected.contains(&finding.path))
                            .map(|finding| finding.path.clone())
                            .collect();
                        self.quarantine_paths(paths);
                    } else {
                        let roots = protection::quick_scan_roots();
                        self.start_protection_scan(roots);
                    }
                }
                Self::action_status(ui, self.prot_status.clone());
            }
        }
    }

    /// Dedicated cancel control shown under the primary action while a long
    /// job runs on Capture & Back up or Restore.
    fn cancel_job_button(&mut self, ui: &mut egui::Ui) {
        ui.add_space(4.0);
        if animated_button(ui, true, None, egui::Button::new(crate::i18n::tr("Cancel")))
            .on_hover_text(crate::i18n::tr(
                "Stop the running job, end its processes and remove incomplete files.",
            ))
            .clicked()
        {
            self.cancel_current_jobs();
        }
    }

    /// Ask the active capture, backup or restore worker to stop. The progress
    /// registry terminates every process the job launched and returns its
    /// name/PID so the log and status line can show exactly what was stopped.
    fn cancel_current_jobs(&mut self) {
        let jobs: &[&str] = match self.current {
            Feature::CaptureBackup => &["capture", "backup"],
            Feature::Restore => &["restore"],
            _ => &[],
        };
        let active: Vec<&str> = jobs
            .iter()
            .copied()
            .filter(|job| progress::is_active(job))
            .collect();
        if active.is_empty() {
            return;
        }
        let mut stopped = Vec::new();
        for job in active {
            stopped.extend(progress::cancel(job));
        }
        let feature = self.current;
        if stopped.is_empty() {
            self.write_log_for(
                feature,
                crate::i18n::tr("Cancellation requested. No external processes were running."),
            );
        } else {
            self.write_log_for(
                feature,
                &crate::i18n::trf(
                    "Cancellation requested. Stopping {} external process(es)...",
                    &[&stopped.len().to_string()],
                ),
            );
            for process in &stopped {
                self.write_log_for(
                    feature,
                    &crate::i18n::trf(
                        "Stopped process: {} (PID {})",
                        &[&process.name, &process.pid.to_string()],
                    ),
                );
            }
        }
        let status = if stopped.is_empty() {
            crate::i18n::tr("Cancelling...").to_string()
        } else {
            crate::i18n::trf(
                "Cancelling... stopped {} process(es).",
                &[&stopped.len().to_string()],
            )
        };
        match feature {
            Feature::CaptureBackup => {
                if self.t2_backup {
                    self.b3_status = status;
                } else {
                    self.t2_status = status;
                }
            }
            Feature::Restore => self.imp_status = status,
            _ => {}
        }
    }

    /// Status note under the primary action. The note wraps inside the action
    /// pane so its full text stays readable instead of being cut off at the
    /// right edge; very long messages remain scrollable and show the complete
    /// text on hover.
    fn action_status(ui: &mut egui::Ui, text: String) {
        if !text.is_empty() {
            let text = crate::i18n::tr_generated(&text);
            ui.add(
                egui::Label::new(
                    egui::RichText::new(text.clone())
                        .small()
                        .color(egui::Color32::from_rgb(0, 140, 80)),
                )
                .wrap(),
            )
            .on_hover_text(text);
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
    /// out from ordinary progress messages in every theme. The shaped galley is
    /// cached, so an idle window does not re-layout the log on every frame.
    fn log_view(&mut self, ui: &mut egui::Ui) {
        let text = visible_log(&self.log_display, MAX_LOG_LINES);
        let width = ui.available_width().max(40.0);
        let key = (
            self.log_display.len(),
            self.theme,
            ui.ctx().pixels_per_point().to_bits(),
            (width * 2.0).round() as i32,
        );
        let stale = self.log_galley.as_ref().map(|(k, _)| *k) != Some(key);
        if stale {
            let job = log_job(text, self.theme, ui.visuals().text_color(), width);
            let galley = ui.fonts_mut(|fonts| fonts.layout_job(job));
            self.log_galley = Some((key, galley));
        }
        if let Some((_, galley)) = &self.log_galley {
            ui.label(Arc::clone(galley));
        }
    }

    /// Erase or type the log one chunk of characters at a time, so a refresh
    /// rewinds the old text before the new content appears. With animations
    /// disabled the panel simply shows the newest text.
    fn animate_log(&mut self, ctx: &egui::Context) {
        if !self.animations {
            if self.log_display != self.log_text {
                self.log_display.clone_from(&self.log_text);
                self.log_galley = None;
            }
            self.log_wipe = false;
            return;
        }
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
        if !self.animations {
            self.list_anim_start = None;
            self.list_anim_phase = 0;
            return;
        }
        if self.list_anim_start.is_none() {
            return;
        }
        if self.list_anim_phase == 1 {
            let n = self.list_anim_old_len.max(1) as f64;
            let step = (0.55 / n).clamp(0.004, 0.045);
            if now - self.list_anim_phase_start >= n * step + 0.02 {
                // Ask the worker for fresh data while the list is collapsed. A
                // synchronous registry scan here used to freeze the whole
                // window for a second or more on slower PCs.
                self.list_anim_phase = 3;
                self.start_app_scan(true, true);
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
        } else if self.list_anim_phase == 3 {
            // Waiting for the background scan; the old list stays collapsed.
            0.0
        } else {
            1.0
        }
    }

    fn switch_feature(&mut self, feature: Feature, now: f64) {
        if feature == self.current {
            return;
        }
        let visible = self.visible_features();
        let old_pos = visible
            .iter()
            .position(|item| *item == self.current)
            .unwrap_or(0);
        let new_pos = visible
            .iter()
            .position(|item| *item == feature)
            .unwrap_or(old_pos);
        self.tab_anim_dir = if new_pos >= old_pos { 1.0 } else { -1.0 };

        // Rebuild the panel from the entered tab's own buffer. The tab being
        // left keeps its buffer so returning to it restores its output, and
        // the entered buffer is shown immediately instead of starting blank.
        let leaving = self.current;
        let new_log = switch_log_buffers(&mut self.tab_logs, leaving, feature);
        self.current = feature;
        self.log_text = new_log;
        self.log_display = self.log_text.clone();
        self.log_galley = None;
        self.log_wipe = false;
        self.tab_anim_start = if self.animations { Some(now) } else { None };

        // Usage counts main-action presses only; switching into a tab does
        // not count. The displayed tab order stays frozen for this session,
        // so tabs never move while the user works.
        if feature == Feature::Leftovers && !self.leftovers_loaded && !self.leftovers_loading {
            self.start_leftover_scan();
        }
        if feature == Feature::Autoruns && !self.autoruns_loaded && !self.autoruns_loading {
            self.start_autorun_scan();
        }
    }

    /// Count one press of a tab's main action button. The count is saved for
    /// the next launch's adaptive ordering, but the tab strip on screen stays
    /// exactly where it is.
    fn record_tab_use(&mut self, feature: Feature) {
        self.tab_usage[feature.index()] = self.tab_usage[feature.index()].saturating_add(1);
        self.save_settings();
    }

    /// Write one line to a specific feature's log buffer, and to the visible
    /// log panel when that feature is the active tab.
    fn write_log_for(&mut self, feature: Feature, line: &str) {
        // Worker modules produce English diagnostics; localise them for the
        // buffers on screen while the on-disk log keeps the original text.
        let display = crate::i18n::tr_generated(line);
        Self::append_log_buf(&mut self.tab_logs[feature.index()], &display);
        if feature == self.current {
            Self::append_log_buf(&mut self.log_text, &display);
            if !self.animations {
                Self::append_log_buf(&mut self.log_display, &display);
            }
        }
        core::file_log(line);
    }

    fn write_log(&mut self, line: &str) {
        self.write_log_for(self.current, line);
    }

    /// Append one line to a log buffer, trimming the oldest half when it grows
    /// past a megabyte so long sessions stay responsive.
    fn append_log_buf(buf: &mut String, line: &str) {
        buf.push_str(line);
        buf.push('\n');
        if buf.len() > 1_000_000 {
            let keep = buf.len() - 500_000;
            let cut = buf[keep..]
                .find('\n')
                .map(|pos| keep + pos + 1)
                .unwrap_or(keep);
            buf.drain(..cut);
        }
    }

    /// Write an error to the log panel and show the matching message box, so
    /// problems stay visible after the dialog is dismissed.
    fn log_error_for(&mut self, feature: Feature, title: &str, text: &str) {
        self.write_log_for(feature, &crate::i18n::trf("ERROR: {}", &[text]));
        error_dialog(title, text);
    }

    fn log_error(&mut self, title: &str, text: &str) {
        self.log_error_for(self.current, title, text);
    }

    /// Empty the visible log panel for the current tab. The log file on disk
    /// keeps its history; only the panel is refreshed/cleared.
    fn clear_log_panel(&mut self) {
        self.tab_logs[self.current.index()].clear();
        self.log_text.clear();
        self.log_display.clear();
        self.log_galley = None;
        self.log_wipe = false;
    }

    /// Ask GitHub for the newest release on a worker thread. Called at
    /// startup and from the Settings "Check for updates" button.
    fn start_update_check(&mut self, auto: bool) {
        self.update_state = UpdateState::Checking;
        self.update_banner_hidden = false;
        let tx = self.tx.clone();
        std::thread::spawn(move || {
            let _ = tx.send(Msg::UpdateChecked {
                result: update::check_latest(),
                auto,
            });
        });
    }

    /// Download the setup of the available release to a temp folder and
    /// install it in place over the folder that holds the running PUSA.
    fn start_update_download(&mut self) {
        let UpdateState::Available(release) = &self.update_state else {
            return;
        };
        let release = release.clone();
        let Some(url) = release.setup_url.clone() else {
            let _ = shell_open::open_url(&release.html_url);
            return;
        };
        self.update_state = UpdateState::Downloading(release.clone());
        let tx = self.tx.clone();
        std::thread::spawn(move || {
            let dest = update::download_dir().join(format!(
                "PUSA_Setup_{}.exe",
                core::sanitize_name(&release.version)
            ));
            let result = update::download(&url, &dest).map(|_| dest);
            let _ = tx.send(Msg::UpdateDownloaded { release, result });
        });
    }

    /// Banner shown under the tab strip when a newer release is available or
    /// its download is in progress.
    fn update_banner(&mut self, ui: &mut egui::Ui) {
        let visible = !self.update_banner_hidden
            && matches!(
                self.update_state,
                UpdateState::Available(_) | UpdateState::Downloading(_) | UpdateState::Installing
            );
        if !visible {
            return;
        }
        let mut download = false;
        let mut notes = false;
        let mut hide = false;
        let (fill, stroke) = theme::tab_strip_colors(self.theme);
        egui::Frame::new()
            .fill(fill)
            .stroke(egui::Stroke::new(1.0, stroke))
            .corner_radius(8)
            .inner_margin(egui::Margin::symmetric(10, 6))
            .show(ui, |ui| match &self.update_state {
                UpdateState::Available(release) => {
                    ui.horizontal(|ui| {
                        ui.label(
                            egui::RichText::new(crate::i18n::trf(
                                "PUSA {} is available (installed: v{}).",
                                &[release.version.as_str(), env!("CARGO_PKG_VERSION")],
                            ))
                            .strong(),
                        );
                        if release.setup_url.is_some() {
                            if animated_button(
                                ui,
                                true,
                                Some(true),
                                egui::Button::new(crate::i18n::tr("Download & install")),
                            )
                            .on_hover_text(crate::i18n::tr(
                                "Download the new setup and install it over this copy. \
                                 Your settings and captured backups are kept.",
                            ))
                            .clicked()
                            {
                                download = true;
                            }
                        } else if animated_button(
                            ui,
                            true,
                            Some(true),
                            egui::Button::new(crate::i18n::tr("Open release page")),
                        )
                        .clicked()
                        {
                            notes = true;
                        }
                        if animated_button(
                            ui,
                            true,
                            None,
                            egui::Button::new(crate::i18n::tr("Release notes")),
                        )
                        .clicked()
                        {
                            notes = true;
                        }
                        if animated_button(
                            ui,
                            true,
                            None,
                            egui::Button::new(crate::i18n::tr("Later")),
                        )
                        .clicked()
                        {
                            hide = true;
                        }
                    });
                }
                UpdateState::Downloading(release) => {
                    ui.horizontal(|ui| {
                        ui.spinner();
                        ui.label(crate::i18n::trf(
                            "Downloading PUSA {}...",
                            &[release.version.as_str()],
                        ));
                    });
                }
                UpdateState::Installing => {
                    ui.horizontal(|ui| {
                        ui.spinner();
                        ui.label(crate::i18n::tr("Starting the updater..."));
                    });
                }
                _ => {}
            });
        if download {
            self.start_update_download();
        }
        if notes {
            let url = match &self.update_state {
                UpdateState::Available(release) if release.setup_url.is_some() => {
                    release.html_url.clone()
                }
                UpdateState::Available(release) => release.html_url.clone(),
                _ => update::releases_url(),
            };
            if let Err(e) = shell_open::open_url(&url) {
                error_dialog(crate::i18n::tr("Cannot open the release page"), &e);
            }
        }
        if hide {
            self.update_banner_hidden = true;
        }
        ui.add_space(6.0);
    }

    /// "Updates" block inside the Settings panel: current version, status and
    /// buttons to check again or install the available release.
    fn update_settings_section(&mut self, ui: &mut egui::Ui, changed: &mut bool) {
        ui.add_space(10.0);
        ui.separator();
        ui.add_space(6.0);
        let section = ui
            .scope(|ui| {
                ui.label(egui::RichText::new(crate::i18n::tr("Updates")).strong());
                ui.label(
                    egui::RichText::new(crate::i18n::trf(
                        "Installed version: v{}",
                        &[env!("CARGO_PKG_VERSION")],
                    ))
                    .small()
                    .color(ui.visuals().weak_text_color()),
                );
                if ui
            .checkbox(
                &mut self.auto_check_updates,
                crate::i18n::tr("Check for updates automatically at startup"),
            )
            .on_hover_text(crate::i18n::tr(
                "When a newer release is found at startup, PUSA asks whether to download and \
                 install it now. Nothing is installed without your confirmation.",
            ))
            .changed()
        {
            *changed = true;
        }
                ui.label(
                    egui::RichText::new(
                        crate::i18n::tr("When automatic checks are off you can still check manually below."),
                    )
                    .small()
                    .color(ui.visuals().weak_text_color()),
                );
                ui.add_space(4.0);
                let mut check = false;
                let mut download = false;
                let mut notes = false;
                match &self.update_state {
                    UpdateState::Checking => {
                        ui.horizontal(|ui| {
                            ui.spinner();
                            ui.label(crate::i18n::tr("Checking GitHub for updates..."));
                        });
                    }
                    UpdateState::Idle => {
                        ui.label(crate::i18n::tr("PUSA is up to date."));
                        if animated_button(ui, true, None, egui::Button::new(crate::i18n::tr("Check for updates")))
                            .clicked()
                        {
                            check = true;
                        }
                    }
                    UpdateState::Failed(e) => {
                        ui.label(crate::i18n::trf(
                            "Could not check for updates: {}",
                            &[e.as_str()],
                        ));
                        if animated_button(ui, true, None, egui::Button::new(crate::i18n::tr("Check again")))
                            .clicked()
                        {
                            check = true;
                        }
                    }
                    UpdateState::Available(release) => {
                        ui.label(
                            egui::RichText::new(crate::i18n::trf(
                                "PUSA {} is available.",
                                &[release.version.as_str()],
                            ))
                            .strong(),
                        );
                        ui.label(
                    egui::RichText::new(
                        crate::i18n::tr("Download & install updates this copy in place; no need to uninstall \
                         the old version first. Settings and backups are kept."),
                    )
                    .small()
                    .color(ui.visuals().weak_text_color()),
                );
                        ui.horizontal(|ui| {
                            if release.setup_url.is_some() {
                                if animated_button(
                                    ui,
                                    true,
                                    Some(true),
                                    egui::Button::new(crate::i18n::tr("Download & install")),
                                )
                                .clicked()
                                {
                                    download = true;
                                }
                            }
                            if animated_button(ui, true, None, egui::Button::new(crate::i18n::tr("Release notes")))
                                .clicked()
                            {
                                notes = true;
                            }
                            if animated_button(ui, true, None, egui::Button::new(crate::i18n::tr("Check again")))
                                .clicked()
                            {
                                check = true;
                            }
                        });
                    }
                    UpdateState::Downloading(release) => {
                        ui.horizontal(|ui| {
                            ui.spinner();
                            ui.label(crate::i18n::trf(
                                "Downloading PUSA {}...",
                                &[release.version.as_str()],
                            ));
                        });
                    }
                    UpdateState::Installing => {
                        ui.horizontal(|ui| {
                            ui.spinner();
                            ui.label(crate::i18n::tr("Starting the updater..."));
                        });
                    }
                }
                if check {
                    self.start_update_check(false);
                }
                if download {
                    self.start_update_download();
                }
                if notes {
                    let url = match &self.update_state {
                        UpdateState::Available(release) => release.html_url.clone(),
                        _ => update::releases_url(),
                    };
                    if let Err(e) = shell_open::open_url(&url) {
                        error_dialog(crate::i18n::tr("Cannot open the release page"), &e);
                    }
                }
            })
            .response;
        self.hint_rects
            .insert(HintKey::SettingsUpdates, section.rect);
    }

    /// Drop the current selection, rewind the log and start the app-list
    /// collapse/grow animation; the actual rescan runs on a worker thread.
    /// With animations disabled the rescan also happens in the background, so
    /// pressing Refresh never freezes the window.
    fn refresh_apps(&mut self, now: f64) {
        self.selected = None;
        self.t2_app.clear();
        self.t2_folder.clear();
        self.b3_selected.clear();
        self.tab_logs[self.current.index()].clear();
        self.log_text.clear();
        self.log_galley = None;
        if !self.animations {
            self.log_display.clear();
            self.log_wipe = false;
            self.list_anim_start = None;
            self.list_anim_phase = 0;
            self.start_app_scan(true, true);
            return;
        }
        self.log_wipe = true;
        self.list_anim_old_len = self.filtered.len();
        self.list_anim_new_len = 0;
        self.list_anim_phase = 1;
        self.list_anim_phase_start = now;
        self.list_anim_start = Some(now);
    }

    /// Start a registry sweep on a worker thread. `scan_id` makes sure that a
    /// slow, older scan cannot replace the results of a newer one. `log_result`
    /// is false when the scan only refreshes the shared base list for another
    /// tab, so that tab's refresh never adds duplicate lines to the capture log.
    fn start_app_scan(&mut self, refresh: bool, log_result: bool) {
        self.scan_id = self.scan_id.wrapping_add(1);
        let scan_id = self.scan_id;
        self.apps_loading = true;
        let tx = self.tx.clone();
        std::thread::spawn(move || {
            let result = capture::list_installed_apps();
            let _ = tx.send(Msg::Apps {
                scan_id,
                refresh,
                log_result,
                result,
            });
        });
    }

    /// Scan registry keys and AppData folders on a worker thread.
    fn start_leftover_scan(&mut self) {
        if self.leftovers_loading {
            return;
        }
        self.leftovers_loading = true;
        self.leftovers_selected.clear();
        self.leftover_status =
            crate::i18n::tr("Scanning registry keys, AppData and services...").to_string();
        let tx = self.tx.clone();
        let log = self.log_sink_for(Feature::Leftovers);
        std::thread::spawn(move || {
            let result = leftovers::scan(&log);
            let _ = tx.send(Msg::Leftovers { result });
        });
    }

    fn start_autorun_scan(&mut self) {
        if self.autoruns_loading {
            return;
        }
        self.autoruns_loading = true;
        self.autoruns_status = crate::i18n::tr("Scanning Windows autostart entries...").to_string();
        let tx = self.tx.clone();
        let log = self.log_sink_for(Feature::Autoruns);
        std::thread::spawn(move || {
            let result = autoruns::scan();
            if let Ok(entries) = &result {
                let high = entries
                    .iter()
                    .filter(|entry| entry.risk == AutorunRisk::High)
                    .count();
                let review = entries
                    .iter()
                    .filter(|entry| entry.risk == AutorunRisk::Review)
                    .count();
                let trusted = entries
                    .iter()
                    .filter(|entry| entry.risk == AutorunRisk::Trusted)
                    .count();
                log(&crate::i18n::trf(
                    "Scanned {} autostart entries: {} Windows component(s), {} possibly malicious, {} with malicious indicators.",
                    &[
                        &entries.len().to_string(),
                        &trusted.to_string(),
                        &review.to_string(),
                        &high.to_string(),
                    ],
                ));
            }
            let _ = tx.send(Msg::Autoruns { result });
        });
    }

    // -----------------------------------------------------------------
    // Protection tab: offline scan, quarantine and live monitor
    // -----------------------------------------------------------------

    /// Start the behavioural monitor on a background thread. Calling it while
    /// the monitor is already running is a no-op.
    fn start_monitor(&mut self) {
        if self.prot_monitor_on {
            return;
        }
        // A fresh flag is used for each run, so stopping and starting again
        // never leaves a stale "stop" value behind.
        self.prot_monitor_stop = Arc::new(AtomicBool::new(false));
        self.prot_monitor_on = true;
        let tx = self.tx.clone();
        let log = self.log_sink_for(Feature::Protection);
        let auto_block = self.prot_auto_block_flag.clone();
        let stop = self.prot_monitor_stop.clone();
        protection::spawn_monitor(
            move |alert| {
                let _ = tx.send(Msg::ProtectionAlert(alert));
            },
            log,
            auto_block,
            stop,
        );
        self.write_log_for(
            Feature::Protection,
            crate::i18n::tr("Real-time protection enabled: monitoring processes, core Windows modules and startup entries."),
        );
    }

    fn stop_monitor(&mut self) {
        if !self.prot_monitor_on {
            return;
        }
        self.prot_monitor_stop.store(true, Ordering::Relaxed);
        self.prot_monitor_on = false;
        self.write_log_for(
            Feature::Protection,
            crate::i18n::tr("Real-time protection turned off."),
        );
    }

    fn toggle_monitor(&mut self) {
        if self.prot_monitor_on {
            self.stop_monitor();
        } else {
            self.start_monitor();
        }
        self.save_settings();
    }

    fn start_protection_scan(&mut self, roots: Vec<PathBuf>) {
        if self.prot_scanning {
            return;
        }
        if roots.is_empty() {
            self.log_error_for(
                Feature::Protection,
                crate::i18n::tr("Nothing to scan"),
                crate::i18n::tr(
                    "No scannable folders were found. Use Scan folder to pick a location.",
                ),
            );
            return;
        }
        self.prot_scanning = true;
        self.prot_cancel.store(false, Ordering::Relaxed);
        self.prot_scan_counter.store(0, Ordering::Relaxed);
        self.prot_findings.clear();
        self.prot_selected.clear();
        self.prot_status = crate::i18n::trf(
            "Scanning {} location(s)...",
            &[roots.len().to_string().as_str()],
        );
        self.write_log_for(
            Feature::Protection,
            &crate::i18n::trf(
                "==== Protection scan started: {} location(s) ====",
                &[&roots.len().to_string()],
            ),
        );
        for root in &roots {
            self.write_log_for(
                Feature::Protection,
                &crate::i18n::trf("Scanning: {}", &[&root.display().to_string()]),
            );
        }
        let tx = self.tx.clone();
        let log = self.log_sink_for(Feature::Protection);
        let cancel = self.prot_cancel.clone();
        let counter = self.prot_scan_counter.clone();
        std::thread::spawn(move || {
            let report = protection::scan(&roots, &log, &cancel, &counter);
            let _ = tx.send(Msg::ProtectionScanDone { report });
        });
    }

    /// Quarantine one or more files. Files on the findings list use their
    /// stored score/reasons; anything else is analysed first.
    fn quarantine_paths(&mut self, paths: Vec<PathBuf>) {
        let mut failed: Vec<String> = Vec::new();
        for path in paths {
            let (severity, score, reasons) = self
                .prot_findings
                .iter()
                .find(|finding| finding.path == path)
                .map(|finding| (finding.severity, finding.score, finding.reasons.clone()))
                .or_else(|| {
                    protection::analyze_file(&path)
                        .map(|finding| (finding.severity, finding.score, finding.reasons))
                })
                .unwrap_or((
                    Severity::Medium,
                    30,
                    vec![
                        crate::i18n::tr("Manually selected for quarantine by the user.")
                            .to_string(),
                    ],
                ));
            match protection::quarantine_file(&path, severity, score, &reasons) {
                Ok(entry) => {
                    self.write_log_for(
                        Feature::Protection,
                        &crate::i18n::trf(
                            "QUARANTINED: {} (id {}, score {})",
                            &[
                                &path.display().to_string(),
                                &entry.id.to_string(),
                                &score.to_string(),
                            ],
                        ),
                    );
                    self.prot_findings.retain(|finding| finding.path != path);
                    self.prot_selected.remove(&path);
                    self.prot_status = crate::i18n::trf(
                        "Quarantined {}",
                        &[&path
                            .file_name()
                            .map(|name| name.to_string_lossy().to_string())
                            .unwrap_or_else(|| path.display().to_string())],
                    );
                }
                Err(e) => {
                    self.write_log_for(
                        Feature::Protection,
                        &crate::i18n::trf("ERROR: {}", &[&e.to_string()]),
                    );
                    failed.push(e);
                }
            }
        }
        self.prot_quarantine = protection::list_quarantine();
        if let Some(first) = failed.into_iter().next() {
            error_dialog(crate::i18n::tr("Quarantine failed"), &first);
        }
    }

    /// Permanently delete files, scheduling locked ones for deletion at the
    /// next restart.
    fn delete_paths(&mut self, paths: Vec<PathBuf>) {
        let mut failed: Vec<String> = Vec::new();
        for path in paths {
            match protection::remove_file_permanently(&path) {
                Ok(outcome) => {
                    self.write_log_for(
                        Feature::Protection,
                        &crate::i18n::trf(
                            "PERMANENTLY REMOVED: {} ({})",
                            &[
                                &path.display().to_string(),
                                crate::i18n::tr(outcome.message()),
                            ],
                        ),
                    );
                    self.prot_findings.retain(|finding| finding.path != path);
                    self.prot_selected.remove(&path);
                    self.prot_status = crate::i18n::trf(
                        "{} {}",
                        &[
                            &path
                                .file_name()
                                .map(|name| name.to_string_lossy().to_string())
                                .unwrap_or_else(|| path.display().to_string()),
                            crate::i18n::tr(outcome.message()),
                        ],
                    );
                }
                Err(e) => {
                    self.write_log_for(
                        Feature::Protection,
                        &crate::i18n::trf("ERROR: {}", &[&e.to_string()]),
                    );
                    failed.push(e);
                }
            }
        }
        if let Some(first) = failed.into_iter().next() {
            error_dialog(crate::i18n::tr("Delete failed"), &first);
        }
    }

    fn restore_quarantine_entry(&mut self, id: &str) {
        let Some(entry) = self
            .prot_quarantine
            .iter()
            .find(|entry| entry.id == id)
            .cloned()
        else {
            return;
        };
        match protection::restore_quarantine(&entry) {
            Ok(()) => {
                self.write_log_for(
                    Feature::Protection,
                    &crate::i18n::trf(
                        "RESTORED FROM QUARANTINE: {} -> {}",
                        &[&entry.name, &entry.original],
                    ),
                );
                self.prot_status = crate::i18n::trf("Restored {}", &[entry.name.as_str()]);
            }
            Err(e) => {
                self.write_log_for(
                    Feature::Protection,
                    &crate::i18n::trf("ERROR: {}", &[&e.to_string()]),
                );
                error_dialog(crate::i18n::tr("Restore failed"), &e);
            }
        }
        self.prot_quarantine = protection::list_quarantine();
    }

    fn delete_quarantine_entry(&mut self, id: &str) {
        let Some(entry) = self
            .prot_quarantine
            .iter()
            .find(|entry| entry.id == id)
            .cloned()
        else {
            return;
        };
        match protection::delete_quarantine(&entry) {
            Ok(outcome) => {
                self.write_log_for(
                    Feature::Protection,
                    &crate::i18n::trf(
                        "DELETED QUARANTINED COPY: {} ({})",
                        &[&entry.name, crate::i18n::tr(outcome.message())],
                    ),
                );
                self.prot_status =
                    crate::i18n::trf("Deleted quarantined copy of {}", &[entry.name.as_str()]);
            }
            Err(e) => {
                self.write_log_for(
                    Feature::Protection,
                    &crate::i18n::trf("ERROR: {}", &[&e.to_string()]),
                );
                error_dialog(crate::i18n::tr("Delete failed"), &e);
            }
        }
        self.prot_quarantine = protection::list_quarantine();
    }

    // -----------------------------------------------------------------
    // First-run guided hints
    // -----------------------------------------------------------------

    fn hint_steps(&self) -> Vec<HintStep> {
        let mut steps: Vec<HintStep> = Vec::new();
        steps.push(HintStep {
            key: HintKey::TabStrip,
            title: crate::i18n::tr("Welcome to PUSA"),
            body: crate::i18n::tr_template(
                "This strip holds every workspace tab. Click a numbered tab to switch tools; \
                   your current tab and its selections are kept while you move around.",
            )
            .to_string(),
        });
        for feature in self.visible_features() {
            let (title, body) = match feature {
                Feature::CaptureBackup => (
                    crate::i18n::tr("Capture & Back up"),
                    crate::i18n::tr_template("This is the first tab on a fresh install. Pick an installed application and \
                     press Capture & build setup to package its files, registry keys and AppData. \
                     Switch to Backup to create a .psbu backup of one or more applications."),
                ),
                Feature::Protection => (
                    crate::i18n::tr("Protection"),
                    crate::i18n::tr_template("Offline malware protection. Quick scan uses heuristics on files (packing, \
                     entropy, suspicious imports, scripts, keylogger APIs). Real-time protection \
                     monitors processes, core Windows modules and startup entries, and can block \
                     and quarantine threats automatically. Findings can be quarantined or deleted, \
                     with step-by-step remediation guidance below."),
                ),
                Feature::Restore => (
                    crate::i18n::tr("Restore from a backup"),
                    crate::i18n::tr_template("Open a .psbu backup made on this or another PC (or drop it on the window) and \
                     install the selected applications, AppData folders and registry keys."),
                ),
                Feature::Leftovers => (
                    crate::i18n::tr("Registry, AppData & services"),
                    crate::i18n::tr_template(
                        "Audit registry keys, AppData folders and Windows services that belong \
                         to installed applications and to programs you already uninstalled. \
                         Windows and driver entries are protected and cannot be cleaned.",
                    ),
                ),
                Feature::Autoruns => (
                    crate::i18n::tr("Autoruns"),
                    crate::i18n::tr_template("Lists Run/RunOnce keys, Startup folders, scheduled tasks, services and drivers, \
                     and marks entries with suspicious indicators. Click a row for details and \
                     removal guidance."),
                ),
                Feature::UnpackPma => (
                    crate::i18n::tr("UnpackPMA"),
                    crate::i18n::tr_template("This tab now sits at the end of the strip. Use it to unpack a setup/installer \
                     and repack it as a standalone setup."),
                ),
            };
            steps.push(HintStep {
                key: HintKey::Tab(feature),
                title,
                body: body.to_string(),
            });
        }
        steps.push(HintStep {
            key: HintKey::Content,
            title: crate::i18n::tr("Tab workspace"),
            body: crate::i18n::tr_template(
                "The workspace changes with the selected tab. Headings stay at the top, lists \
                   fill the middle, and the Action column lives in the bottom panel.",
            )
            .to_string(),
        });
        steps.push(HintStep {
            key: HintKey::ClearLog,
            title: crate::i18n::tr("Clear log"),
            body: crate::i18n::tr_template(
                "Empties only the log panel for the current tab. The log file on disk keeps its \
                   full history.",
            )
            .to_string(),
        });
        steps.push(HintStep {
            key: HintKey::Refresh,
            title: crate::i18n::tr("Refresh"),
            body: crate::i18n::tr_template(
                "Rescans the data shown on the current tab and clears its selection. On \
                   Protection it reloads the quarantine list.",
            )
            .to_string(),
        });
        steps.push(HintStep {
            key: HintKey::PrimaryAction,
            title: crate::i18n::tr("Main action"),
            body: crate::i18n::tr_template(
                "The highlighted button performs the main action of the current tab, for example \
                   Capture & build setup, Create backup or Quarantine selected. The green status \
                   line below it reports the latest result.",
            )
            .to_string(),
        });
        steps.push(HintStep {
            key: HintKey::LogPanel,
            title: crate::i18n::tr("Log panel"),
            body: crate::i18n::tr_template(
                "Each tab has its own log. Switching tabs shows the selected tab's saved log \
                   again without clearing the other tabs. Background progress bars and errors \
                   appear here, and you can drag the panel's top edge to resize it.",
            )
            .to_string(),
        });
        steps.push(HintStep {
            key: HintKey::SettingsButton,
            title: crate::i18n::tr("Settings"),
            body: crate::i18n::tr_template(
                "Settings holds appearance, performance, tab order, protection, update and hint \
                   options. Everything is saved as soon as you change it.",
            )
            .to_string(),
        });
        steps.push(HintStep {
            key: HintKey::SettingsAppearance,
            title: crate::i18n::tr("Settings: Appearance"),
            body: crate::i18n::tr_template(
                "Choose a theme. The change is applied immediately and remembered for the next \
                   launch.",
            )
            .to_string(),
        });
        steps.push(HintStep {
            key: HintKey::SettingsPerformance,
            title: crate::i18n::tr("Settings: Performance"),
            body: crate::i18n::tr(
                "Turn animations off on older PCs: screens open instantly and the log updates \
                   without the typing effect.",
            )
            .to_string(),
        });
        steps.push(HintStep {
            key: HintKey::SettingsTabs,
            title: crate::i18n::tr("Settings: Tabs"),
            body: crate::i18n::tr_template(
                "Reorder tabs with the arrows, hide tabs with Show, and optionally order tabs by \
                   how often you press their main action. Usage counts apply from the next launch \
                   so tabs never move while you work. Reset restores the default order with \
                   Capture & Back up first and UnpackPMA last.",
            )
            .to_string(),
        });
        steps.push(HintStep {
            key: HintKey::SettingsProtection,
            title: crate::i18n::tr("Settings: Protection"),
            body: crate::i18n::tr_template(
                "Turn real-time protection and automatic blocking on or off. The monitor starts \
                   with PUSA when enabled, and only touches suspicious sources outside Windows \
                   and Program Files.",
            )
            .to_string(),
        });
        steps.push(HintStep {
            key: HintKey::SettingsUpdates,
            title: crate::i18n::tr("Settings: Updates"),
            body: crate::i18n::tr_template(
                "PUSA can check GitHub automatically at startup and ask whether to update. You \
                   can also check manually here at any time; settings and backups are kept during \
                   an in-place update.",
            )
            .to_string(),
        });
        steps.push(HintStep {
            key: HintKey::SettingsHints,
            title: crate::i18n::tr("Settings: Guided hints"),
            body: crate::i18n::tr_template(
                "This tour runs only on first launch. Clear Show guided hints to turn hints off, \
                   or press Replay guided hints to see it again.",
            )
            .to_string(),
        });
        if self.visible_features().contains(&Feature::Protection) {
            steps.push(HintStep {
                key: HintKey::ProtectionMonitor,
                title: crate::i18n::tr("Protection: Real-time monitor"),
                body: crate::i18n::tr_template(
                    "Watch running processes for core Windows processes launching command or \
                       script hosts, suspicious modules loaded into explorer.exe/lsass.exe and \
                       similar processes (injection or keylogger hooks), and new Run/RunOnce or \
                       Startup-folder entries. Automatic blocking quarantines the source and \
                       removes the persistence entry.",
                )
                .to_string(),
            });
            steps.push(HintStep {
                key: HintKey::ProtectionQuickScan,
                title: crate::i18n::tr("Protection: Quick scan"),
                body: crate::i18n::tr_template(
                    "Scans Downloads, Desktop, Documents, Temp, per-user programs and Startup \
                       folders with offline heuristics. Nothing is uploaded.",
                )
                .to_string(),
            });
            steps.push(HintStep {
                key: HintKey::ProtectionScanFolder,
                title: crate::i18n::tr("Protection: Scan folder"),
                body: crate::i18n::tr_template(
                    "Run the same heuristic analysis on any folder or drive you choose.",
                )
                .to_string(),
            });
            steps.push(HintStep {
                key: HintKey::ProtectionFindings,
                title: crate::i18n::tr("Protection: Scan results"),
                body: crate::i18n::tr_template(
                    "Suspicious files are listed with a severity, score and reasons. Select rows \
                       to quarantine (reversible) or delete them (permanent). Hover a file name to \
                       read every indicator behind its score.",
                )
                .to_string(),
            });
            steps.push(HintStep {
                key: HintKey::ProtectionAlerts,
                title: crate::i18n::tr("Protection: Real-time alerts"),
                body: crate::i18n::tr_template(
                    "Alerts show what the monitor detected while PUSA was running. BLOCKED means \
                       the source was stopped, quarantined, scheduled for deletion on restart, or \
                       removed from startup.",
                )
                .to_string(),
            });
            steps.push(HintStep {
                key: HintKey::ProtectionQuarantine,
                title: crate::i18n::tr("Protection: Quarantine"),
                body: crate::i18n::tr_template(
                    "Quarantine keeps a suspicious file safely with its original path and \
                       indicators. Restore puts it back; Delete permanently removes the stored \
                       copy. Quarantined files are never executed.",
                )
                .to_string(),
            });
            steps.push(HintStep {
                key: HintKey::ProtectionGuidance,
                title: crate::i18n::tr("Protection: Remediation guidance"),
                body: crate::i18n::tr_template(
                    "Step-by-step advice if something was found: disconnect from the internet, \
                       quarantine or delete the file, restart and rescan, check startup entries, \
                       run a full Microsoft Defender scan, and what to do when a file cannot be \
                       deleted.",
                )
                .to_string(),
            });
        }
        steps
    }

    /// True while the first-run guided tour is on screen.
    fn hints_active(&self) -> bool {
        self.hints_enabled && !self.hints_completed
    }

    /// Hint key targeted by the current tour step, if the tour is active.
    fn current_hint_key(&self) -> Option<HintKey> {
        if !self.hints_active() {
            return None;
        }
        let steps = self.hint_steps();
        steps.get(self.hint_step).map(|step| step.key)
    }

    /// Make the tab/Settings state match the current hint step before the UI
    /// is painted, so the target widget's rect exists when the bubble is drawn.
    fn sync_hints(&mut self, now: f64) {
        if !self.hints_enabled || self.hints_completed {
            return;
        }
        let steps = self.hint_steps();
        if steps.is_empty() || self.hint_step >= steps.len() {
            self.finish_hints();
            return;
        }
        let key = steps[self.hint_step].key;
        if key.is_settings() {
            if !self.settings_open {
                self.settings_open = true;
                self.hint_forced_settings = true;
            }
        } else if self.hint_forced_settings {
            self.settings_open = false;
            self.hint_forced_settings = false;
        }
        if key.is_protection()
            && self.current != Feature::Protection
            && self.visible_features().contains(&Feature::Protection)
        {
            self.switch_feature(Feature::Protection, now);
        }
    }

    fn finish_hints(&mut self) {
        self.hints_completed = true;
        self.hint_step = 0;
        if self.hint_forced_settings {
            self.settings_open = false;
            self.hint_forced_settings = false;
        }
        self.save_settings();
    }

    /// Draw the dim layer, the highlight around the target widget and the
    /// bubble with Back / Skip / Next buttons.
    fn hint_overlay(&mut self, ctx: &egui::Context) {
        if !self.hints_enabled || self.hints_completed {
            return;
        }
        let steps = self.hint_steps();
        if steps.is_empty() || self.hint_step >= steps.len() {
            self.finish_hints();
            return;
        }
        let index = self.hint_step;
        let step = &steps[index];
        let Some(rect) = self.hint_rects.get(&step.key).copied() else {
            return;
        };
        let total = steps.len();
        let screen = ctx.content_rect();
        let accent = ctx.global_style().visuals.hyperlink_color;

        ctx.layer_painter(egui::LayerId::new(
            egui::Order::Middle,
            egui::Id::unique("hint_dim"),
        ))
        .rect_filled(screen, 0.0, egui::Color32::from_black_alpha(52));
        ctx.layer_painter(egui::LayerId::new(
            egui::Order::Foreground,
            egui::Id::unique("hint_highlight"),
        ))
        .rect_stroke(
            rect.expand(3.0),
            6.0,
            egui::Stroke::new(2.5, accent),
            egui::StrokeKind::Outside,
        );

        let bubble_w = 340.0_f32.min((screen.width() - 24.0).max(220.0));
        let gap = 12.0;
        let estimated_h = 250.0_f32;
        let max_x = (screen.right() - bubble_w - 12.0).max(screen.left() + 12.0);
        let x = (rect.center().x - bubble_w / 2.0).clamp(screen.left() + 12.0, max_x);
        let below = rect.bottom() + gap;
        let above = rect.top() - gap - estimated_h;
        let y = if below + estimated_h <= screen.bottom() - 8.0 {
            below
        } else if above >= screen.top() + 8.0 {
            above
        } else {
            (screen.bottom() - estimated_h - 8.0).max(screen.top() + 8.0)
        };

        let mut back = ctx.input(|i| i.key_pressed(egui::Key::ArrowLeft));
        let mut next = ctx.input(|i| {
            i.key_pressed(egui::Key::ArrowRight)
                || i.key_pressed(egui::Key::Enter)
                || i.key_pressed(egui::Key::Space)
        });
        let mut skip = ctx.input(|i| i.key_pressed(egui::Key::Escape));
        egui::Area::new(egui::Id::unique("hint_bubble"))
            .order(egui::Order::Tooltip)
            .fixed_pos(egui::pos2(x, y))
            .show(ctx, |ui| {
                egui::Frame::window(ui.style())
                    .fill(ui.visuals().window_fill)
                    .stroke(egui::Stroke::new(1.5, accent))
                    .corner_radius(8)
                    .inner_margin(egui::Margin::same(12))
                    .show(ui, |ui| {
                        ui.set_width(bubble_w - 24.0);
                        ui.label(
                            egui::RichText::new(step.title)
                                .size(16.0)
                                .strong()
                                .color(theme::heading_color(self.theme)),
                        );
                        ui.add_space(2.0);
                        ui.label(&step.body);
                        ui.add_space(8.0);
                        ui.horizontal(|ui| {
                            ui.label(
                                egui::RichText::new(format!("{} / {}", index + 1, total))
                                    .small()
                                    .color(ui.visuals().weak_text_color()),
                            );
                            if index > 0
                                && animated_button(
                                    ui,
                                    true,
                                    None,
                                    egui::Button::new(crate::i18n::tr("Back")).small(),
                                )
                                .clicked()
                            {
                                back = true;
                            }
                            if animated_button(
                                ui,
                                true,
                                None,
                                egui::Button::new(crate::i18n::tr("Skip tour")).small(),
                            )
                            .clicked()
                            {
                                skip = true;
                            }
                            let next_label = if index + 1 < total {
                                crate::i18n::tr("Next")
                            } else {
                                crate::i18n::tr("Finish")
                            };
                            if primary_button(ui, true, next_label).clicked() {
                                next = true;
                            }
                        });
                    });
            });

        if skip {
            self.finish_hints();
        } else if back {
            self.hint_step = index.saturating_sub(1);
        } else if next {
            if index + 1 >= total {
                self.finish_hints();
            } else {
                self.hint_step = index + 1;
            }
        }
    }
    /// installed applications and the audit so stale uninstall entries vanish
    /// from every tab.
    fn clean_selected_leftovers(&mut self) {
        let selected: Vec<AppTrace> = self
            .leftovers
            .iter()
            .filter(|trace| self.leftovers_selected.contains(&trace.key()))
            .cloned()
            .collect();
        if selected.is_empty() || self.leftover_busy {
            return;
        }
        self.leftover_busy = true;
        self.leftover_status = crate::i18n::trf(
            "Cleaning {} leftover item(s)...",
            &[&selected.len().to_string()],
        );
        self.write_log_for(
            Feature::Leftovers,
            &crate::i18n::trf(
                "==== Cleanup started: {} leftover item(s) ====",
                &[&selected.len().to_string()],
            ),
        );
        let tx = self.tx.clone();
        let log = self.log_sink_for(Feature::Leftovers);
        std::thread::spawn(move || {
            let result = leftovers::clean(&selected, &log);
            let _ = tx.send(Msg::CleanDone { result });
        });
    }

    fn set_apps(&mut self, apps: Vec<AppInfo>, log_result: bool) {
        self.apps = apps;
        // Icons are keyed by application, not by row index, so they survive a
        // refresh without being extracted and uploaded again.
        self.selected = None;
        self.b3_selected.clear();
        self.rebuild_filter();
        if !log_result {
            // A background scan for another tab refreshes the shared list but
            // must not keep appending identical "Loaded ..." lines to the
            // Capture & Back up log every time that other tab refreshes.
            return;
        }
        let total = self.apps.len();
        let installed = self
            .apps
            .iter()
            .filter(|a| !a.system_component && !is_system_dependency(a))
            .count();
        self.write_log_for(
            Feature::CaptureBackup,
            &crate::i18n::trf(
                "Loaded {} application(s): {} installed, {} system component(s).",
                &[
                    &total.to_string(),
                    &installed.to_string(),
                    &(total - installed).to_string(),
                ],
            ),
        );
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
        // Captured setups go to the Desktop by default every time, unless the
        // user manually typed or browsed to an output folder.
        if !self.t2_out_manual {
            self.t2_out = desktop_dir();
        }
        if a.is_store {
            // Store packages live under protected WindowsApps and are
            // reinstalled by identity; they are always per-user.
            self.t2_folder.clear();
            self.t2_scope = "user".to_string();
            return;
        }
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

    /// One row of the installed-application list, including its icon.
    fn app_row(&mut self, ui: &mut egui::Ui, row: usize, total: usize, now: f64) {
        let factor = self.list_row_factor(row, total, now);
        if factor <= 0.01 {
            return;
        }
        let idx = self.filtered[row];
        let icon_key = app_icon_key(&self.apps[idx]);
        if !self.icons.contains_key(&icon_key) && !self.icon_pending.contains(&icon_key) {
            let app = self.apps[idx].clone();
            self.ensure_icon(&icon_key, &app);
        }
        let app = &self.apps[idx];
        let name = if app.is_store {
            format!("{}  ·  Microsoft Store", app.name)
        } else {
            app.name.clone()
        };
        let selected = self.selected == Some(idx);
        let width = ui.available_width();
        let (_id, rect) = ui.allocate_space(egui::vec2(width, LIST_ROW_HEIGHT * factor));
        let mut clicked = false;
        ui.scope_builder(
            egui::UiBuilder::new()
                .max_rect(rect)
                .layout(egui::Layout::left_to_right(egui::Align::Center)),
            |ui| {
                if let Some(tex) = self.icons.get(&icon_key) {
                    let icon = (16.0 * factor).clamp(2.0, 16.0);
                    ui.add(egui::Image::new(egui::load::SizedTexture::new(
                        tex.id(),
                        egui::vec2(icon, icon),
                    )));
                }
                let label_width = ui.available_width();
                let button_h = (LIST_ROW_HEIGHT - 3.0) * factor;
                clicked = ui
                    .add(
                        egui::Button::selectable(selected, (name.as_str(), egui::Atom::grow()))
                            .min_size(egui::vec2(label_width, button_h.max(1.0)))
                            .truncate(),
                    )
                    .clicked();
            },
        );
        if factor > 0.6 && self.list_anim_start.is_none() && clicked {
            self.select_app(idx);
        }
    }

    /// Ask the icon worker for an application icon. Extraction and decoding
    /// happen off the UI thread; the texture is uploaded when it arrives.
    fn ensure_icon(&mut self, key: &str, app: &AppInfo) {
        if self.icons.contains_key(key) || !self.icon_pending.insert(key.to_string()) {
            return;
        }
        let _ = self.icon_tx.send((key.to_string(), app.clone()));
    }

    fn run_repack(&mut self) {
        let packed = self.t1_in.trim().to_string();
        if packed.is_empty() || !Path::new(&packed).is_file() {
            self.log_error(
                crate::i18n::tr("Error"),
                crate::i18n::tr("Choose a valid setup file first."),
            );
            return;
        }
        let app = if self.t1_app.trim().is_empty() {
            core::app_name_from_file(Path::new(&packed))
        } else {
            self.t1_app.trim().to_string()
        };
        let out_dir = PathBuf::from(self.t1_out.trim());
        let out_exe = out_dir.join(format!("{}_Setup.exe", app));
        let out_text = self.t1_out.clone();
        self.remember_output_dir(&out_text);
        core::ensure_dir(&out_dir);
        self.t1_busy = true;
        self.t1_status = crate::i18n::tr("Working...").to_string();
        self.write_log(crate::i18n::tr("==== Repack job started ===="));

        let log = self.log_sink_for(Feature::UnpackPma);
        let tx = self.tx.clone();
        let scope = self.t1_scope.clone();
        std::thread::spawn(move || {
            progress::begin("repack", "Unpacking the PickMeApp setup");
            let packed = PathBuf::from(packed);
            let result =
                unpack::repack_packed_installer(&packed, &out_exe, Some(&app), &scope, &log);
            let result = if progress::cancelled() {
                Err(progress::CANCELLED.to_string())
            } else {
                result
            };
            progress::finish("repack");
            let open = result.as_ref().ok().map(PathBuf::from);
            let _ = tx.send(Msg::Done {
                feature: Feature::UnpackPma,
                error_title: crate::i18n::tr("Repack failed"),
                result,
                open,
            });
        });
    }

    fn run_capture(&mut self) {
        let Some(idx) = self.selected else {
            self.log_error(
                crate::i18n::tr("Error"),
                crate::i18n::tr("Select an installed application first."),
            );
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
        let out_text = self.t2_out.clone();
        let folder_text = self.t2_folder.clone();
        self.remember_output_dir(&out_text);
        if !a.is_store {
            self.remember_dir(Path::new(&folder_text));
        }
        core::ensure_dir(&out_dir);
        let folder = self.t2_folder.trim().to_string();
        let install_folder = if !a.is_store && !folder.is_empty() && Path::new(&folder).is_dir() {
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
        let shortcuts = if a.is_store {
            false
        } else {
            self.cap_shortcuts
        };
        let include_tasks = if a.is_store { false } else { self.cap_tasks };
        let scope = if a.is_store {
            "user".to_string()
        } else {
            self.t2_scope.clone()
        };

        self.t2_busy = true;
        self.write_log(&crate::i18n::trf(
            "==== Capture job started: {} ====",
            &[&app],
        ));

        let log = self.log_sink_for(Feature::CaptureBackup);
        let tx = self.tx.clone();
        std::thread::spawn(move || {
            progress::begin("capture", format!("Capturing {}", app));
            let mut keys: Vec<String> = Vec::new();
            if use_reg {
                keys = capture::candidate_registry_keys(&a);
                keys.retain(|k| capture::key_exists(k));
            }
            keys.extend(extra);
            let confirm = task_confirmer(tx.clone());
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
                include_tasks,
                if include_tasks {
                    Some(&confirm as &capture::TaskConfirm<'_>)
                } else {
                    None
                },
            );
            let result = if progress::cancelled() {
                Err(progress::CANCELLED.to_string())
            } else {
                result
            };
            progress::finish("capture");
            let open = result.as_ref().ok().map(PathBuf::from);
            let _ = tx.send(Msg::Done {
                feature: Feature::CaptureBackup,
                error_title: crate::i18n::tr("Capture failed"),
                result,
                open,
            });
        });
    }

    // -----------------------------------------------------------------
    // Protection tab UI
    // -----------------------------------------------------------------

    fn protection_tab(&mut self, ui: &mut egui::Ui) {
        egui::Frame::NONE
            .inner_margin(egui::Margin {
                left: 22,
                right: 22,
                top: 0,
                bottom: 0,
            })
            .show(ui, |ui| {
                self.headline(ui, crate::i18n::tr("Protection"));
                ui.label(
                    crate::i18n::tr("Offline malware protection: heuristic file scanning, real-time behavioural \
                     monitoring and quarantine. PUSA does not upload files or rely on cloud \
                     signatures; every result explains the local indicators behind it."),
                );
                ui.add_space(4.0);

                let mut toggle_monitor = false;
                let mut auto_block_changed = false;
                let frame = self.section_frame();
                let monitor_resp = frame.show(ui, |ui| {
                    ui.set_min_width(ui.available_width());
                    ui.horizontal(|ui| {
                        let (color, text) = if self.prot_monitor_on {
                            (
                                egui::Color32::from_rgb(0, 150, 80),
                                crate::i18n::tr("Real-time protection: ON"),
                            )
                        } else {
                            (ui.visuals().weak_text_color(), crate::i18n::tr("Real-time protection: OFF"))
                        };
                        ui.label(egui::RichText::new(text).strong().color(color));
                        let label = if self.prot_monitor_on {
                            crate::i18n::tr("Turn off")
                        } else {
                            crate::i18n::tr("Turn on")
                        };
                        if animated_button(ui, true, None, egui::Button::new(label)).clicked() {
                            toggle_monitor = true;
                        }
                        ui.add_space(8.0);
                        ui.label(crate::i18n::trf(
                            "Alerts this session: {}",
                            &[self.prot_alerts.len().to_string().as_str()],
                        ));
                    });
                    ui.horizontal(|ui| {
                        if ui
                            .checkbox(
                                &mut self.prot_auto_block,
                                crate::i18n::tr("Block & quarantine threats automatically"),
                            )
                            .changed()
                        {
                            auto_block_changed = true;
                        }
                        ui.label(
                            egui::RichText::new(
                                crate::i18n::tr("Only High/Medium findings outside Windows and Program Files are \
                                 touched."),
                            )
                            .small()
                            .color(ui.visuals().weak_text_color()),
                        );
                    });
                    ui.label(
                        egui::RichText::new(
                            crate::i18n::tr("Watches for core Windows processes launching command/script hosts, \
                             suspicious modules loaded into explorer.exe/lsass.exe/etc. (code \
                             injection, keylogger hooks) and new Run/RunOnce or Startup-folder \
                             entries."),
                        )
                        .small()
                        .color(ui.visuals().weak_text_color()),
                    );
                });
                self.hint_rects
                    .insert(HintKey::ProtectionMonitor, monitor_resp.response.rect);
                if toggle_monitor {
                    self.toggle_monitor();
                }
                if auto_block_changed {
                    self.prot_auto_block_flag
                        .store(self.prot_auto_block, Ordering::Relaxed);
                    self.save_settings();
                }
                ui.add_space(6.0);

                let mut quick_scan = false;
                let mut pick_folder = false;
                let mut stop_scan = false;
                ui.horizontal(|ui| {
                    let quick = animated_button(
                        ui,
                        !self.prot_scanning,
                        None,
                        egui::Button::new(crate::i18n::tr("Quick scan")),
                    );
                    self.hint_rects
                        .insert(HintKey::ProtectionQuickScan, quick.rect);
                    if quick
                        .on_hover_text(crate::i18n::tr(
                            "Scan Downloads, Desktop, Documents, Temp, per-user programs and \
                             Startup folders with offline heuristics. Nothing is uploaded.",
                        ))
                        .clicked()
                    {
                        quick_scan = true;
                    }
                    let folder = animated_button(
                        ui,
                        !self.prot_scanning,
                        None,
                        egui::Button::new(crate::i18n::tr("Scan folder...")),
                    );
                    self.hint_rects
                        .insert(HintKey::ProtectionScanFolder, folder.rect);
                    if folder
                        .on_hover_text(
                            crate::i18n::tr("Pick any folder or drive to scan with the offline heuristics."),
                        )
                        .clicked()
                    {
                        pick_folder = true;
                    }
                    if self.prot_scanning {
                        if animated_button(ui, true, None, egui::Button::new(crate::i18n::tr("Stop scan"))).clicked()
                        {
                            stop_scan = true;
                        }
                        ui.spinner();
                        ui.label(crate::i18n::trf(
                            "{} file(s) scanned",
                            &[self.prot_scan_counter.load(Ordering::Relaxed).to_string().as_str()],
                        ));
                    } else {
                        let high = self
                            .prot_findings
                            .iter()
                            .filter(|finding| finding.severity == Severity::High)
                            .count();
                        ui.label(crate::i18n::trf(
                            "{} finding(s) · {} high risk · {} quarantined",
                            &[
                                self.prot_findings.len().to_string().as_str(),
                                high.to_string().as_str(),
                                self.prot_quarantine.len().to_string().as_str(),
                            ],
                        ));
                    }
                });
                if quick_scan {
                    let roots = protection::quick_scan_roots();
                    self.start_protection_scan(roots);
                }
                if pick_folder {
                    let mut dialog =
                        rfd::FileDialog::new().set_title(crate::i18n::tr("Choose a folder to scan for malware"));
                    if let Some(dir) = self.picker_dir() {
                        dialog = dialog.set_directory(dir);
                    }
                    if let Some(dir) = dialog.pick_folder() {
                        self.remember_dir(&dir);
                        self.start_protection_scan(vec![dir]);
                    }
                }
                if stop_scan {
                    self.prot_cancel.store(true, Ordering::Relaxed);
                    self.prot_status = crate::i18n::tr("Stopping scan...").to_string();
                }
                if !self.prot_status.is_empty() {
                    ui.label(
                        egui::RichText::new(self.prot_status.clone())
                            .small()
                            .color(egui::Color32::from_rgb(0, 150, 80)),
                    );
                }
                ui.add_space(6.0);

                let mut select_all = false;
                let mut clear_sel = false;
                let mut clear_alerts = false;
                let mut quarantine_selected: Vec<PathBuf> = Vec::new();
                let mut delete_selected: Vec<PathBuf> = Vec::new();
                let mut row_quarantine: Option<PathBuf> = None;
                let mut row_delete: Option<PathBuf> = None;
                let mut row_inspect: Option<PathBuf> = None;
                let mut row_open: Option<PathBuf> = None;
                let mut restore_id: Option<String> = None;
                let mut delete_q_id: Option<String> = None;
                let hint_key = self.current_hint_key();

                let weak = ui.visuals().weak_text_color();
                let heading = theme::heading_color(self.theme);
                let dark = self.theme.is_dark();

                egui::ScrollArea::vertical()
                    .id_salt("protection_scroll").animated(self.animations)
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        // ---- Scan results ----
                        let frame = self.section_frame();
                        let findings_resp = frame.show(ui, |ui| {
                            ui.set_min_width(ui.available_width());
                            ui.horizontal(|ui| {
                                ui.label(
                                    egui::RichText::new(crate::i18n::trf(
                                        "Scan results ({})",
                                        &[self.prot_findings.len().to_string().as_str()],
                                    ))
                                    .strong()
                                    .color(heading),
                                );
                                if !self.prot_findings.is_empty() {
                                    if animated_button(
                                        ui,
                                        true,
                                        None,
                                        egui::Button::new(crate::i18n::tr("Select all")).small(),
                                    )
                                    .clicked()
                                    {
                                        select_all = true;
                                    }
                                    if animated_button(
                                        ui,
                                        !self.prot_selected.is_empty(),
                                        None,
                                        egui::Button::new(crate::i18n::tr("Clear")).small(),
                                    )
                                    .clicked()
                                    {
                                        clear_sel = true;
                                    }
                                    let selected_count = self.prot_selected.len();
                                    if animated_button(
                                        ui,
                                        selected_count > 0 && !self.prot_scanning,
                                        None,
                                        egui::Button::new(crate::i18n::trf(
                                            "Quarantine selected ({})",
                                            &[selected_count.to_string().as_str()],
                                        ))
                                        .small(),
                                    )
                                    .on_hover_text(crate::i18n::tr(
                                        "Move the selected files into the quarantine folder. \
                                         Quarantine is reversible.",
                                    ))
                                    .clicked()
                                    {
                                        quarantine_selected =
                                            self.prot_selected.iter().cloned().collect();
                                    }
                                    if animated_button(
                                        ui,
                                        selected_count > 0 && !self.prot_scanning,
                                        None,
                                        egui::Button::new(crate::i18n::trf(
                                            "Delete selected ({})",
                                            &[selected_count.to_string().as_str()],
                                        ))
                                        .small(),
                                    )
                                    .on_hover_text(crate::i18n::tr(
                                        "Permanently delete the selected files. Locked files are \
                                         scheduled for deletion at the next restart.",
                                    ))
                                    .clicked()
                                    {
                                        delete_selected =
                                            self.prot_selected.iter().cloned().collect();
                                    }
                                }
                            });
                            if self.prot_findings.is_empty() {
                                ui.label(
                                    egui::RichText::new(if self.prot_scanning {
                                        crate::i18n::tr(
                                            "Scanning... suspicious files will appear here as they \
                                             are found.",
                                        )
                                    } else {
                                        crate::i18n::tr(
                                            "No suspicious files detected yet. Run a Quick scan, or \
                                             choose a folder to analyse.",
                                        )
                                    })
                                    .small()
                                    .color(weak),
                                );
                            } else {
                                ui.separator();
                                egui::ScrollArea::vertical()
                                    .id_salt("protection_findings_list").animated(self.animations)
                                    .max_height(180.0)
                                    .auto_shrink([false, false])
                                    .show(ui, |ui| {
                                        for finding in &self.prot_findings {
                                            ui.horizontal(|ui| {
                                                let mut checked =
                                                    self.prot_selected.contains(&finding.path);
                                                if ui.checkbox(&mut checked, "").changed() {
                                                    if checked {
                                                        self.prot_selected
                                                            .insert(finding.path.clone());
                                                    } else {
                                                        self.prot_selected.remove(&finding.path);
                                                    }
                                                }
                                                ui.label(
                                                    egui::RichText::new(crate::i18n::tr(finding.severity.short()))
                                                        .strong()
                                                        .color(severity_color(
                                                            finding.severity,
                                                            dark,
                                                        )),
                                                );
                                                ui.add_sized(
                                                    [46.0, 18.0],
                                                    egui::Label::new(crate::i18n::trf(
                                                        "{} pts",
                                                        &[finding.score.to_string().as_str()],
                                                    )),
                                                );
                                                let name = finding
                                                    .path
                                                    .file_name()
                                                    .map(|name| name.to_string_lossy().to_string())
                                                    .unwrap_or_else(|| {
                                                        finding.path.display().to_string()
                                                    });
                                                let kind =
                                                    crate::i18n::tr_generated(&finding.kind);
                                                let reasons = finding
                                                    .reasons
                                                    .iter()
                                                    .map(|reason| {
                                                        crate::i18n::tr_generated(reason)
                                                    })
                                                    .collect::<Vec<_>>()
                                                    .join("\n- ");
                                                ui.add_sized(
                                                    [220.0, 18.0],
                                                    egui::Label::new(
                                                        egui::RichText::new(name).strong(),
                                                    )
                                                    .truncate(),
                                                )
                                                .on_hover_text(crate::i18n::trf(
                                                    "{}\n{} bytes · {}\nFingerprint: {}\n\nIndicators:\n- {}",
                                                    &[
                                                        &finding.path.display().to_string(),
                                                        &finding.size.to_string(),
                                                        &kind,
                                                        &finding.hash,
                                                        &reasons,
                                                    ],
                                                ));
                                                if animated_button(
                                                    ui,
                                                    true,
                                                    None,
                                                    egui::Button::new(crate::i18n::tr("Quarantine")).small(),
                                                )
                                                .on_hover_text(crate::i18n::tr("Move this file to quarantine."))
                                                .clicked()
                                                {
                                                    row_quarantine = Some(finding.path.clone());
                                                }
                                                if animated_button(
                                                    ui,
                                                    true,
                                                    None,
                                                    egui::Button::new(crate::i18n::tr("Delete")).small(),
                                                )
                                                .on_hover_text(crate::i18n::tr(
                                                    "Permanently delete this file (asks for \
                                                     confirmation).",
                                                ))
                                                .clicked()
                                                {
                                                    row_delete = Some(finding.path.clone());
                                                }
                                                if animated_button(
                                                    ui,
                                                    self.prot_inspecting.is_none(),
                                                    None,
                                                    egui::Button::new(crate::i18n::tr("Inspect...")).small(),
                                                )
                                                .on_hover_text(crate::i18n::tr(
                                                    "Explain this file in detail. PUSA asks \
                                                     for your permission before running the \
                                                     detailed inspection.",
                                                ))
                                                .clicked()
                                                {
                                                    row_inspect = Some(finding.path.clone());
                                                }
                                                if animated_button(
                                                    ui,
                                                    true,
                                                    None,
                                                    egui::Button::new(crate::i18n::tr("Folder")).small(),
                                                )
                                                .on_hover_text(crate::i18n::tr("Open the containing folder"))
                                                .clicked()
                                                {
                                                    row_open = Some(finding.path.clone());
                                                }
                                            });
                                            if let Some(first) = finding.reasons.first() {
                                                ui.add(
                                                    egui::Label::new(
                                                        egui::RichText::new(format!(
                                                            "     {}",
                                                            crate::i18n::tr_generated(first)
                                                        ))
                                                        .small()
                                                        .color(weak),
                                                    )
                                                    .truncate(),
                                                );
                                            }
                                        }
                                    });
                            }
                        });
                        self.hint_rects
                            .insert(HintKey::ProtectionFindings, findings_resp.response.rect);
                        ui.add_space(6.0);

                        // ---- Real-time alerts ----
                        let frame = self.section_frame();
                        let alerts_resp = frame.show(ui, |ui| {
                            ui.set_min_width(ui.available_width());
                            ui.horizontal(|ui| {
                                ui.label(
                                    egui::RichText::new(crate::i18n::trf(
                                        "Real-time alerts ({})",
                                        &[self.prot_alerts.len().to_string().as_str()],
                                    ))
                                    .strong()
                                    .color(heading),
                                );
                                if animated_button(
                                    ui,
                                    !self.prot_alerts.is_empty(),
                                    None,
                                    egui::Button::new(crate::i18n::tr("Clear alerts")).small(),
                                )
                                .clicked()
                                {
                                    clear_alerts = true;
                                }
                            });
                            if self.prot_alerts.is_empty() {
                                ui.label(
                                    egui::RichText::new(if self.prot_monitor_on {
                                        crate::i18n::tr(
                                            "Monitoring is active. No suspicious behaviour detected in \
                                             this session.",
                                        )
                                    } else {
                                        crate::i18n::tr(
                                            "Real-time protection is off. Turn it on to monitor \
                                             processes, injected modules and startup changes.",
                                        )
                                    })
                                    .small()
                                    .color(weak),
                                );
                            } else {
                                egui::ScrollArea::vertical()
                                    .id_salt("protection_alerts_list").animated(self.animations)
                                    .max_height(170.0)
                                    .auto_shrink([false, false])
                                    .show(ui, |ui| {
                                        for alert in self.prot_alerts.iter().rev().take(60) {
                                            ui.horizontal(|ui| {
                                                ui.label(
                                                    egui::RichText::new(crate::i18n::tr(alert.severity.short()))
                                                        .strong()
                                                        .color(severity_color(
                                                            alert.severity,
                                                            dark,
                                                        )),
                                                );
                                                ui.label(
                                                    egui::RichText::new(crate::i18n::tr(alert.kind.label()))
                                                        .small()
                                                        .color(weak),
                                                );
                                                ui.label(
                                                    egui::RichText::new(
                                                        crate::i18n::tr_generated(&alert.title),
                                                    )
                                                    .strong(),
                                                );
                                                if alert.blocked {
                                                    ui.label(
                                                        egui::RichText::new(crate::i18n::tr("BLOCKED"))
                                                            .small()
                                                            .strong()
                                                            .color(egui::Color32::from_rgb(
                                                                0, 150, 80,
                                                            )),
                                                    );
                                                }
                                            });
                                            ui.label(
                                                egui::RichText::new(crate::i18n::trf(
                                                    "{} · {}",
                                                    &[
                                                        &alert.when,
                                                        &crate::i18n::tr_generated(&alert.detail),
                                                    ],
                                                ))
                                                .small(),
                                            );
                                            if let Some(source) = &alert.source {
                                                ui.label(
                                                    egui::RichText::new(crate::i18n::trf(
                                                        "Source: {}",
                                                        &[&source.display().to_string()],
                                                    ))
                                                    .small()
                                                    .color(weak),
                                                );
                                            }
                                            if alert.blocked && !alert.blocked_note.is_empty() {
                                                ui.label(
                                                    egui::RichText::new(crate::i18n::trf(
                                                        "Action: {}",
                                                        &[&crate::i18n::tr_generated(
                                                            &alert.blocked_note
                                                        )],
                                                    ))
                                                    .small()
                                                    .color(egui::Color32::from_rgb(0, 150, 80)),
                                                );
                                            }
                                            ui.add_space(2.0);
                                        }
                                    });
                            }
                        });
                        self.hint_rects
                            .insert(HintKey::ProtectionAlerts, alerts_resp.response.rect);
                        ui.add_space(6.0);

                        // ---- Quarantine ----
                        let frame = self.section_frame();
                        let quarantine_resp = frame.show(ui, |ui| {
                            ui.set_min_width(ui.available_width());
                            ui.horizontal(|ui| {
                                ui.label(
                                    egui::RichText::new(crate::i18n::trf(
                                        "Quarantine ({})",
                                        &[self.prot_quarantine.len().to_string().as_str()],
                                    ))
                                    .strong()
                                    .color(heading),
                                );
                                ui.label(
                                    egui::RichText::new(crate::i18n::tr(
                                        "Quarantined files are stored with a .quarantine \
                                         extension and are never executed.",
                                    ))
                                    .small()
                                    .color(weak),
                                );
                            });
                            if self.prot_quarantine.is_empty() {
                                ui.label(
                                    egui::RichText::new(crate::i18n::tr("Quarantine is empty."))
                                        .small()
                                        .color(weak),
                                );
                            } else {
                                egui::ScrollArea::vertical()
                                    .id_salt("protection_quarantine_list").animated(self.animations)
                                    .max_height(140.0)
                                    .auto_shrink([false, false])
                                    .show(ui, |ui| {
                                        for entry in &self.prot_quarantine {
                                            ui.horizontal(|ui| {
                                                ui.label(
                                                    egui::RichText::new(crate::i18n::tr(entry.severity.short()))
                                                        .strong()
                                                        .color(severity_color(
                                                            entry.severity,
                                                            dark,
                                                        )),
                                                );
                                                ui.add_sized(
                                                    [200.0, 18.0],
                                                    egui::Label::new(
                                                        egui::RichText::new(&entry.name).strong(),
                                                    )
                                                    .truncate(),
                                                )
                                                .on_hover_text(crate::i18n::trf(
                                                    "Original path: {}\nQuarantined: {}\nFingerprint: {}\nIndicators:\n- {}",
                                                    &[
                                                        &entry.original,
                                                        &entry.quarantined_at,
                                                        &entry.hash,
                                                        &entry.reasons.join("\n- "),
                                                    ],
                                                ));
                                                ui.label(
                                                    egui::RichText::new(&entry.quarantined_at)
                                                        .small()
                                                        .color(weak),
                                                );
                                                if animated_button(
                                                    ui,
                                                    true,
                                                    None,
                                                    egui::Button::new(crate::i18n::tr("Restore")).small(),
                                                )
                                                .on_hover_text(
                                                    crate::i18n::tr("Put the file back at its original path"),
                                                )
                                                .clicked()
                                                {
                                                    restore_id = Some(entry.id.clone());
                                                }
                                                if animated_button(
                                                    ui,
                                                    true,
                                                    None,
                                                    egui::Button::new(crate::i18n::tr("Delete permanently")).small(),
                                                )
                                                .on_hover_text(crate::i18n::tr("Remove the stored copy forever"))
                                                .clicked()
                                                {
                                                    delete_q_id = Some(entry.id.clone());
                                                }
                                            });
                                        }
                                    });
                            }
                        });
                        self.hint_rects
                            .insert(HintKey::ProtectionQuarantine, quarantine_resp.response.rect);
                        ui.add_space(6.0);

                        // ---- Remediation guidance ----
                        let guidance = egui::CollapsingHeader::new(
                            egui::RichText::new(
                                crate::i18n::tr("Remediation guidance: what to do if something was found"),
                            )
                            .strong()
                            .color(heading),
                        )
                        .id_salt("protection_guidance")
                        .default_open(
                            !self.prot_findings.is_empty() || !self.prot_alerts.is_empty(),
                        )
                        .show(ui, |ui| {
                            for (index, line) in REMEDIATION_STEPS.iter().enumerate() {
                                ui.label(format!(
                                    "{}. {}",
                                    index + 1,
                                    crate::i18n::tr_template(line)
                                ));
                                ui.add_space(2.0);
                            }
                        });
                        self.hint_rects
                            .insert(HintKey::ProtectionGuidance, guidance.header_response.rect);
                        ui.add_space(6.0);

                        // Keep the highlighted Protection section in view while
                        // the guided tour walks through the tab.
                        if let Some(key) = hint_key {
                            if matches!(
                                key,
                                HintKey::ProtectionFindings
                                    | HintKey::ProtectionAlerts
                                    | HintKey::ProtectionQuarantine
                                    | HintKey::ProtectionGuidance
                            ) {
                                if let Some(rect) = self.hint_rects.get(&key).copied() {
                                    if !ui.clip_rect().contains(rect.center()) {
                                        ui.scroll_to_rect(rect, Some(egui::Align::Center));
                                        ui.ctx().request_repaint();
                                    }
                                }
                            }
                        }
                    });

                if select_all {
                    let paths: Vec<PathBuf> = self
                        .prot_findings
                        .iter()
                        .map(|finding| finding.path.clone())
                        .collect();
                    self.prot_selected.extend(paths);
                }
                if clear_sel {
                    self.prot_selected.clear();
                }
                if clear_alerts {
                    self.prot_alerts.clear();
                }
                if let Some(path) = row_open {
                    let folder = path.parent().unwrap_or(&path).to_path_buf();
                    if let Err(e) = shell_open::open_explorer(&folder) {
                        self.write_log_for(Feature::Protection, &crate::i18n::trf("ERROR: {}", &[&e.to_string()]));
                    }
                }
                if !quarantine_selected.is_empty() {
                    self.quarantine_paths(quarantine_selected);
                } else if let Some(path) = row_quarantine {
                    self.quarantine_paths(vec![path]);
                }
                if !delete_selected.is_empty() {
                    self.prot_delete_pending = delete_selected;
                    self.prot_delete_confirm = true;
                } else if let Some(path) = row_delete {
                    self.prot_delete_pending = vec![path];
                    self.prot_delete_confirm = true;
                }
                if !restore_id.is_none() {
                    if let Some(id) = restore_id {
                        self.restore_quarantine_entry(&id);
                    }
                }
                if let Some(id) = delete_q_id {
                    self.prot_quarantine_delete = Some(id);
                }
                if let Some(path) = row_inspect {
                    self.prot_inspect_request = Some(path);
                }
            });
    }

    /// Confirmation modals for permanent deletion of findings and quarantined
    /// copies.
    fn protection_confirm_windows(&mut self, ctx: &egui::Context) {
        if self.prot_delete_confirm {
            let pending = self.prot_delete_pending.clone();
            let mut close = false;
            let mut confirm = false;
            let modal =
                egui::Modal::new(egui::Id::unique("protection_delete_confirm")).show(ctx, |ui| {
                    ui.set_width(480.0);
                    ui.label(
                        egui::RichText::new(crate::i18n::tr("Delete selected files permanently?"))
                            .size(18.0)
                            .strong()
                            .color(theme::heading_color(self.theme)),
                    );
                    ui.add_space(6.0);
                    ui.label(crate::i18n::trf(
                        "This permanently removes {} file(s):",
                        &[pending.len().to_string().as_str()],
                    ));
                    for path in pending.iter().take(6) {
                        ui.label(
                            egui::RichText::new(path.display().to_string())
                                .small()
                                .monospace(),
                        );
                    }
                    if pending.len() > 6 {
                        ui.label(
                            egui::RichText::new(crate::i18n::trf(
                                "... and {} more",
                                &[(pending.len() - 6).to_string().as_str()],
                            ))
                            .small(),
                        );
                    }
                    ui.add_space(6.0);
                    ui.label(crate::i18n::tr(
                        "Permanent deletion cannot be undone. Use Quarantine instead if you are \
                         not sure. Files that are in use are scheduled for deletion at the next \
                         Windows restart.",
                    ));
                    ui.add_space(10.0);
                    ui.horizontal(|ui| {
                        if animated_button(
                            ui,
                            true,
                            None,
                            egui::Button::new(crate::i18n::tr("Cancel")),
                        )
                        .clicked()
                        {
                            close = true;
                        }
                        if primary_button(
                            ui,
                            !pending.is_empty(),
                            crate::i18n::tr("Delete permanently"),
                        )
                        .clicked()
                        {
                            confirm = true;
                        }
                    });
                });
            if modal.backdrop_response.clicked() {
                close = true;
            }
            if confirm {
                self.prot_delete_confirm = false;
                let pending = std::mem::take(&mut self.prot_delete_pending);
                self.delete_paths(pending);
            } else if close {
                self.prot_delete_confirm = false;
                self.prot_delete_pending.clear();
            }
        }
        if let Some(id) = self.prot_quarantine_delete.clone() {
            let entry = self
                .prot_quarantine
                .iter()
                .find(|entry| entry.id == id)
                .cloned();
            let mut close = false;
            let mut confirm = false;
            let modal = egui::Modal::new(egui::Id::unique("protection_quarantine_delete_confirm"))
                .show(ctx, |ui| {
                    ui.set_width(460.0);
                    ui.label(
                        egui::RichText::new(crate::i18n::tr(
                            "Delete quarantined copy permanently?",
                        ))
                        .size(18.0)
                        .strong()
                        .color(theme::heading_color(self.theme)),
                    );
                    ui.add_space(6.0);
                    if let Some(entry) = &entry {
                        ui.label(crate::i18n::trf(
                            "{} (original path: {})",
                            &[&entry.name, &entry.original],
                        ));
                    }
                    ui.label(crate::i18n::tr(
                        "This cannot be undone. The file will not be restored.",
                    ));
                    ui.add_space(10.0);
                    ui.horizontal(|ui| {
                        if animated_button(
                            ui,
                            true,
                            None,
                            egui::Button::new(crate::i18n::tr("Cancel")),
                        )
                        .clicked()
                        {
                            close = true;
                        }
                        if primary_button(ui, true, crate::i18n::tr("Delete permanently")).clicked()
                        {
                            confirm = true;
                        }
                    });
                });
            if modal.backdrop_response.clicked() {
                close = true;
            }
            if confirm {
                self.prot_quarantine_delete = None;
                self.delete_quarantine_entry(&id);
            } else if close {
                self.prot_quarantine_delete = None;
            }
        }
    }

    /// Consent prompt and report viewer for the manual, on-demand inspection
    /// of a finding. The detailed analysis only starts after the user clicks
    /// "Allow inspection".
    fn protection_inspect_windows(&mut self, ctx: &egui::Context) {
        if let Some(path) = self.prot_inspect_request.clone() {
            let mut close = false;
            let mut allow = false;
            let modal =
                egui::Modal::new(egui::Id::unique("protection_inspect_consent")).show(ctx, |ui| {
                    ui.set_width(540.0);
                    ui.label(
                        egui::RichText::new(crate::i18n::tr("Inspect this file in detail?"))
                            .size(18.0)
                            .strong()
                            .color(theme::heading_color(self.theme)),
                    );
                    ui.add_space(6.0);
                    ui.label(crate::i18n::tr(
                        "PUSA will read this file locally and build a report with:",
                    ));
                    for line in [
                        crate::i18n::tr("File metadata, attributes and SHA-256/FNV fingerprints"),
                        crate::i18n::tr(
                            "Version information and local Authenticode signature status",
                        ),
                        crate::i18n::tr(
                            "PE sections, imports and embedded command strings (for executables)",
                        ),
                        crate::i18n::tr(
                            "Script lines that match the offline heuristics (for scripts)",
                        ),
                        crate::i18n::tr(
                            "The indicators behind the current finding and what they mean",
                        ),
                    ] {
                        ui.label(format!("  - {}", line));
                    }
                    ui.add_space(4.0);
                    ui.label(
                        egui::RichText::new(path.display().to_string())
                            .small()
                            .monospace(),
                    );
                    ui.add_space(4.0);
                    ui.label(crate::i18n::tr(
                        "Inspection runs only because you allow it. It does not execute or \
                         modify the file and does not send any data anywhere.",
                    ));
                    ui.add_space(10.0);
                    ui.horizontal(|ui| {
                        if animated_button(
                            ui,
                            true,
                            None,
                            egui::Button::new(crate::i18n::tr("Cancel")),
                        )
                        .clicked()
                        {
                            close = true;
                        }
                        if primary_button(ui, true, crate::i18n::tr("Allow inspection")).clicked() {
                            allow = true;
                        }
                    });
                });
            if modal.backdrop_response.clicked() {
                close = true;
            }
            if allow {
                self.prot_inspect_request = None;
                if self.prot_inspecting.is_none() {
                    self.prot_inspecting = Some(path.clone());
                    self.prot_status = crate::i18n::trf(
                        "Inspecting {}...",
                        &[&path
                            .file_name()
                            .map(|name| name.to_string_lossy().to_string())
                            .unwrap_or_else(|| path.display().to_string())],
                    );
                    self.write_log_for(
                        Feature::Protection,
                        &crate::i18n::trf(
                            "User allowed detailed inspection: {}",
                            &[&path.display().to_string()],
                        ),
                    );
                    let tx = self.tx.clone();
                    std::thread::spawn(move || {
                        let result = protection::inspect_file(&path);
                        let _ = tx.send(Msg::ProtectionInspectDone { path, result });
                    });
                }
            } else if close {
                self.prot_inspect_request = None;
            }
        }

        if let Some(report) = self.prot_inspect_report.clone() {
            let mut close = false;
            let theme_id = self.theme;
            let modal =
                egui::Modal::new(egui::Id::unique("protection_inspect_report")).show(ctx, |ui| {
                    ui.set_width(760.0);
                    ui.label(
                        egui::RichText::new(crate::i18n::tr("Inspection report"))
                            .size(18.0)
                            .strong()
                            .color(theme::heading_color(theme_id)),
                    );
                    ui.label(egui::RichText::new(&report.name).strong());
                    ui.add_space(4.0);
                    ui.label(
                        egui::RichText::new(crate::i18n::tr_generated(&report.summary)).strong(),
                    );
                    ui.separator();
                    egui::ScrollArea::vertical()
                        .id_salt("protection_inspect_body")
                        .animated(self.animations)
                        .max_height(460.0)
                        .auto_shrink([false, false])
                        .show(ui, |ui| {
                            ui.label(egui::RichText::new(crate::i18n::tr("File")).strong());
                            ui.label(
                                egui::RichText::new(report.path.display().to_string())
                                    .small()
                                    .monospace(),
                            );
                            ui.label(crate::i18n::trf(
                                "Type: {}   Size: {} ({} bytes)",
                                &[
                                    &crate::i18n::tr_generated(&report.kind),
                                    &core::human_size(report.size),
                                    &report.size.to_string(),
                                ],
                            ));
                            ui.label(crate::i18n::trf(
                                "Created: {}   Modified: {}",
                                &[&report.created, &report.modified],
                            ));
                            let attributes = if report.attributes.is_empty() {
                                crate::i18n::tr("None").to_string()
                            } else {
                                report
                                    .attributes
                                    .iter()
                                    .map(|attribute| crate::i18n::tr_generated(attribute))
                                    .collect::<Vec<_>>()
                                    .join(", ")
                            };
                            ui.label(crate::i18n::trf("Attributes: {}", &[&attributes]));
                            ui.add_space(6.0);

                            ui.label(
                                egui::RichText::new(crate::i18n::tr("Version and signature"))
                                    .strong(),
                            );
                            let has_version = !report.description.is_empty()
                                || !report.product.is_empty()
                                || !report.company.is_empty()
                                || !report.version.is_empty();
                            if has_version {
                                if !report.description.is_empty() {
                                    ui.label(crate::i18n::trf(
                                        "Description: {}",
                                        &[&report.description],
                                    ));
                                }
                                if !report.product.is_empty() {
                                    ui.label(crate::i18n::trf("Product: {}", &[&report.product]));
                                }
                                if !report.company.is_empty() {
                                    ui.label(crate::i18n::trf("Company: {}", &[&report.company]));
                                }
                                if !report.version.is_empty() {
                                    ui.label(crate::i18n::trf("Version: {}", &[&report.version]));
                                }
                            } else {
                                ui.label(
                                    egui::RichText::new(crate::i18n::tr(
                                        "No version resource in this file.",
                                    ))
                                    .small(),
                                );
                            }
                            ui.label(crate::i18n::trf(
                                "Signature: {}",
                                &[&crate::i18n::tr_generated(&report.signature)],
                            ));
                            ui.label(crate::i18n::trf(
                                "Windows-owned location: {}",
                                &[if report.windows_owned {
                                    crate::i18n::tr("Yes")
                                } else {
                                    crate::i18n::tr("No")
                                }],
                            ));
                            ui.add_space(6.0);

                            ui.label(egui::RichText::new(crate::i18n::tr("Hashes")).strong());
                            ui.label(
                                egui::RichText::new(format!("SHA-256: {}", report.sha256))
                                    .small()
                                    .monospace(),
                            );
                            ui.label(
                                egui::RichText::new(format!("FNV-1a 128: {}", report.fnv))
                                    .small()
                                    .monospace(),
                            );
                            ui.add_space(6.0);

                            ui.label(egui::RichText::new(crate::i18n::tr("Indicators")).strong());
                            for reason in &report.indicators {
                                ui.label(format!("  - {}", crate::i18n::tr_generated(reason)));
                            }
                            ui.add_space(6.0);

                            if !report.structure.is_empty() {
                                ui.label(
                                    egui::RichText::new(crate::i18n::tr("Structure")).strong(),
                                );
                                for line in &report.structure {
                                    ui.label(format!("  - {}", crate::i18n::tr_generated(line)));
                                }
                                ui.add_space(6.0);
                            }
                            if !report.sections.is_empty() {
                                ui.label(
                                    egui::RichText::new(crate::i18n::tr("PE sections")).strong(),
                                );
                                for section in &report.sections {
                                    let mut flags = Vec::new();
                                    if section.executable {
                                        flags.push(crate::i18n::tr("execute"));
                                    }
                                    if section.readable {
                                        flags.push(crate::i18n::tr("read"));
                                    }
                                    if section.writable {
                                        flags.push(crate::i18n::tr("write"));
                                    }
                                    let flag_text = if flags.is_empty() {
                                        crate::i18n::tr("no access flags").to_string()
                                    } else {
                                        flags.join("+")
                                    };
                                    ui.label(
                                        egui::RichText::new(crate::i18n::trf(
                                            "  {}  raw {} bytes  entropy {}  [{}]",
                                            &[
                                                section.name.as_str(),
                                                &section.raw_size.to_string(),
                                                &format!("{:.2}", section.entropy),
                                                flag_text.as_str(),
                                            ],
                                        ))
                                        .small()
                                        .monospace(),
                                    );
                                }
                                ui.add_space(6.0);
                            }
                            if !report.import_dlls.is_empty() {
                                ui.label(
                                    egui::RichText::new(crate::i18n::tr("Imported DLLs")).strong(),
                                );
                                ui.label(
                                    egui::RichText::new(report.import_dlls.join(", "))
                                        .small()
                                        .monospace(),
                                );
                                ui.add_space(4.0);
                            }
                            if !report.imports.is_empty() {
                                ui.label(
                                    egui::RichText::new(crate::i18n::trf(
                                        "Imported functions ({})",
                                        &[report.imports.len().to_string().as_str()],
                                    ))
                                    .strong(),
                                );
                                let preview = report
                                    .imports
                                    .iter()
                                    .take(80)
                                    .cloned()
                                    .collect::<Vec<_>>()
                                    .join(", ");
                                ui.label(egui::RichText::new(preview).small().monospace());
                                if report.imports.len() > 80 {
                                    ui.label(
                                        egui::RichText::new(crate::i18n::trf(
                                            "... and {} more",
                                            &[(report.imports.len() - 80).to_string().as_str()],
                                        ))
                                        .small(),
                                    );
                                }
                                ui.add_space(6.0);
                            }
                            if !report.suspicious_strings.is_empty() {
                                ui.label(
                                    egui::RichText::new(crate::i18n::tr(
                                        "Interesting embedded strings",
                                    ))
                                    .strong(),
                                );
                                for text in &report.suspicious_strings {
                                    ui.label(
                                        egui::RichText::new(format!("  {}", text))
                                            .small()
                                            .monospace(),
                                    );
                                }
                                ui.add_space(6.0);
                            }
                            ui.label(
                                egui::RichText::new(crate::i18n::tr(
                                    "Inspection only reads the file. PUSA did not execute or \
                                     modify it.",
                                ))
                                .small()
                                .color(ui.visuals().weak_text_color()),
                            );
                        });
                    ui.add_space(8.0);
                    ui.horizontal(|ui| {
                        if primary_button(ui, true, crate::i18n::tr("Close")).clicked() {
                            close = true;
                        }
                    });
                });
            if modal.backdrop_response.clicked() {
                close = true;
            }
            if close {
                self.prot_inspect_report = None;
            }
        }
    }

    /// Startup prompt shown when the automatic update check finds a newer
    /// release: asks the user whether to update now.
    fn update_prompt_window(&mut self, ctx: &egui::Context) {
        if !self.update_prompt_open {
            return;
        }
        let UpdateState::Available(release) = &self.update_state else {
            self.update_prompt_open = false;
            return;
        };
        let version = release.version.clone();
        let html_url = release.html_url.clone();
        let can_install = release.setup_url.is_some();
        let mut update_now = false;
        let mut later = false;
        let mut notes = false;
        let modal = egui::Modal::new(egui::Id::unique("update_prompt")).show(ctx, |ui| {
            ui.set_width(440.0);
            ui.label(
                egui::RichText::new(crate::i18n::tr("Update available"))
                    .size(18.0)
                    .strong()
                    .color(theme::heading_color(self.theme)),
            );
            ui.add_space(6.0);
            ui.label(crate::i18n::trf(
                "PUSA {} is available. You have v{}.",
                &[&version, env!("CARGO_PKG_VERSION")],
            ));
            ui.label(crate::i18n::tr(
                "Do you want to download and install the update now? PUSA installs over this \
                 copy; your settings, quarantine and backups are kept.",
            ));
            ui.add_space(10.0);
            ui.horizontal(|ui| {
                if can_install {
                    if primary_button(ui, true, crate::i18n::tr("Update now")).clicked() {
                        update_now = true;
                    }
                } else if primary_button(ui, true, crate::i18n::tr("Open release page")).clicked() {
                    notes = true;
                }
                if animated_button(ui, true, None, egui::Button::new(crate::i18n::tr("Later")))
                    .clicked()
                {
                    later = true;
                }
                if can_install
                    && animated_button(
                        ui,
                        true,
                        None,
                        egui::Button::new(crate::i18n::tr("Release notes")),
                    )
                    .clicked()
                {
                    notes = true;
                }
            });
        });
        if modal.backdrop_response.clicked() {
            later = true;
        }
        if update_now {
            self.update_prompt_open = false;
            self.start_update_download();
        } else if later {
            self.update_prompt_open = false;
        } else if notes {
            if let Err(e) = shell_open::open_url(&html_url) {
                error_dialog(crate::i18n::tr("Cannot open the release page"), &e);
            }
        }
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
                self.headline(ui, crate::i18n::tr("Unpack a PickMeApp setup"));
                ui.label(crate::i18n::tr(
                    "Step 1: choose the PickMeApp-packed setup, then rebuild its payload as a \
             standalone installer.",
                ));
                ui.add_space(8.0);
                self.section_frame().show(ui, |ui| {
                    ui.label(egui::RichText::new(crate::i18n::tr("Setup source")).strong());
                    ui.horizontal(|ui| {
                        if animated_button(
                            ui,
                            true,
                            None,
                            egui::Button::new(crate::i18n::tr("Choose a PickMeApp setup file...")),
                        )
                        .clicked()
                        {
                            let mut dialog = rfd::FileDialog::new()
                                .set_title(crate::i18n::tr("Pick the PickMeApp-packed setup file"))
                                .add_filter(crate::i18n::tr("PickMeApp setup"), &["exe"])
                                .add_filter(crate::i18n::tr("Executable"), &["exe"])
                                .add_filter(crate::i18n::tr("All files"), &["*"]);
                            if let Some(dir) = self.picker_dir() {
                                dialog = dialog.set_directory(dir);
                            }
                            if let Some(path) = dialog.pick_file() {
                                self.remember_dir(&path);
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
                        ui.label(crate::i18n::tr("App name:"));
                        ui.add(egui::TextEdit::singleline(&mut self.t1_app).desired_width(200.0));
                        ui.add_space(12.0);
                        ui.label(crate::i18n::tr("Install scope:"));
                        ui.radio_value(
                            &mut self.t1_scope,
                            "user".to_string(),
                            crate::i18n::tr("Per-user (no admin)"),
                        );
                        ui.radio_value(
                            &mut self.t1_scope,
                            "admin".to_string(),
                            crate::i18n::tr("All users (admin)"),
                        );
                    });
                    ui.separator();
                    ui.label(egui::RichText::new(crate::i18n::tr("Output")).strong());
                    ui.horizontal(|ui| {
                        ui.label(crate::i18n::tr("Output setup file:"));
                        ui.add(egui::TextEdit::singleline(&mut self.t1_out).desired_width(420.0));
                        if animated_button(
                            ui,
                            true,
                            None,
                            egui::Button::new(crate::i18n::tr("Browse...")),
                        )
                        .clicked()
                        {
                            let mut dialog = rfd::FileDialog::new();
                            if let Some(dir) = self.picker_dir() {
                                dialog = dialog.set_directory(dir);
                            }
                            if let Some(dir) = dialog.pick_folder() {
                                self.remember_dir(&dir);
                                self.t1_out = dir.to_string_lossy().to_string();
                            }
                        }
                    });
                });
            });
    }

    fn tab2(&mut self, ui: &mut egui::Ui) {
        let now = ui.input(|i| i.time);
        egui::Frame::NONE
            .inner_margin(egui::Margin {
                left: 22,
                right: 22,
                top: 0,
                bottom: 0,
            })
            .show(ui, |ui| {
                self.headline(ui, crate::i18n::tr("Capture & back up applications"));
                ui.label(crate::i18n::tr(
                    "Build a standalone setup for one installed application, or package \
                     applications into a single .psbu backup file.",
                ));
                ui.add_space(4.0);
                let was_backup = self.t2_backup;
                ui.horizontal(|ui| {
                    if animated_button(
                        ui,
                        true,
                        Some(!self.t2_backup),
                        egui::Button::selectable(
                            !self.t2_backup,
                            egui::RichText::new(crate::i18n::tr("  Capture an installed app  "))
                                .strong(),
                        ),
                    )
                    .clicked()
                    {
                        if self.t2_backup {
                            self.t2_backup = false;
                            self.clear_log_panel();
                        }
                    }
                    if animated_button(
                        ui,
                        true,
                        Some(self.t2_backup),
                        egui::Button::selectable(
                            self.t2_backup,
                            egui::RichText::new(crate::i18n::tr("  Back up apps to one file  "))
                                .strong(),
                        ),
                    )
                    .clicked()
                    {
                        if !self.t2_backup {
                            self.t2_backup = true;
                            self.clear_log_panel();
                        }
                    }
                });
                if self.t2_backup != was_backup {
                    self.capture_subtab_anim.trigger(
                        self.animations,
                        now,
                        if self.t2_backup { 1.0 } else { -1.0 },
                    );
                }
                ui.separator();
                let (subtab_opacity, subtab_offset) =
                    self.capture_subtab_anim
                        .sample(ui.ctx(), self.animations, now);
                ui.scope(|ui| {
                    ui.set_opacity(subtab_opacity);
                    ui.with_visual_transform(
                        egui::emath::TSTransform::from_translation(subtab_offset),
                        |ui| {
                            if self.t2_backup {
                                self.backup_view(ui);
                            } else {
                                self.capture_view(ui);
                            }
                        },
                    );
                });
            });
    }

    fn capture_view(&mut self, ui: &mut egui::Ui) {
        let now = ui.input(|i| i.time);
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
                        ui.label(crate::i18n::tr("Search:"));
                        ui.add(
                            egui::TextEdit::singleline(&mut self.search)
                                .desired_width(300.0)
                                .hint_text(crate::i18n::tr("name or publisher")),
                        );
                        if animated_button(
                            ui,
                            true,
                            None,
                            egui::Button::new(crate::i18n::tr("Refresh app list")),
                        )
                        .clicked()
                        {
                            let now = ui.input(|i| i.time);
                            self.refresh_apps(now);
                        }
                        if self.last_search != self.search {
                            self.rebuild_filter();
                        }
                    });
                    ui.horizontal(|ui| {
                        ui.label(crate::i18n::tr("Show:"));
                        let before = self.show_all_apps;
                        ui.radio_value(
                            &mut self.show_all_apps,
                            false,
                            crate::i18n::tr("Installed applications"),
                        );
                        ui.radio_value(
                            &mut self.show_all_apps,
                            true,
                            crate::i18n::tr("All applications"),
                        )
                        .on_hover_text(crate::i18n::tr(
                            "Also shows runtimes, SDKs and other system components.",
                        ));
                        if self.show_all_apps != before {
                            self.rebuild_filter();
                            if self.show_all_apps {
                                self.write_log(&crate::i18n::trf(
                                    "Showing all applications ({} total).",
                                    &[&self.apps.len().to_string()],
                                ));
                            } else {
                                self.write_log(&crate::i18n::trf(
                                    "Showing {} installed application(s) ({} total).",
                                    &[
                                        &self.filtered.len().to_string(),
                                        &self.apps.len().to_string(),
                                    ],
                                ));
                            }
                            self.capture_filter_anim.trigger(
                                self.animations,
                                now,
                                if self.show_all_apps { 1.0 } else { -1.0 },
                            );
                        }
                    });
                });
                ui.add_space(4.0);

                let (filter_opacity, filter_offset) =
                    self.capture_filter_anim
                        .sample(ui.ctx(), self.animations, now);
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
                        ui.scope(|ui| {
                            ui.set_opacity(filter_opacity);
                            ui.with_visual_transform(
                                egui::emath::TSTransform::from_translation(filter_offset),
                                |ui| {
                                    ui.label(
                                        egui::RichText::new(crate::i18n::tr("Installed applications"))
                                            .strong(),
                                    );
                                    ui.separator();
                                    let row_h = LIST_ROW_HEIGHT;
                                    let now = ui.input(|i| i.time);
                                    let total = self.filtered.len();
                                    if self.apps_loading {
                                        ui.label(crate::i18n::tr(
                                            "Scanning installed applications...",
                                        ));
                                    } else if total == 0 {
                                        ui.label(crate::i18n::tr(
                                            "No applications match the filter.",
                                        ));
                                    }
                                    // The refresh animation needs every row's own height, so
                                    // it draws all rows itself. Idle lists are virtualised:
                                    // only the visible rows (and their icons) are built.
                                    let scroll = egui::ScrollArea::vertical()
                                        .id_salt("app_list")
                                        .animated(self.animations)
                                        .auto_shrink([false, false])
                                        .max_height(ui.available_height());
                                    if self.list_anim_start.is_some() {
                                        scroll.show(ui, |ui| {
                                            ui.spacing_mut().item_spacing.y = 0.0;
                                            for row in 0..total {
                                                self.app_row(ui, row, total, now);
                                            }
                                        });
                                    } else {
                                        ui.spacing_mut().item_spacing.y = 0.0;
                                        scroll.show_rows(ui, row_h, total, |ui, range| {
                                            for row in range {
                                                self.app_row(ui, row, total, now);
                                            }
                                        });
                                    }
                                },
                            );
                        });
                    });

                // Right: selected app and capture options.
                ui.allocate_ui_with_layout(
                    egui::vec2(ui.available_width(), available),
                    egui::Layout::top_down(egui::Align::Min),
                    |ui| {
                        egui::ScrollArea::vertical()
                            .id_salt("capture_details_scroll").animated(self.animations)
                            .auto_shrink([false, false])
                            .show(ui, |ui| {
                                self.section_frame().show(ui, |ui| {
                                    ui.label(
                                        egui::RichText::new(crate::i18n::tr(
                                            "Selected application",
                                        ))
                                        .strong(),
                                    );
                                    match self.selected {
                                        Some(idx) => {
                                            let a = &self.apps[idx];
                                            let mut title = a.name.clone();
                                            if !a.version.is_empty() {
                                                title.push_str(&format!("  (v{})", a.version));
                                            }
                                            ui.label(egui::RichText::new(title).strong());
                                            if a.is_store {
                                                let product_id = if a.store_product_id.is_empty() {
                                                    crate::i18n::tr("resolved when capturing")
                                                } else {
                                                    a.store_product_id.as_str()
                                                };
                                                ui.label(
                                                    egui::RichText::new(crate::i18n::trf(
                                                        "Publisher: {}\nPackage: {}\nProduct ID: {}",
                                                        &[
                                                            if a.publisher.is_empty() {
                                                                "-"
                                                            } else {
                                                                a.publisher.as_str()
                                                            },
                                                            if a.package_family_name.is_empty() {
                                                                "-"
                                                            } else {
                                                                a.package_family_name.as_str()
                                                            },
                                                            product_id,
                                                        ],
                                                    ))
                                                    .color(ui.visuals().weak_text_color()),
                                                );
                                                ui.label(
                                                    egui::RichText::new(crate::i18n::tr(
                                                        "Microsoft Store app: the setup installs it from Microsoft Store and restores the captured user data and registry settings.",
                                                    ))
                                                    .color(ui.visuals().weak_text_color()),
                                                );
                                            } else {
                                                ui.label(
                                                    egui::RichText::new(crate::i18n::trf(
                                                        "Publisher: {}\nLocation: {}",
                                                        &[
                                                            if a.publisher.is_empty() {
                                                                "-"
                                                            } else {
                                                                a.publisher.as_str()
                                                            },
                                                            if a.install_location.is_empty() {
                                                                "-"
                                                            } else {
                                                                a.install_location.as_str()
                                                            },
                                                        ],
                                                    ))
                                                    .color(ui.visuals().weak_text_color()),
                                                );
                                            }
                                        }
                                        None => {
                                            ui.label(crate::i18n::tr("(none)"));
                                        }
                                    }
                                    ui.separator();
                                    let store_selected = self
                                        .selected
                                        .map(|idx| self.apps[idx].is_store)
                                        .unwrap_or(false);

                                    if !store_selected {
                                        ui.horizontal(|ui| {
                                            ui.label(crate::i18n::tr("App folder (auto):"));
                                            let field_w = (ui.available_width() - 92.0).max(120.0);
                                            ui.add(
                                                egui::TextEdit::singleline(&mut self.t2_folder)
                                                    .desired_width(field_w),
                                            );
                                            if animated_button(
                                                ui,
                                                true,
                                                None,
                                                egui::Button::new(crate::i18n::tr("Browse...")),
                                            )
                                            .clicked()
                                            {
                                                let mut dialog = rfd::FileDialog::new();
                                                if let Some(dir) = self.picker_dir() {
                                                    dialog = dialog.set_directory(dir);
                                                }
                                                if let Some(dir) = dialog.pick_folder() {
                                                    self.remember_dir(&dir);
                                                    self.t2_folder =
                                                        dir.to_string_lossy().to_string();
                                                }
                                            }
                                        });
                                        ui.add_space(4.0);
                                    }

                                    self.section_frame().show(ui, |ui| {
                                        ui.label(
                                            egui::RichText::new(crate::i18n::tr("Capture options"))
                                                .strong(),
                                        );
                                        if store_selected {
                                            ui.checkbox(
                                                &mut self.cap_appdata,
                                                crate::i18n::tr("Also capture AppData (settings)"),
                                            );
                                            ui.label(
                                                egui::RichText::new(crate::i18n::tr(
                                                    "Captures the package data under %LOCALAPPDATA%\\Packages; caches and temporary files are skipped.",
                                                ))
                                                .color(ui.visuals().weak_text_color()),
                                            );
                                            ui.checkbox(
                                                &mut self.cap_reg,
                                                crate::i18n::tr(
                                                    "Auto-detect & capture registry keys",
                                                ),
                                            );
                                        } else {
                                            ui.checkbox(
                                                &mut self.cap_appdata,
                                                crate::i18n::tr("Also capture AppData (settings)"),
                                            );
                                            ui.checkbox(
                                                &mut self.cap_reg,
                                                crate::i18n::tr(
                                                    "Auto-detect & capture registry keys",
                                                ),
                                            );
                                            ui.checkbox(
                                                &mut self.cap_shortcuts,
                                                crate::i18n::tr(
                                                    "Create Desktop & Start-Menu shortcut to main app",
                                                ),
                                            );
                                            ui.checkbox(
                                                &mut self.cap_tasks,
                                                crate::i18n::tr(
                                                    "Include related Task Scheduler tasks",
                                                ),
                                            )
                                            .on_hover_text(crate::i18n::tr(
                                                "Off by default. PUSA asks before including a task it \
                                                 cannot confidently link to the app.",
                                            ));
                                        }
                                        ui.separator();
                                        ui.label(crate::i18n::tr(
                                            "Extra registry keys (one per line, e.g. \
                                             HKCU\\Software\\X):",
                                        ));
                                        ui.add(
                                            egui::TextEdit::multiline(&mut self.extra_keys)
                                                .desired_rows(2)
                                                .desired_width(ui.available_width())
                                                .code_editor(),
                                        );
                                    });
                                    ui.add_space(4.0);
                                    ui.separator();
                                    ui.label(
                                        egui::RichText::new(crate::i18n::tr("Output")).strong(),
                                    );
                                    ui.horizontal(|ui| {
                                        ui.label(crate::i18n::tr("App display name:"));
                                        ui.add(
                                            egui::TextEdit::singleline(&mut self.t2_app)
                                                .desired_width(180.0),
                                        );
                                    });
                                    if store_selected {
                                        ui.label(crate::i18n::tr(
                                            "Per-user (Microsoft Store packages are installed for the current user)",
                                        ));
                                    } else {
                                        ui.horizontal(|ui| {
                                            ui.radio_value(
                                                &mut self.t2_scope,
                                                "user".to_string(),
                                                crate::i18n::tr("Per-user"),
                                            );
                                            ui.radio_value(
                                                &mut self.t2_scope,
                                                "admin".to_string(),
                                                crate::i18n::tr("All users"),
                                            );
                                        });
                                    }
                                    ui.horizontal(|ui| {
                                        ui.label(crate::i18n::tr("Output setup file:"));
                                        let field_w = (ui.available_width() - 92.0).max(120.0);
                                        let out_response = ui.add(
                                            egui::TextEdit::singleline(&mut self.t2_out)
                                                .desired_width(field_w),
                                        );
                                        if out_response.changed() {
                                            self.t2_out_manual = true;
                                        }
                                        if animated_button(
                                            ui,
                                            true,
                                            None,
                                            egui::Button::new(crate::i18n::tr("Browse...")),
                                        )
                                        .clicked()
                                        {
                                            let mut dialog = rfd::FileDialog::new();
                                            if let Some(dir) = self.picker_dir() {
                                                dialog = dialog.set_directory(dir);
                                            }
                                            if let Some(dir) = dialog.pick_folder() {
                                                self.remember_dir(&dir);
                                                self.t2_out = dir.to_string_lossy().to_string();
                                                self.t2_out_manual = true;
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

    /// Same filter as [`Self::backup_candidates`] without the allocation, for
    /// the label that is rebuilt every frame.
    fn backup_candidate_count(&self) -> usize {
        self.apps
            .iter()
            .filter(|a| !a.system_component && !is_system_dependency(a))
            .count()
    }

    fn backup_view(&mut self, ui: &mut egui::Ui) {
        let now = ui.input(|i| i.time);
        // Height the tab can show without scrolling. The applications list
        // grows into every free point of it instead of stopping at a fixed
        // height; in a short window the outer scroll area takes over so the
        // options on the right stay reachable.
        let viewport_h = ui.available_height();
        egui::ScrollArea::vertical()
            .id_salt("backup_scroll")
            .animated(self.animations)
            .auto_shrink([false, false])
            .show(ui, |ui| {
                let content_top = ui.cursor().min.y;
                self.headline(ui, crate::i18n::tr("Back up installed applications"));
                ui.label(crate::i18n::tr(
                    "Package installed applications into one .psbu file, then restore them on \
                     another PC without an internet connection.",
                ));
                ui.add_space(6.0);

                let candidates = self.backup_candidates();
                let before_all = self.b3_all;
                ui.horizontal(|ui| {
                    ui.radio_value(
                        &mut self.b3_all,
                        true,
                        crate::i18n::tr("All installed applications"),
                    );
                    ui.radio_value(
                        &mut self.b3_all,
                        false,
                        crate::i18n::tr("Selected applications"),
                    );
                });
                if self.b3_all != before_all {
                    self.backup_scope_anim.trigger(
                        self.animations,
                        now,
                        if self.b3_all { -1.0 } else { 1.0 },
                    );
                }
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
                let used_h = ui.cursor().min.y - content_top;
                let list_area_h = (viewport_h - used_h - 6.0).max(200.0);
                let options_w = 300.0_f32.min((full_w * 0.42).max(220.0));
                // Leave room for the two gaps and the separator between the
                // list and the options column.
                let list_w = (full_w - options_w - 44.0).max(160.0);
                let (scope_opacity, scope_offset) =
                    self.backup_scope_anim
                        .sample(ui.ctx(), self.animations, now);
                ui.scope(|ui| {
                    ui.set_opacity(scope_opacity);
                    ui.with_visual_transform(
                        egui::emath::TSTransform::from_translation(scope_offset),
                        |ui| {
                            ui.horizontal_top(|ui| {
                                ui.allocate_ui_with_layout(
                                    egui::vec2(list_w, list_area_h),
                                    egui::Layout::top_down(egui::Align::Min),
                                    |ui| {
                                        ui.set_min_width(list_w);
                                        ui.set_min_height(list_area_h);
                                        ui.set_max_height(list_area_h);
                                        self.section_frame().show(ui, |ui| {
                                            ui.label(
                                                egui::RichText::new(crate::i18n::tr(
                                                    "Applications",
                                                ))
                                                .strong(),
                                            );
                                            if !self.b3_all {
                                                ui.horizontal(|ui| {
                                                    ui.label(crate::i18n::tr("Search:"));
                                                    ui.add(
                                                        egui::TextEdit::singleline(
                                                            &mut self.b3_search,
                                                        )
                                                        .desired_width(180.0)
                                                        .hint_text(crate::i18n::tr(
                                                            "name or publisher",
                                                        )),
                                                    );
                                                    if animated_button(
                                                        ui,
                                                        true,
                                                        None,
                                                        egui::Button::new(crate::i18n::tr(
                                                            "Select all",
                                                        )),
                                                    )
                                                    .clicked()
                                                    {
                                                        self.b3_selected =
                                                            candidates.iter().copied().collect();
                                                    }
                                                    if animated_button(
                                                        ui,
                                                        true,
                                                        None,
                                                        egui::Button::new(crate::i18n::tr(
                                                            "Select none",
                                                        )),
                                                    )
                                                    .clicked()
                                                    {
                                                        self.b3_selected.clear();
                                                    }
                                                    ui.label(crate::i18n::trf(
                                                        "{} selected",
                                                        &[&self.b3_selected.len().to_string()],
                                                    ));
                                                });
                                            } else {
                                                ui.label(
                                        egui::RichText::new(crate::i18n::trf(
                                            "All {} installed applications will be included.",
                                            &[&candidates.len().to_string()],
                                        ))
                                        .color(ui.visuals().weak_text_color()),
                                    );
                                            }
                                            ui.separator();
                                            let list_h = ui.available_height().max(40.0);
                                            egui::ScrollArea::vertical()
                                                .id_salt("backup_app_list")
                                                .animated(self.animations)
                                                .max_height(list_h)
                                                .auto_shrink([false, false])
                                                .show_rows(ui, 22.0, rows.len(), |ui, range| {
                                                    if rows.is_empty() {
                                                        ui.label(crate::i18n::tr(
                                                            "No applications match the search.",
                                                        ));
                                                        return;
                                                    }
                                                    ui.spacing_mut().item_spacing.y = 0.0;
                                                    for i in range {
                                                        let (idx, label, publisher) = &rows[i];
                                                        let key = app_icon_key(&self.apps[*idx]);
                                                        if !self.icons.contains_key(&key)
                                                            && !self.icon_pending.contains(&key)
                                                        {
                                                            let app = self.apps[*idx].clone();
                                                            self.ensure_icon(&key, &app);
                                                        }
                                                        ui.allocate_ui_with_layout(
                                                            egui::vec2(ui.available_width(), 22.0),
                                                            egui::Layout::left_to_right(
                                                                egui::Align::Center,
                                                            ),
                                                            |ui| {
                                                                if let Some(tex) =
                                                                    self.icons.get(&key)
                                                                {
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
                                                                    let mut checked = self
                                                                        .b3_selected
                                                                        .contains(idx);
                                                                    let response = ui
                                                                        .checkbox(
                                                                            &mut checked,
                                                                            label,
                                                                        )
                                                                        .on_hover_text(
                                                                            if publisher.is_empty()
                                                                            {
                                                                                label.as_str()
                                                                            } else {
                                                                                publisher.as_str()
                                                                            },
                                                                        );
                                                                    if response.changed() {
                                                                        if checked {
                                                                            self.b3_selected
                                                                                .insert(*idx);
                                                                        } else {
                                                                            self.b3_selected
                                                                                .remove(idx);
                                                                        }
                                                                    }
                                                                }
                                                            },
                                                        );
                                                    }
                                                });
                                        });
                                    },
                                );
                                ui.add_space(10.0);
                                // A plain horizontal separator would stretch to the whole
                                // remaining viewport height inside the scroll area, which
                                // makes the tab scroll for no reason. Draw a fixed-height
                                // rule beside the list instead.
                                let (sep_rect, _) = ui.allocate_exact_size(
                                    egui::vec2(1.0, list_area_h),
                                    egui::Sense::hover(),
                                );
                                ui.painter().rect_filled(
                                    sep_rect,
                                    0.0,
                                    ui.visuals().widgets.noninteractive.bg_stroke.color,
                                );
                                ui.add_space(10.0);
                                let options_w = ui.available_width().min(options_w);
                                ui.allocate_ui_with_layout(
                                    egui::vec2(options_w, 0.0),
                                    egui::Layout::top_down(egui::Align::Min),
                                    |ui| {
                                        ui.set_min_width(options_w);
                                        self.section_frame().show(ui, |ui| {
                                            ui.label(
                                                egui::RichText::new(crate::i18n::tr(
                                                    "Backup contents",
                                                ))
                                                .strong(),
                                            );
                                            ui.checkbox(
                                    &mut self.b3_appdata,
                                    crate::i18n::tr(
                                        "Include AppData (application settings and user data)",
                                    ),
                                );
                                            ui.checkbox(
                                                &mut self.b3_reg,
                                                crate::i18n::tr("Include registry data"),
                                            );
                                            ui.checkbox(
                                    &mut self.b3_tasks,
                                    crate::i18n::tr("Include related Task Scheduler tasks"),
                                )
                                .on_hover_text(crate::i18n::tr(
                                    "Off by default. PUSA asks before including a task it \
                                     cannot confidently link to the app.",
                                ));
                                            ui.separator();
                                            ui.label(
                                    egui::RichText::new(crate::i18n::tr(
                                        "AppData stores settings and user data; registry stores \
                                         the keys apps use.",
                                    ))
                                    .color(ui.visuals().weak_text_color()),
                                );
                                        });
                                        ui.add_space(2.0);
                                        self.section_frame().show(ui, |ui| {
                                            ui.label(
                                                egui::RichText::new(crate::i18n::tr("Output"))
                                                    .strong(),
                                            );
                                            ui.horizontal(|ui| {
                                                ui.add(
                                                    egui::TextEdit::singleline(&mut self.b3_out)
                                                        .desired_width(
                                                            (ui.available_width() - 84.0)
                                                                .max(120.0),
                                                        ),
                                                );
                                                if animated_button(
                                                    ui,
                                                    true,
                                                    None,
                                                    egui::Button::new(crate::i18n::tr("Browse...")),
                                                )
                                                .clicked()
                                                {
                                                    let file_name = Path::new(self.b3_out.trim())
                                                        .file_name()
                                                        .map(|n| n.to_string_lossy().to_string())
                                                        .unwrap_or_else(|| {
                                                            format!(
                                                                "PUSA-backup.{}",
                                                                backup::BACKUP_EXT
                                                            )
                                                        });
                                                    let mut dialog = rfd::FileDialog::new()
                                                        .set_title(crate::i18n::tr(
                                                            "Save the PUSA backup file",
                                                        ))
                                                        .set_file_name(file_name)
                                                        .add_filter(
                                                            crate::i18n::tr("PUSA backup"),
                                                            &[backup::BACKUP_EXT],
                                                        );
                                                    if let Some(dir) = self.picker_dir() {
                                                        dialog = dialog.set_directory(dir);
                                                    }
                                                    if let Some(path) = dialog.save_file() {
                                                        self.remember_dir(&path);
                                                        self.b3_out =
                                                            path.to_string_lossy().to_string();
                                                    }
                                                }
                                            });
                                        });
                                    },
                                );
                            });
                        },
                    );
                });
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
                    .id_salt("restore_scroll").animated(self.animations)
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        self.headline(ui, crate::i18n::tr("Restore from a backup"));
                        ui.label(
                            crate::i18n::tr("Open a .psbu backup produced by PUSA, choose the applications, and \
                             install them offline. Double-clicking a .psbu file also opens it here."),
                        );
                        ui.add_space(6.0);
                        self.drop_zone(ui);
                        ui.add_space(6.0);

                        ui.separator();
                        ui.add_space(6.0);

                        self.section_frame().show(ui, |ui| {
                            ui.label(egui::RichText::new(crate::i18n::tr("Backup file")).strong());
                            ui.horizontal(|ui| {
                                ui.label(crate::i18n::tr("File:"));
                                ui.add(
                                    egui::TextEdit::singleline(&mut self.imp_path)
                                        .desired_width(340.0)
                                        .hint_text(crate::i18n::tr("drag & drop a .psbu here")),
                                );
                                if animated_button(
                                    ui,
                                    true,
                                    None,
                                    egui::Button::new(crate::i18n::tr("Choose .psbu file...")),
                                )
                                .clicked()
                                {
                                    self.choose_backup_file();
                                }
                            });
                            if !self.imp_created.is_empty() {
                                ui.separator();
                                ui.label(crate::i18n::trf("Backup created: {}", &[&self.imp_created]));
                            }
                            if !self.imp_apps.is_empty() {
                                ui.separator();
                                let rows: Vec<(usize, BackupApp)> =
                                    self.imp_apps.iter().cloned().enumerate().collect();
                                ui.horizontal(|ui| {
                                    ui.label(
                                        egui::RichText::new(crate::i18n::tr("Applications in this backup")).strong(),
                                    );
                                    if animated_button(ui, true, None, egui::Button::new(crate::i18n::tr("Select all")))
                                        .clicked()
                                    {
                                        self.imp_selected = (0..self.imp_apps.len()).collect();
                                    }
                                    if animated_button(ui, true, None, egui::Button::new(crate::i18n::tr("Select none")))
                                        .clicked()
                                    {
                                        self.imp_selected.clear();
                                    }
                                    ui.label(crate::i18n::trf("{} selected", &[&self.imp_selected.len().to_string()]));
                                });
                                egui::ScrollArea::vertical()
                                    .id_salt("restore_app_list").animated(self.animations)
                                    .max_height(210.0)
                                    .auto_shrink([false, true])
                                    .show_rows(ui, 22.0, rows.len(), |ui, range| {
                                        ui.spacing_mut().item_spacing.y = 0.0;
                                        for i in range {
                                            let (idx, app) = &rows[i];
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
                                            ui.allocate_ui_with_layout(
                                                egui::vec2(ui.available_width(), 22.0),
                                                egui::Layout::left_to_right(egui::Align::Center),
                                                |ui| {
                                                    let mut checked = self.imp_selected.contains(idx);
                                                    let response = ui
                                                        .checkbox(&mut checked, label)
                                                        .on_hover_text(if app.publisher.is_empty() {
                                                            app.name.as_str()
                                                        } else {
                                                            app.publisher.as_str()
                                                        });
                                                    if response.changed() {
                                                        if checked {
                                                            self.imp_selected.insert(*idx);
                                                        } else {
                                                            self.imp_selected.remove(idx);
                                                        }
                                                    }
                                                },
                                            );
                                        }
                                    });
                            }
                        });
                    });
            });
    }

    fn leftovers_tab(&mut self, ui: &mut egui::Ui) {
        let now = ui.input(|i| i.time);
        egui::Frame::NONE
            .inner_margin(egui::Margin {
                left: 22,
                right: 22,
                top: 0,
                bottom: 0,
            })
            .show(ui, |ui| {
                self.headline(ui, crate::i18n::tr("Registry, AppData & services"));
                // Large headings use the body/heading scale in `theme::apply`.
                ui.label(crate::i18n::tr(
                    "Audit the registry keys, AppData folders and Windows services that belong \
                     to installed applications, and see what was left behind after an \
                     application was uninstalled. Windows and driver entries are protected and \
                     cannot be cleaned.",
                ));
                ui.add_space(4.0);

                let leftover_total = leftovers::leftover_count(&self.leftovers);
                ui.horizontal(|ui| {
                    if animated_button(
                        ui,
                        !self.leftovers_loading && leftover_total > 0,
                        None,
                        egui::Button::new(crate::i18n::tr("Select all leftovers")),
                    )
                    .clicked()
                    {
                        self.leftovers_selected = self
                            .leftovers
                            .iter()
                            .filter(|trace| trace.cleanable)
                            .map(AppTrace::key)
                            .collect();
                    }
                    if animated_button(
                        ui,
                        !self.leftovers_selected.is_empty(),
                        None,
                        egui::Button::new(crate::i18n::tr("Clear selection")),
                    )
                    .clicked()
                    {
                        self.leftovers_selected.clear();
                    }
                    if self.leftovers_loading {
                        ui.spinner();
                        ui.label(crate::i18n::tr("Scanning..."));
                    } else {
                        ui.label(crate::i18n::trf(
                            "{} leftover(s)  ·  {} selected",
                            &[
                                &leftover_total.to_string(),
                                &self.leftovers_selected.len().to_string(),
                            ],
                        ));
                    }
                });

                let before_filter = self.leftover_filter;
                ui.horizontal(|ui| {
                    ui.label(crate::i18n::tr("Show:"));
                    ui.radio_value(
                        &mut self.leftover_filter,
                        TraceFilter::Leftovers,
                        crate::i18n::tr("Leftovers"),
                    );
                    ui.radio_value(
                        &mut self.leftover_filter,
                        TraceFilter::Installed,
                        crate::i18n::tr("Installed apps"),
                    );
                    ui.radio_value(
                        &mut self.leftover_filter,
                        TraceFilter::All,
                        crate::i18n::tr("All"),
                    );
                    ui.add_space(8.0);
                    ui.add(
                        egui::TextEdit::singleline(&mut self.leftover_search)
                            .desired_width(230.0)
                            .hint_text(crate::i18n::tr("filter by name, key or folder")),
                    );
                });
                if self.leftover_filter != before_filter {
                    let dir = if self.leftover_filter.order() >= before_filter.order() {
                        1.0
                    } else {
                        -1.0
                    };
                    self.leftover_filter_anim.trigger(self.animations, now, dir);
                }
                ui.add_space(4.0);

                // Keep the filtered index cached: filtering and lower-casing
                // several hundred entries on every frame made scrolling and
                // typing in the search box sluggish.
                let view_key = (
                    self.leftover_filter,
                    self.leftover_search.clone(),
                    self.leftover_gen,
                );
                if self.leftover_view_key.as_ref() != Some(&view_key) {
                    let query = self.leftover_search.trim().to_lowercase();
                    self.leftover_rows = self
                        .leftovers
                        .iter()
                        .enumerate()
                        .filter(|(_, trace)| {
                            let status = match self.leftover_filter {
                                TraceFilter::All => true,
                                TraceFilter::Leftovers => trace.status == TraceStatus::Leftover,
                                TraceFilter::Installed => trace.status == TraceStatus::Installed,
                            };
                            status
                                && (query.is_empty()
                                    || trace.app.to_lowercase().contains(&query)
                                    || trace.location.to_lowercase().contains(&query)
                                    || trace.group.to_lowercase().contains(&query))
                        })
                        .map(|(idx, _)| idx)
                        .collect();
                    self.leftover_view_key = Some(view_key);
                }

                let mut open_errors: Vec<String> = Vec::new();
                let (leftover_opacity, leftover_offset) =
                    self.leftover_filter_anim
                        .sample(ui.ctx(), self.animations, now);
                let rows = &self.leftover_rows;
                let traces = &self.leftovers;
                let frame = self.section_frame();
                let selected = &mut self.leftovers_selected;
                let dark = self.theme.is_dark();
                frame.show(ui, |ui| {
                    ui.scope(|ui| {
                        ui.set_opacity(leftover_opacity);
                        ui.with_visual_transform(
                            egui::emath::TSTransform::from_translation(leftover_offset),
                            |ui| {
                                ui.set_min_width(ui.available_width());
                                ui.horizontal(|ui| {
                                    ui.add_space(22.0);
                                    for (width, label) in [
                                        (64.0, crate::i18n::tr("Status")),
                                        (58.0, crate::i18n::tr("Kind")),
                                        (170.0, crate::i18n::tr("Application / key")),
                                    ] {
                                        table_cell(
                                            ui,
                                            width,
                                            18.0,
                                            egui::RichText::new(label).small().strong(),
                                        );
                                    }
                                    ui.label(
                                        egui::RichText::new(crate::i18n::tr("Location"))
                                            .small()
                                            .strong(),
                                    );
                                });
                                if rows.is_empty() {
                                    ui.label(crate::i18n::tr("No entries match this filter."));
                                    return;
                                }
                                ui.separator();
                                // `show_rows` measures the row pitch before running its
                                // closure, so the vertical spacing must already be zero
                                // here. Setting it inside the closure made the scroll math
                                // assume 28 px rows while rows were 22 px high, which made
                                // wheel scrolling stick and jump.
                                ui.spacing_mut().item_spacing.y = 0.0;
                                let list_h = ui.available_height().max(60.0);
                                egui::ScrollArea::vertical()
                                    .id_salt("leftovers_list")
                                    .animated(self.animations)
                                    .max_height(list_h)
                                    .auto_shrink([false, false])
                                    .show_rows(ui, 22.0, rows.len(), |ui, range| {
                                        for i in range {
                                            let trace = &traces[rows[i]];
                                            Self::leftover_row(
                                                ui,
                                                trace,
                                                selected,
                                                dark,
                                                &mut open_errors,
                                            );
                                        }
                                    });
                            },
                        );
                    });
                });
                for error in open_errors {
                    self.write_log(&crate::i18n::trf("ERROR: {}", &[&error.to_string()]));
                }
            });
    }

    fn leftover_row(
        ui: &mut egui::Ui,
        trace: &AppTrace,
        selected: &mut HashSet<String>,
        dark: bool,
        open_errors: &mut Vec<String>,
    ) {
        let mut checked = selected.contains(&trace.key());
        let status_color = match trace.status {
            TraceStatus::Installed if dark => egui::Color32::from_rgb(110, 210, 150),
            TraceStatus::Installed => egui::Color32::from_rgb(0, 140, 80),
            TraceStatus::Leftover if dark => egui::Color32::from_rgb(255, 170, 90),
            TraceStatus::Leftover => egui::Color32::from_rgb(190, 96, 0),
            TraceStatus::Protected => ui.visuals().weak_text_color(),
        };
        let row_w = ui.available_width();
        ui.allocate_ui_with_layout(
            egui::vec2(row_w, 22.0),
            egui::Layout::left_to_right(egui::Align::Center),
            |ui| {
                ui.set_min_size(egui::vec2(row_w, 22.0));
                ui.allocate_ui_with_layout(
                    egui::vec2(22.0, 22.0),
                    egui::Layout::left_to_right(egui::Align::Center),
                    |ui| {
                        ui.set_min_size(egui::vec2(22.0, 22.0));
                        if trace.cleanable
                            && ui
                                .checkbox(&mut checked, "")
                                .on_hover_text(crate::i18n::tr("Include this item in the cleanup"))
                                .changed()
                        {
                            if checked {
                                selected.insert(trace.key());
                            } else {
                                selected.remove(&trace.key());
                            }
                        }
                    },
                );
                table_cell(
                    ui,
                    64.0,
                    18.0,
                    egui::RichText::new(crate::i18n::tr(trace.status.label()))
                        .small()
                        .color(status_color),
                );
                table_cell(
                    ui,
                    58.0,
                    18.0,
                    egui::RichText::new(crate::i18n::tr(trace.kind.label()))
                        .small()
                        .strong(),
                );
                table_cell(ui, 170.0, 18.0, egui::RichText::new(&trace.app).strong())
                    .on_hover_text(format!("{}\n{}", trace.app, trace.location));
                let open_w = 98.0;
                let location_w = (ui.available_width() - open_w - 12.0).max(60.0);
                table_cell(
                    ui,
                    location_w,
                    18.0,
                    egui::RichText::new(format!("{}  ·  {}", trace.group, trace.location))
                        .small()
                        .color(ui.visuals().weak_text_color()),
                )
                .on_hover_text(&trace.location);
                if ui
                    .add_sized(
                        [open_w, 20.0],
                        egui::Button::new(
                            egui::RichText::new(crate::i18n::tr("Open location")).small(),
                        ),
                    )
                    .on_hover_text(match trace.kind {
                        TraceKind::AppData => crate::i18n::tr("Open this folder in File Explorer"),
                        TraceKind::Registry => crate::i18n::tr("Open this key in Registry Editor"),
                        TraceKind::Service => {
                            crate::i18n::tr("Open this service key in Registry Editor")
                        }
                    })
                    .clicked()
                {
                    if let Err(error) = open_trace_location(trace) {
                        open_errors.push(error);
                    }
                }
            },
        );
    }

    fn autoruns_tab(&mut self, ui: &mut egui::Ui) {
        egui::Frame::NONE
            .inner_margin(egui::Margin {
                left: 22,
                right: 22,
                top: 0,
                bottom: 0,
            })
            .show(ui, |ui| {
                self.headline(ui, crate::i18n::tr("Windows autoruns"));
                ui.label(
                    crate::i18n::tr("Programs and services Windows starts automatically: Run/RunOnce keys, \
                     Startup folders, scheduled tasks and auto-start services. This list is \
                     read-only; PUSA does not change or disable these entries. Click any entry \
                     to see what it does, where it points and why it was labelled. Risk labels \
                     are local heuristic indicators, not an antivirus verdict."),
                );
                ui.add_space(4.0);
                ui.horizontal(|ui| {
                    ui.label(crate::i18n::tr("Filter:"));
                    ui.add(
                        egui::TextEdit::singleline(&mut self.autoruns_search)
                            .desired_width(280.0)
                            .hint_text(crate::i18n::tr("name, command, task, service or risk")),
                    );
                    if self.autoruns_loading {
                        ui.spinner();
                        ui.label(crate::i18n::tr("Scanning..."));
                    } else {
                        let system_count = self
                            .autoruns
                            .iter()
                            .filter(|entry| entry.risk == AutorunRisk::Trusted)
                            .count();
                        let review_count = self
                            .autoruns
                            .iter()
                            .filter(|entry| entry.risk == AutorunRisk::Review)
                            .count();
                        let high_count = self
                            .autoruns
                            .iter()
                            .filter(|entry| entry.risk == AutorunRisk::High)
                            .count();
                        ui.label(crate::i18n::trf(
                            "{} entries  ·  {} Windows components  ·  {} possibly malicious  ·  {} malicious indicators",
                            &[
                                &self.autoruns.len().to_string(),
                                &system_count.to_string(),
                                &review_count.to_string(),
                                &high_count.to_string(),
                            ],
                        ));
                    }
                });
                ui.add_space(4.0);

                let view_key = (self.autoruns_search.clone(), self.autorun_gen);
                if self.autorun_view_key.as_ref() != Some(&view_key) {
                    self.autorun_rows = autoruns::filtered(&self.autoruns, &self.autoruns_search);
                    self.autorun_view_key = Some(view_key);
                }

                let mut open_errors: Vec<String> = Vec::new();
                let mut open_selected: Option<usize> = None;
                let rows = &self.autorun_rows;
                let entries = &self.autoruns;
                let dark = self.theme.is_dark();
                self.section_frame().show(ui, |ui| {
                    ui.set_min_width(ui.available_width());
                    ui.horizontal(|ui| {
                        table_cell(
                            ui,
                            150.0,
                            18.0,
                            egui::RichText::new(crate::i18n::tr("Entry")).small().strong(),
                        );
                        table_cell(
                            ui,
                            110.0,
                            18.0,
                            egui::RichText::new(crate::i18n::tr("Type")).small().strong(),
                        );
                        ui.label(egui::RichText::new(crate::i18n::tr("Command / location")).small().strong());
                    });
                    if rows.is_empty() {
                        ui.label(crate::i18n::tr("No autostart entries match the filter."));
                        return;
                    }
                    ui.separator();
                    // Row pitch (40 px row + 2 px spacing = 42 px) must match
                    // the value `show_rows` reads before running the closure.
                    ui.spacing_mut().item_spacing.y = 2.0;
                    let list_h = ui.available_height().max(60.0);
                    egui::ScrollArea::vertical()
                        .id_salt("autoruns_list").animated(self.animations)
                        .max_height(list_h)
                        .auto_shrink([false, false])
                        .show_rows(ui, 40.0, rows.len(), |ui, range| {
                            for i in range {
                                let entry_index = rows[i];
                                let entry = &entries[entry_index];
                                let row_w = ui.available_width();
                                let mut open_clicked = false;
                                let row_response = ui.allocate_ui_with_layout(
                                    egui::vec2(row_w, 40.0),
                                    egui::Layout::left_to_right(egui::Align::Center),
                                    |ui| {
                                        ui.set_min_size(egui::vec2(row_w, 40.0));
                                        ui.allocate_ui_with_layout(
                                            egui::vec2(150.0, 40.0),
                                            egui::Layout::top_down(egui::Align::Min),
                                            |ui| {
                                                ui.set_min_size(egui::vec2(150.0, 40.0));
                                                ui.add_space(3.0);
                                                ui.add(
                                                    egui::Label::new(
                                                        egui::RichText::new(&entry.name).strong(),
                                                    )
                                                    .truncate(),
                                                )
                                                .on_hover_text(if entry.raw_name.is_empty()
                                                    || entry
                                                        .raw_name
                                                        .eq_ignore_ascii_case(&entry.name)
                                                {
                                                    entry.name.clone()
                                                } else {
                                                    crate::i18n::trf(
                                                        "{}\nTechnical name: {}",
                                                        &[&entry.name, &entry.raw_name],
                                                    )
                                                });
                                                ui.add(
                                                    egui::Label::new(
                                                        egui::RichText::new(crate::i18n::tr(entry.risk.label()))
                                                            .small()
                                                            .strong()
                                                            .color(autorun_risk_color(
                                                                entry.risk, dark,
                                                            )),
                                                    )
                                                    .truncate(),
                                                )
                                                .on_hover_text(entry.risk_reasons.iter().map(|reason| crate::i18n::tr_runtime(reason)).collect::<Vec<_>>().join("\n"));
                                            },
                                        );
                                        table_cell(
                                            ui,
                                            110.0,
                                            36.0,
                                            egui::RichText::new(crate::i18n::tr_runtime(&entry.kind))
                                                .small()
                                                .color(ui.visuals().weak_text_color()),
                                        );
                                        let open_w = 98.0;
                                        let command_w =
                                            (ui.available_width() - open_w - 12.0).max(80.0);
                                        ui.allocate_ui_with_layout(
                                            egui::vec2(command_w, 40.0),
                                            egui::Layout::top_down(egui::Align::Min),
                                            |ui| {
                                                ui.set_min_size(egui::vec2(command_w, 40.0));
                                                ui.add_space(3.0);
                                                ui.add(
                                                    egui::Label::new(
                                                        egui::RichText::new(&entry.command).small(),
                                                    )
                                                    .truncate(),
                                                )
                                                .on_hover_text(&entry.command);
                                                ui.add(
                                                    egui::Label::new(
                                                        egui::RichText::new(format!(
                                                            "{}{}",
                                                            entry.location,
                                                            if entry.enabled {
                                                                ""
                                                            } else {
                                                                crate::i18n::tr("  ·  disabled")
                                                            }
                                                        ))
                                                        .small()
                                                        .color(ui.visuals().weak_text_color()),
                                                    )
                                                    .truncate(),
                                                )
                                                .on_hover_text(&entry.location);
                                            },
                                        );
                                        if ui
                                            .add_sized(
                                                [open_w, 22.0],
                                                egui::Button::new(
                                                    egui::RichText::new(crate::i18n::tr("Open location")).small(),
                                                ),
                                            )
                                            .on_hover_text(
                                                crate::i18n::tr("Open this file or its folder in File Explorer"),
                                            )
                                            .clicked()
                                        {
                                            open_clicked = true;
                                            if let Err(error) = open_autorun_location(entry) {
                                                open_errors.push(error);
                                            }
                                        }
                                    },
                                );
                                let row_rect = row_response.response.rect;
                                // Leave the right-hand "Open location" button
                                // outside the row click area so pressing it
                                // never opens the detail dialog instead.
                                let mut click_rect = row_rect;
                                click_rect.max.x = (click_rect.max.x - 110.0).max(click_rect.min.x);
                                let row_id =
                                    ui.make_persistent_id(("autorun_row_click", entry_index));
                                let row_click =
                                    ui.interact(click_rect, row_id, egui::Sense::click())
                                        .on_hover_cursor(egui::CursorIcon::PointingHand)
                                        .on_hover_text(
                                            crate::i18n::tr("Click to see what this entry does and why it is labelled"),
                                        );
                                if row_click.hovered() {
                                    ui.painter().rect_stroke(
                                        row_rect,
                                        4.0,
                                        egui::Stroke::new(
                                            1.0,
                                            ui.visuals().widgets.hovered.bg_stroke.color,
                                        ),
                                        egui::StrokeKind::Inside,
                                    );
                                }
                                if row_click.clicked() && !open_clicked {
                                    open_selected = Some(entry_index);
                                }
                            }
                        });
                });
                for error in open_errors {
                    self.write_log_for(Feature::Autoruns, &crate::i18n::trf("ERROR: {}", &[&error.to_string()]));
                }
                if let Some(index) = open_selected {
                    self.autorun_selected = Some(index);
                    self.autorun_detail_open = true;
                }
            });
    }

    /// Detail dialog opened by clicking an autoruns row. Explains the autostart
    /// type, why the heuristic label was chosen, and what to do next.
    fn autorun_detail_window(&mut self, ctx: &egui::Context) {
        if !self.autorun_detail_open {
            return;
        }
        let Some(index) = self.autorun_selected else {
            self.autorun_detail_open = false;
            return;
        };
        let Some(entry) = self.autoruns.get(index).cloned() else {
            self.autorun_detail_open = false;
            return;
        };
        let mut close = false;
        let mut open_clicked = false;
        let dark = self.theme.is_dark();
        let modal = egui::Modal::new(egui::Id::unique("autorun_detail")).show(ctx, |ui| {
            ui.set_width(560.0);
            ui.label(
                egui::RichText::new(&entry.name)
                    .size(19.0)
                    .strong()
                    .color(theme::heading_color(self.theme)),
            );
            if !entry.raw_name.is_empty() && !entry.raw_name.eq_ignore_ascii_case(&entry.name) {
                ui.add(
                    egui::Label::new(
                        egui::RichText::new(crate::i18n::trf(
                            "Technical name: {}",
                            &[&entry.raw_name],
                        ))
                        .small()
                        .color(ui.visuals().weak_text_color()),
                    )
                    .wrap(),
                );
            }
            ui.add_space(4.0);
            ui.horizontal_wrapped(|ui| {
                ui.label(
                    egui::RichText::new(crate::i18n::tr(entry.risk.label()))
                        .strong()
                        .color(autorun_risk_color(entry.risk, dark)),
                );
                ui.label(
                    egui::RichText::new(format!("- {}", crate::i18n::tr_runtime(&entry.kind)))
                        .color(ui.visuals().weak_text_color()),
                );
                if !entry.enabled {
                    ui.label(
                        egui::RichText::new(crate::i18n::tr("- disabled"))
                            .color(ui.visuals().weak_text_color()),
                    );
                }
            });
            ui.add_space(8.0);
            ui.separator();
            ui.add_space(6.0);
            ui.label(egui::RichText::new(crate::i18n::tr("What it does")).strong());
            ui.label(crate::i18n::tr(entry.purpose()));
            ui.add_space(8.0);
            ui.label(egui::RichText::new(crate::i18n::tr("Command")).strong());
            ui.add(
                egui::Label::new(egui::RichText::new(&entry.command).monospace().small()).wrap(),
            );
            ui.add_space(6.0);
            ui.label(egui::RichText::new(crate::i18n::tr("Location")).strong());
            ui.add(
                egui::Label::new(egui::RichText::new(&entry.location).monospace().small()).wrap(),
            );
            if let Some(target) = entry.target.as_deref().filter(|t| !t.trim().is_empty()) {
                ui.add_space(6.0);
                ui.label(egui::RichText::new(crate::i18n::tr("Target file")).strong());
                ui.add(egui::Label::new(egui::RichText::new(target).monospace().small()).wrap());
            }
            ui.add_space(8.0);
            ui.label(egui::RichText::new(crate::i18n::tr("Why this label")).strong());
            if entry.risk_reasons.is_empty() {
                ui.label(crate::i18n::tr("No suspicious indicators were found."));
            } else {
                for reason in &entry.risk_reasons {
                    ui.label(format!("- {}", crate::i18n::tr_runtime(reason)));
                }
            }
            ui.add_space(8.0);
            ui.label(egui::RichText::new(crate::i18n::tr("What to do")).strong());
            ui.label(crate::i18n::tr(entry.risk.recommendation()));
            ui.add_space(6.0);
            ui.label(
                egui::RichText::new(crate::i18n::tr(
                    "These labels come from local rules (file location, command patterns and \
                         Windows system paths). They cannot prove a file is malicious or safe; \
                         check the publisher and digital signature, or scan the file with \
                         Microsoft Defender, before deleting anything.",
                ))
                .small()
                .color(ui.visuals().weak_text_color()),
            );
            ui.add_space(10.0);
            ui.horizontal(|ui| {
                if animated_button(ui, true, None, egui::Button::new(crate::i18n::tr("Close")))
                    .clicked()
                {
                    close = true;
                }
                if animated_button(
                    ui,
                    true,
                    None,
                    egui::Button::new(crate::i18n::tr("Open location")),
                )
                .clicked()
                {
                    open_clicked = true;
                }
            });
        });
        if modal.backdrop_response.clicked() {
            close = true;
        }
        if open_clicked {
            if let Err(error) = open_autorun_location(&entry) {
                self.write_log_for(
                    Feature::Autoruns,
                    &crate::i18n::trf("ERROR: {}", &[&error.to_string()]),
                );
            }
        }
        if close {
            self.autorun_detail_open = false;
        }
    }

    /// Ask the user whether an uncertain scheduled task belongs to the app.
    /// No is the default: Enter, Escape, clicking outside or closing the
    /// window all answer No and leave the task out of the capture.
    fn task_prompt_window(&mut self, ctx: &egui::Context) {
        let Some(prompt) = self.task_prompt.take() else {
            return;
        };
        let mut answer: Option<bool> = None;
        let command = prompt.candidate.command();
        let modal = egui::Modal::new(egui::Id::unique("task_prompt")).show(ctx, |ui| {
            ui.set_width(520.0);
            ui.label(
                egui::RichText::new(crate::i18n::tr("Include scheduled task?"))
                    .size(18.0)
                    .strong()
                    .color(theme::heading_color(self.theme)),
            );
            ui.add_space(6.0);
            ui.label(crate::i18n::trf(
                "PUSA is not sure whether this scheduled task belongs to {}.",
                &[prompt.app.as_str()],
            ));
            ui.add_space(8.0);
            ui.label(egui::RichText::new(crate::i18n::tr("Task")).strong());
            ui.add(
                egui::Label::new(egui::RichText::new(&prompt.candidate.info.name).strong()).wrap(),
            );
            ui.add_space(4.0);
            ui.label(egui::RichText::new(crate::i18n::tr("Location")).strong());
            ui.add(
                egui::Label::new(
                    egui::RichText::new(&prompt.candidate.info.path)
                        .monospace()
                        .small(),
                )
                .wrap(),
            );
            if !command.is_empty() {
                ui.add_space(4.0);
                ui.label(egui::RichText::new(crate::i18n::tr("Command")).strong());
                ui.add(egui::Label::new(egui::RichText::new(&command).monospace().small()).wrap());
            }
            ui.add_space(8.0);
            ui.label(crate::i18n::tr(
                "Include this task in the capture? The default answer is No.",
            ));
            ui.add_space(10.0);
            ui.horizontal(|ui| {
                if primary_button(ui, true, crate::i18n::tr("No")).clicked() {
                    answer = Some(false);
                }
                if animated_button(ui, true, None, egui::Button::new(crate::i18n::tr("Yes")))
                    .clicked()
                {
                    answer = Some(true);
                }
            });
        });
        if answer.is_none()
            && (modal.backdrop_response.clicked()
                || ctx.input(|i| i.key_pressed(egui::Key::Escape))
                || ctx.input(|i| i.key_pressed(egui::Key::Enter)))
        {
            answer = Some(false);
        }
        if let Some(answer) = answer {
            let _ = prompt.reply.send(answer);
        } else {
            self.task_prompt = Some(prompt);
        }
    }

    /// Confirmation for the destructive cleanup action. Nothing is deleted
    /// until the user presses the accent button in this modal.
    fn leftover_confirm_window(&mut self, ctx: &egui::Context) {
        if !self.leftover_confirm {
            return;
        }
        let selected: Vec<&AppTrace> = self
            .leftovers
            .iter()
            .filter(|trace| self.leftovers_selected.contains(&trace.key()))
            .collect();
        let registry = selected
            .iter()
            .filter(|trace| trace.kind == TraceKind::Registry)
            .count();
        let appdata = selected
            .iter()
            .filter(|trace| trace.kind == TraceKind::AppData)
            .count();
        let services = selected
            .iter()
            .filter(|trace| trace.kind == TraceKind::Service)
            .count();
        let mut close = false;
        let mut confirm = false;
        let modal = egui::Modal::new(egui::Id::unique("leftover_confirm")).show(ctx, |ui| {
            ui.set_width(480.0);
            ui.label(
                egui::RichText::new(crate::i18n::tr(
                    "Clean leftover registry keys, AppData and services?",
                ))
                .size(18.0)
                .strong()
                .color(theme::heading_color(self.theme)),
            );
            ui.add_space(6.0);
            ui.label(crate::i18n::trf(
                "This permanently deletes {} registry key(s), {} AppData folder(s) and {} service(s).",
                &[
                    &registry.to_string(),
                    &appdata.to_string(),
                    &services.to_string(),
                ],
            ));
            ui.label(crate::i18n::tr(
                "Close the affected applications first. Items that cannot be removed are \
                 reported in the log.",
            ));
            ui.add_space(8.0);
            ui.label(
                egui::RichText::new(crate::i18n::tr(
                    "Only entries marked Leftover can be deleted. Installed and protected \
                     entries are ignored.",
                ))
                .small()
                .color(ui.visuals().weak_text_color()),
            );
            ui.add_space(10.0);
            ui.horizontal(|ui| {
                if animated_button(ui, true, None, egui::Button::new(crate::i18n::tr("Cancel")))
                    .clicked()
                {
                    close = true;
                }
                if primary_button(
                    ui,
                    !selected.is_empty() && !self.leftover_busy,
                    crate::i18n::tr("Delete leftovers"),
                )
                .clicked()
                {
                    confirm = true;
                }
            });
        });
        if modal.backdrop_response.clicked() {
            close = true;
        }
        if confirm {
            self.leftover_confirm = false;
            self.clean_selected_leftovers();
        } else if close {
            self.leftover_confirm = false;
        }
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
            crate::i18n::tr("Release to open this backup in PUSA")
        } else {
            crate::i18n::tr("Drag & drop a .psbu backup file here")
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
            self.log_error(
                crate::i18n::tr("Backup"),
                crate::i18n::tr("Select at least one application to back up."),
            );
            return;
        }
        let raw = self.b3_out.trim().to_string();
        if raw.is_empty() {
            self.log_error(
                crate::i18n::tr("Backup"),
                crate::i18n::tr("Choose an output file for the backup."),
            );
            return;
        }
        self.remember_output_dir(&raw);
        let raw = raw.as_str();
        let requested = backup::ensure_extension(Path::new(raw));
        let out = backup::unique_backup_path(&requested);
        if out != requested {
            let requested_name = requested
                .file_name()
                .map(|name| name.to_string_lossy().to_string())
                .unwrap_or_default();
            let out_name = out
                .file_name()
                .map(|name| name.to_string_lossy().to_string())
                .unwrap_or_default();
            self.write_log(&crate::i18n::trf(
                "A backup named {} already exists; saving this one as {}.",
                &[&requested_name, &out_name],
            ));
        }
        // Keep the name the user typed in the field. Updating it to `name1`
        // would make the next backup `name11` instead of `name2`.
        let apps: Vec<AppInfo> = targets.iter().map(|&idx| self.apps[idx].clone()).collect();
        let include_appdata = self.b3_appdata;
        let include_registry = self.b3_reg;
        let include_tasks = self.b3_tasks;
        self.b3_busy = true;
        self.b3_status = crate::i18n::trf(
            "Backing up {} application(s)...",
            &[&apps.len().to_string()],
        );
        self.write_log(&crate::i18n::trf(
            "==== Backup started: {} application(s) ====",
            &[&apps.len().to_string()],
        ));

        let log = self.log_sink_for(Feature::CaptureBackup);
        let tx = self.tx.clone();
        std::thread::spawn(move || {
            progress::begin("backup", "Creating the backup file");
            let confirm = task_confirmer(tx.clone());
            let result = backup::create_backup(
                &apps,
                &out,
                include_appdata,
                include_registry,
                include_tasks,
                if include_tasks {
                    Some(&confirm as &capture::TaskConfirm<'_>)
                } else {
                    None
                },
                &log,
            );
            let result = if progress::cancelled() {
                Err(progress::CANCELLED.to_string())
            } else {
                result
            };
            progress::finish("backup");
            let _ = tx.send(Msg::BackupDone { result });
        });
    }

    fn choose_backup_file(&mut self) {
        let mut dialog = rfd::FileDialog::new()
            .set_title(crate::i18n::tr("Choose a PUSA backup file"))
            .add_filter(crate::i18n::tr("PUSA backup"), &[backup::BACKUP_EXT])
            .add_filter(crate::i18n::tr("All files"), &["*"]);
        if let Some(dir) = self.picker_dir() {
            dialog = dialog.set_directory(dir);
        }
        if let Some(path) = dialog.pick_file() {
            self.remember_dir(&path);
            self.load_backup(path);
        }
    }

    fn load_backup(&mut self, path: PathBuf) {
        self.remember_dir(&path);
        self.imp_path = path.to_string_lossy().to_string();
        self.imp_status.clear();
        match backup::read_manifest(&path) {
            Ok(manifest) => {
                self.imp_created = manifest.created.clone();
                self.imp_apps = manifest.apps;
                self.imp_selected = (0..self.imp_apps.len()).collect();
                self.imp_status = crate::i18n::trf(
                    "{} application(s) in this backup.",
                    &[&self.imp_apps.len().to_string()],
                );
                self.write_log_for(
                    Feature::Restore,
                    &crate::i18n::trf(
                        "Opened backup {}: {} application(s).",
                        &[
                            &path.display().to_string(),
                            &self.imp_apps.len().to_string(),
                        ],
                    ),
                );
            }
            Err(e) => {
                self.imp_created.clear();
                self.imp_apps.clear();
                self.imp_selected.clear();
                self.write_log_for(
                    Feature::Restore,
                    &crate::i18n::trf("ERROR reading backup: {}", &[&e]),
                );
                error_dialog(crate::i18n::tr("Cannot read backup"), &e);
            }
        }
    }

    fn run_import(&mut self) {
        let path = PathBuf::from(self.imp_path.trim());
        if !path.is_file() {
            self.log_error(
                crate::i18n::tr("Restore"),
                crate::i18n::tr("Choose a valid backup file first."),
            );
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
            self.log_error(
                crate::i18n::tr("Restore"),
                crate::i18n::tr("Select at least one application to install."),
            );
            return;
        }
        self.imp_busy = true;
        self.imp_status = crate::i18n::trf(
            "Installing {} application(s)...",
            &[&selected.len().to_string()],
        );
        self.write_log(&crate::i18n::trf(
            "==== Restore started: {} application(s) ====",
            &[&selected.len().to_string()],
        ));

        let log = self.log_sink_for(Feature::Restore);
        let tx = self.tx.clone();
        std::thread::spawn(move || {
            progress::begin("restore", "Restoring applications");
            let result = backup::restore_apps(&path, &selected, &log);
            let result = if progress::cancelled() {
                Err(progress::CANCELLED.to_string())
            } else {
                result
            };
            progress::finish("restore");
            let _ = tx.send(Msg::ImportDone { result });
        });
    }

    fn drain_messages(&mut self, now: f64, ctx: &egui::Context) {
        while let Ok(msg) = self.rx.try_recv() {
            match msg {
                Msg::Log { feature, line } => self.write_log_for(feature, &line),
                Msg::TaskPrompt {
                    app,
                    candidate,
                    reply,
                } => {
                    let next = PendingTaskPrompt {
                        app,
                        candidate,
                        reply,
                    };
                    if let Some(previous) = self.task_prompt.replace(next) {
                        let _ = previous.reply.send(false);
                    }
                }
                Msg::Apps {
                    scan_id,
                    refresh,
                    log_result,
                    result,
                } => {
                    if scan_id != self.scan_id {
                        // A newer scan was started while this one was running.
                        continue;
                    }
                    self.apps_loading = false;
                    match result {
                        Ok(apps) => {
                            self.set_apps(apps, log_result);
                            if refresh {
                                if self.animations && self.list_anim_start.is_some() {
                                    // Grow the fresh list now that the data has
                                    // arrived, instead of blocking the search.
                                    self.list_anim_phase = 2;
                                    self.list_anim_phase_start = now;
                                    self.list_anim_new_len = self.filtered.len();
                                    self.list_anim_start = Some(now);
                                } else {
                                    self.list_anim_start = None;
                                    self.list_anim_phase = 0;
                                }
                            }
                        }
                        Err(e) => {
                            self.apps.clear();
                            self.filtered.clear();
                            self.list_anim_start = None;
                            self.list_anim_phase = 0;
                            self.log_error(crate::i18n::tr("Error listing applications"), &e);
                        }
                    }
                }
                Msg::Icon { key, image } => {
                    self.icon_pending.remove(&key);
                    if let Some(image) = image {
                        let tex = ctx.load_texture(
                            format!("app_icon_{}", key),
                            image,
                            egui::TextureOptions::LINEAR,
                        );
                        self.icons.insert(key, tex);
                    }
                }
                Msg::Done {
                    feature,
                    error_title,
                    result,
                    open,
                } => {
                    match feature {
                        Feature::UnpackPma => {
                            self.t1_busy = false;
                            self.t1_status.clear();
                        }
                        Feature::CaptureBackup => {
                            self.t2_busy = false;
                        }
                        _ => {}
                    }
                    match result {
                        Ok(value) => {
                            let value = crate::i18n::tr_generated(&value.to_string());
                            self.write_log_for(feature, &crate::i18n::trf("DONE: {}", &[&value]));
                            if let Some(path) = open {
                                core::open_in_explorer(&path);
                            }
                        }
                        Err(e) if e == progress::CANCELLED => {
                            let cancelled = crate::i18n::tr("Cancelled.");
                            self.write_log_for(feature, cancelled);
                            match feature {
                                Feature::UnpackPma => self.t1_status = cancelled.to_string(),
                                Feature::CaptureBackup => self.t2_status = cancelled.to_string(),
                                _ => {}
                            }
                        }
                        Err(e) => {
                            let shown = crate::i18n::tr_generated(&e.to_string());
                            self.write_log_for(feature, &crate::i18n::trf("ERROR: {}", &[&shown]));
                            error_dialog(error_title, &e);
                        }
                    }
                }
                Msg::BackupDone { result } => {
                    self.b3_busy = false;
                    match result {
                        Ok(message) => {
                            let message = crate::i18n::tr_generated(&message);
                            self.b3_status = message.clone();
                            self.write_log_for(
                                Feature::CaptureBackup,
                                &crate::i18n::trf("DONE: {}", &[&message]),
                            );
                        }
                        Err(e) if e == progress::CANCELLED => {
                            let cancelled = crate::i18n::tr("Cancelled.");
                            self.b3_status = cancelled.to_string();
                            self.write_log_for(Feature::CaptureBackup, cancelled);
                        }
                        Err(e) => {
                            self.b3_status.clear();
                            let shown = crate::i18n::tr_generated(&e.to_string());
                            self.write_log_for(
                                Feature::CaptureBackup,
                                &crate::i18n::trf("ERROR: {}", &[&shown]),
                            );
                            error_dialog(crate::i18n::tr("Backup failed"), &e);
                        }
                    }
                }
                Msg::ImportDone { result } => {
                    self.imp_busy = false;
                    match result {
                        Ok(message) => {
                            let message = crate::i18n::tr_generated(&message);
                            self.imp_status = message.clone();
                            self.write_log_for(
                                Feature::Restore,
                                &crate::i18n::trf("DONE: {}", &[&message]),
                            );
                            // Restored setups may embed an uninstaller built by
                            // an older PUSA that cannot close a running app.
                            // Refresh them now so Control Panel works straight
                            // away instead of after the next PUSA launch.
                            let repair_log = self.log_sink_for(Feature::Restore);
                            std::thread::spawn(move || {
                                crate::maintenance::refresh_uninstallers(&repair_log);
                            });
                        }
                        Err(e) if e == progress::CANCELLED => {
                            let cancelled = crate::i18n::tr("Cancelled.");
                            self.imp_status = cancelled.to_string();
                            self.write_log_for(Feature::Restore, cancelled);
                        }
                        Err(e) => {
                            self.imp_status.clear();
                            let shown = crate::i18n::tr_generated(&e.to_string());
                            self.write_log_for(
                                Feature::Restore,
                                &crate::i18n::trf("ERROR: {}", &[&shown]),
                            );
                            error_dialog(crate::i18n::tr("Restore failed"), &e);
                        }
                    }
                }
                Msg::Leftovers { result } => {
                    self.leftovers_loading = false;
                    match result {
                        Ok(report) => {
                            self.leftovers = report.traces;
                            self.leftover_gen = self.leftover_gen.wrapping_add(1);
                            self.leftovers_loaded = true;
                            self.leftovers_selected.clear();
                            self.leftover_status = crate::i18n::trf(
                                "{} leftover(s): {} registry key(s), {} AppData folder(s), {} service(s).",
                                &[
                                    &report.leftovers.to_string(),
                                    &report.leftover_registry.to_string(),
                                    &report.leftover_appdata.to_string(),
                                    &report.leftover_services.to_string(),
                                ],
                            );
                            self.write_log_for(
                                Feature::Leftovers,
                                &crate::i18n::trf(
                                    "Scanned registry, AppData and services: {} leftover(s), {} installed item(s) kept.",
                                    &[
                                        &report.leftovers.to_string(),
                                        &report.installed.to_string(),
                                    ],
                                ),
                            );
                        }
                        Err(e) => {
                            self.leftover_status.clear();
                            self.write_log_for(
                                Feature::Leftovers,
                                &crate::i18n::trf(
                                    "ERROR scanning registry, AppData and services: {}",
                                    &[&e],
                                ),
                            );
                            error_dialog(
                                crate::i18n::tr("Registry, AppData & services scan failed"),
                                &e,
                            );
                        }
                    }
                }
                Msg::CleanDone { result } => {
                    self.leftover_busy = false;
                    let failed_note = if result.failed > 0 {
                        crate::i18n::trf("; {} could not be removed", &[&result.failed.to_string()])
                    } else {
                        String::new()
                    };
                    let message = crate::i18n::trf(
                        "Removed {} item(s): {} registry key(s), {} AppData folder(s), {} service(s){}.",
                        &[
                            &result.removed().to_string(),
                            &result.removed_registry.to_string(),
                            &result.removed_appdata.to_string(),
                            &result.removed_services.to_string(),
                            &failed_note,
                        ],
                    );
                    self.leftover_status = message.clone();
                    self.write_log_for(
                        Feature::Leftovers,
                        &crate::i18n::trf("DONE: {}", &[&message]),
                    );
                    self.start_app_scan(true, false);
                    self.start_leftover_scan();
                }
                Msg::Autoruns { result } => {
                    self.autoruns_loading = false;
                    match result {
                        Ok(entries) => {
                            self.autoruns_status = crate::i18n::trf(
                                "{} autostart entries found.",
                                &[&entries.len().to_string()],
                            );
                            self.autoruns = entries;
                            self.autorun_gen = self.autorun_gen.wrapping_add(1);
                            self.autoruns_loaded = true;
                        }
                        Err(e) => {
                            self.autoruns_status.clear();
                            self.write_log_for(
                                Feature::Autoruns,
                                &crate::i18n::trf("ERROR scanning autoruns: {}", &[&e]),
                            );
                            error_dialog(crate::i18n::tr("Autoruns scan failed"), &e);
                        }
                    }
                }
                Msg::ProtectionScanDone { report } => {
                    self.prot_scanning = false;
                    let count = report.findings.len();
                    let high = report
                        .findings
                        .iter()
                        .filter(|finding| finding.severity == Severity::High)
                        .count();
                    self.prot_findings = report.findings;
                    self.prot_selected.clear();
                    self.prot_status = if report.cancelled {
                        crate::i18n::trf(
                            "Scan stopped after {} file(s): {} suspicious item(s), {} high risk.",
                            &[
                                &report.scanned.to_string(),
                                &count.to_string(),
                                &high.to_string(),
                            ],
                        )
                    } else {
                        crate::i18n::trf(
                            "Scan complete: {} file(s) examined, {} suspicious item(s), {} high risk.",
                            &[
                                &report.scanned.to_string(),
                                &count.to_string(),
                                &high.to_string(),
                            ],
                        )
                    };
                }
                Msg::ProtectionAlert(alert) => {
                    self.prot_alerts.push(alert);
                    if self.prot_alerts.len() > 200 {
                        let excess = self.prot_alerts.len() - 200;
                        self.prot_alerts.drain(..excess);
                    }
                    // Auto-blocked alerts may have quarantined a file; keep the
                    // quarantine list current without waiting for a tab switch.
                    self.prot_quarantine = protection::list_quarantine();
                }
                Msg::ProtectionInspectDone { path, result } => {
                    self.prot_inspecting = None;
                    match result {
                        Ok(report) => {
                            self.prot_status =
                                crate::i18n::trf("Inspection finished: {}.", &[&report.name]);
                            self.write_log_for(
                                Feature::Protection,
                                &crate::i18n::trf(
                                    "Inspection report for {}: {}",
                                    &[&path.display().to_string(), &report.summary],
                                ),
                            );
                            self.prot_inspect_report = Some(report);
                        }
                        Err(e) => {
                            self.prot_status.clear();
                            self.write_log_for(
                                Feature::Protection,
                                &crate::i18n::trf(
                                    "ERROR: inspection failed for {}: {}",
                                    &[&path.display().to_string(), &e],
                                ),
                            );
                            error_dialog(crate::i18n::tr("Inspection failed"), &e);
                        }
                    }
                }
                Msg::UpdateChecked { result, auto } => match result {
                    Ok(Some(release)) => {
                        self.update_state = UpdateState::Available(release);
                        if auto && !self.update_prompt_shown {
                            if self.hints_active() {
                                self.update_prompt_pending = true;
                            } else {
                                self.update_prompt_shown = true;
                                self.update_prompt_open = true;
                            }
                        }
                    }
                    Ok(None) => self.update_state = UpdateState::Idle,
                    Err(e) => self.update_state = UpdateState::Failed(e),
                },
                Msg::UpdateDownloaded { release, result } => match result {
                    Ok(path) => {
                        self.update_state = UpdateState::Installing;
                        match launch_update(&path) {
                            Ok(()) => {
                                ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                            }
                            Err(e) => {
                                self.update_state = UpdateState::Available(release);
                                error_dialog(crate::i18n::tr("Update could not be started"), &e);
                            }
                        }
                    }
                    Err(e) => {
                        self.update_state = UpdateState::Available(release);
                        error_dialog(crate::i18n::tr("Update download failed"), &e);
                    }
                },
            }
        }
    }
}

impl eframe::App for PusaApp {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let now = ui.input(|i| i.time);
        self.drain_messages(now, ui.ctx());
        // Widget rects are collected fresh every frame for the hint overlay;
        // rects of tabs or sections that are not painted this frame disappear
        // instead of highlighting stale positions.
        self.hint_rects.clear();
        self.sync_hints(now);
        // An update discovered at startup while the guided tour was running
        // asks for confirmation once the tour is over.
        if self.update_prompt_pending && !self.hints_active() {
            self.update_prompt_pending = false;
            if !self.update_prompt_shown {
                self.update_prompt_shown = true;
                self.update_prompt_open = true;
            }
        }
        if self.t1_busy || self.t2_busy || self.b3_busy || self.imp_busy || progress::any() {
            ui.ctx().request_repaint_after(Duration::from_millis(120));
        }
        // Wake up when the background scan finishes; the channel itself cannot
        // schedule a frame.
        if self.apps_loading || self.prot_scanning {
            ui.ctx().request_repaint_after(Duration::from_millis(150));
        }
        // The live monitor reports over the same channel, so keep the UI
        // polling at a low rate while it is running to show alerts promptly.
        if self.prot_monitor_on {
            ui.ctx().request_repaint_after(Duration::from_millis(500));
        }
        // Icon decoding runs on a worker; poll until the visible ones arrive.
        if !self.icon_pending.is_empty() {
            ui.ctx().request_repaint_after(Duration::from_millis(120));
        }
        if matches!(
            self.update_state,
            UpdateState::Checking | UpdateState::Downloading(_) | UpdateState::Installing
        ) {
            ui.ctx().request_repaint_after(Duration::from_millis(150));
        }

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
                self.switch_feature(Feature::Restore, now);
            } else {
                self.write_log(crate::i18n::tr(
                    "Ignored a dropped file: only .psbu backups open in PUSA.",
                ));
            }
        }

        let opened_at = *self.opened_at.get_or_insert(now);
        let open_t = if self.animations {
            (((now - opened_at) / OPEN_ANIM_SECS) as f32).clamp(0.0, 1.0)
        } else {
            1.0
        };
        let open_eased = ease_out_cubic(open_t);
        if open_t < 1.0 {
            ui.ctx().request_repaint();
        }

        egui::Panel::bottom("log_panel")
            .resizable(true)
            .default_size(190.0)
            .min_size(110.0)
            .show(ui, |ui| {
                // Keep the log text clear of the panel edges.
                egui::Frame::NONE
                    .inner_margin(egui::Margin {
                        left: 14,
                        right: 14,
                        top: 12,
                        bottom: 12,
                    })
                    .show(ui, |ui| {
                        // Pin the panel to the height it already has. The
                        // bottom panel grows to fit its contents, so without
                        // this clamp every new log line makes the panel taller
                        // and slides the Action buttons out from under the
                        // pointer.
                        let panel_h = ui.available_height();
                        ui.set_min_height(panel_h);
                        ui.set_max_height(panel_h);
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
                                                let log_response =
                                                    self.section_frame().show(ui, |ui| {
                                                        ui.label(
                                                            egui::RichText::new(crate::i18n::tr("Log"))
                                                                .strong()
                                                                .color(theme::heading_color(
                                                                    self.theme,
                                                                )),
                                                        );
                                                        // Only show progress bars that belong to the
                                                        // active tab, so a background capture never
                                                        // appears in another tab's log panel.
                                                        let jobs: Vec<_> = progress::snapshots()
                                                            .into_iter()
                                                            .filter(|job| {
                                                                progress_belongs_to(
                                                                    self.current,
                                                                    job.job,
                                                                )
                                                            })
                                                            .collect();
                                                        for job in &jobs {
                                                            let percent = (job.fraction * 100.0)
                                                                .round()
                                                                as i32;
                                                            let text = i18n::progress_text(
                                                                &i18n::progress_label(&job.label),
                                                                percent,
                                                                job.eta_secs,
                                                                job.fraction < 0.985,
                                                            );
                                                            ui.add(
                                                                egui::ProgressBar::new(
                                                                    job.fraction,
                                                                )
                                                                .desired_width(ui.available_width())
                                                                .text(text),
                                                            );
                                                        }
                                                        ui.add_space(if jobs.is_empty() {
                                                            2.0
                                                        } else {
                                                            6.0
                                                        });
                                                        let log_height = ui.available_height();
                                                        egui::ScrollArea::vertical()
                                                            .id_salt("log_scroll").animated(self.animations)
                                                            .auto_shrink([false, false])
                                                            .stick_to_bottom(true)
                                                            .max_height(log_height)
                                                            .show(ui, |ui| {
                                                                self.log_view(ui);
                                                            });
                                                    });
                                                self.hint_rects.insert(
                                                    HintKey::LogPanel,
                                                    log_response.response.rect,
                                                );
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
                                                    // The status note under the action buttons
                                                    // can grow to several wrapped lines (long
                                                    // backup paths). Keep the pane the same
                                                    // height as the log pane so it scrolls
                                                    // instead of stretching the bottom panel
                                                    // and moving the buttons under the
                                                    // pointer.
                                                    let pane_h = ui.available_height();
                                                    egui::ScrollArea::vertical()
                                                        .id_salt("action_scroll").animated(self.animations)
                                                        .auto_shrink([false, false])
                                                        .max_height(pane_h)
                                                        .show(ui, |ui| {
                                                            self.action_pane(ui);
                                                        });
                                                });
                                            },
                                        );
                                    });
                                },
                            );
                        });
                    });
                // Keep the panel at the height the user chose. Without this the
                // panel shrinks and grows with the log contents, which moves
                // the action buttons under the pointer while the log updates.
                ui.take_available_space();
            });

        egui::CentralPanel::default().show(ui, |ui| {
            // Drop the tab row below the top edge, then frame it so the tabs
            // read as the top bar in every theme.
            ui.add_space(14.0);
            let (strip_fill, strip_border) = theme::tab_strip_colors(self.theme);
            let strip_line = if self.theme == ThemeKind::Light {
                1.3
            } else {
                1.0
            };
            // Settings sits at the right end of the same row as the tabs. The
            // theme picker lives inside Settings, so nothing else shares it.
            const EDGE_INSET: f32 = 4.0;
            let strip_response = egui::Frame::new()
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
                    let strip_w = ui.available_width();
                    ui.set_min_width(strip_w);
                    // On a narrow window the long tab captions would run under
                    // Settings, so shorten them instead of wrapping the row.
                    // The tier depends only on the available width, never on
                    // hover, and tooltips keep the full caption available.
                    let tier = if strip_w < 640.0 {
                        2
                    } else if strip_w < 900.0 {
                        1
                    } else {
                        0
                    };
                    // Snapshot the visible order so a click can reorder the
                    // strip in the same frame without borrowing `self` twice.
                    let visible = self.visible_features();
                    let mut clicked_feature = None;
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = if tier > 0 { 5.0 } else { 8.0 };
                        ui.add_space(EDGE_INSET);
                        for (position, feature) in visible.iter().enumerate() {
                            let label = match tier {
                                2 => format!(" {}. {} ", position + 1, feature.mini_label()),
                                1 => format!(" {}. {} ", position + 1, feature.short_label()),
                                _ => format!(" {}. {} ", position + 1, feature.label()),
                            };
                            let selected = self.current == *feature;
                            let tab_response = animated_button(
                                ui,
                                true,
                                Some(selected),
                                egui::Button::selectable(
                                    selected,
                                    egui::RichText::new(label).strong(),
                                ),
                            )
                            .on_hover_text(feature.label());
                            self.hint_rects
                                .insert(HintKey::Tab(*feature), tab_response.rect);
                            if tab_response.clicked() {
                                clicked_feature = Some(*feature);
                            }
                        }
                        if let Some(feature) = clicked_feature {
                            self.switch_feature(feature, now);
                        }

                        // Settings keeps its place at the right edge of the tab
                        // row on every window width.
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            ui.add_space(EDGE_INSET);
                            self.settings_button(ui);
                        });
                    });
                });
            self.hint_rects
                .insert(HintKey::TabStrip, strip_response.response.rect);
            ui.add_space(6.0);
            ui.separator();
            self.update_banner(ui);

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
            let content_response = ui.scope(|ui| {
                ui.set_opacity(opacity);
                ui.with_visual_transform(
                    egui::emath::TSTransform::from_translation(offset),
                    |ui| match self.current {
                        Feature::UnpackPma => self.tab1(ui),
                        Feature::CaptureBackup => self.tab2(ui),
                        Feature::Restore => self.restore_tab(ui),
                        Feature::Leftovers => self.leftovers_tab(ui),
                        Feature::Autoruns => self.autoruns_tab(ui),
                        Feature::Protection => self.protection_tab(ui),
                    },
                );
            });
            self.hint_rects
                .insert(HintKey::Content, content_response.response.rect);
        });
        self.settings_window(ui.ctx());
        self.leftover_confirm_window(ui.ctx());
        self.autorun_detail_window(ui.ctx());
        self.protection_confirm_windows(ui.ctx());
        self.protection_inspect_windows(ui.ctx());
        self.update_prompt_window(ui.ctx());
        self.task_prompt_window(ui.ctx());
        self.hint_overlay(ui.ctx());
    }
}

impl Drop for PusaApp {
    fn drop(&mut self) {
        // Ask the behavioural monitor thread to leave its loop; the thread is
        // detached and checks the flag between short sleeps.
        self.prot_monitor_stop.store(true, Ordering::Relaxed);
    }
}

const OPEN_ANIM_SECS: f64 = 0.40;
const TAB_ANIM_SECS: f64 = 0.22;
/// Settings panel fade/slide duration; smooth at both ends.
const SETTINGS_ANIM_SECS: f32 = 0.20;
/// Height of one installed-application row before animation scaling.
const LIST_ROW_HEIGHT: f32 = 22.0;
/// The log panel shapes at most this many trailing lines; older output stays
/// in the log file and keeps long sessions responsive.
const MAX_LOG_LINES: usize = 800;

/// Tail of `text` covering at most `max_lines` lines, starting on a char
/// boundary and a line start.
fn visible_log(text: &str, max_lines: usize) -> &str {
    let mut seen = 0usize;
    for (index, ch) in text.char_indices().rev() {
        if ch == '\n' {
            seen += 1;
            if seen > max_lines {
                return &text[index + 1..];
            }
        }
    }
    text
}

/// Build the coloured, monospace layout used by the log panel.
fn log_job(
    text: &str,
    theme: ThemeKind,
    normal_color: egui::Color32,
    wrap_width: f32,
) -> egui::text::LayoutJob {
    let (error_color, warning_color) = if theme.is_dark() {
        (
            egui::Color32::from_rgb(255, 122, 122),
            egui::Color32::from_rgb(240, 192, 92),
        )
    } else {
        (
            egui::Color32::from_rgb(168, 32, 32),
            egui::Color32::from_rgb(138, 92, 0),
        )
    };
    let font = egui::FontId::monospace(12.0);
    let mut job = egui::text::LayoutJob::default();
    job.wrap.max_width = wrap_width;
    for (i, line) in text.lines().enumerate() {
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
        let color = match crate::i18n::log_level(line) {
            Some(crate::i18n::LogLevel::Error) => error_color,
            Some(crate::i18n::LogLevel::Warning) => warning_color,
            None => normal_color,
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
    job
}

fn ease_out_cubic(t: f32) -> f32 {
    1.0 - (1.0 - t).powi(3)
}

/// Visual weight of an animated button.
#[derive(Clone, Copy, PartialEq, Eq)]
enum ButtonEmphasis {
    /// Ordinary widget colours.
    Normal,
    /// Accent-filled call-to-action, used for the main action on each tab.
    Primary,
}

/// A button whose fill and outline fade between the idle, hovered and pressed
/// colours. egui switches widget colours instantly; on a slow machine that
/// flicker is easy to notice. The layout is never touched, so hovering does
/// not change the button size.
fn animated_button(
    ui: &mut egui::Ui,
    enabled: bool,
    selected: Option<bool>,
    button: egui::Button<'_>,
) -> egui::Response {
    animated_button_with(ui, enabled, selected, ButtonEmphasis::Normal, button)
}

/// Accent-filled button for the main action of the current tab. Its colour
/// differs from the ordinary buttons (Clear log, Refresh) so the user can tell
/// the primary action apart at a glance.
fn primary_button(ui: &mut egui::Ui, enabled: bool, label: impl Into<String>) -> egui::Response {
    let visuals = ui.visuals();
    // The bright accents of the dark themes need dark text; the darker accent
    // of the Light theme needs white text.
    let text_color = if visuals.dark_mode {
        visuals.extreme_bg_color
    } else {
        egui::Color32::WHITE
    };
    let button = egui::Button::new(egui::RichText::new(label.into()).strong().color(text_color));
    animated_button_with(ui, enabled, None, ButtonEmphasis::Primary, button)
}

fn animated_button_with(
    ui: &mut egui::Ui,
    enabled: bool,
    selected: Option<bool>,
    emphasis: ButtonEmphasis,
    button: egui::Button<'_>,
) -> egui::Response {
    let ctx = ui.ctx().clone();
    // `Button` will use exactly this id, so the previous frame's rectangle is
    // available even though the response only exists after layout.
    let id = ui.next_auto_id();
    let pointer = ctx.input(|i| i.pointer.hover_pos());
    let previous_rect = ctx.read_response(id).and_then(|response| {
        let rect = response.rect;
        (rect.is_positive() && rect.is_finite()).then_some(rect)
    });
    let hovered =
        enabled && pointer.is_some_and(|pos| previous_rect.is_some_and(|rect| rect.contains(pos)));
    let pressed = hovered && ctx.input(|i| i.pointer.primary_down());
    // With animations enabled this fades over `Style::animation_time` (0.2 s);
    // with animations disabled the zero animation time makes `animate_bool`
    // return the target immediately.
    let hover_t = if enabled {
        ctx.animate_bool(id.with("hover_fade"), hovered)
    } else {
        0.0
    };
    let press_t = if enabled {
        ctx.animate_bool(id.with("press_fade"), pressed)
    } else {
        0.0
    };

    let visuals = ui.visuals();
    let (fill, stroke) = match emphasis {
        ButtonEmphasis::Normal => {
            let selected = selected.unwrap_or(false);
            let idle = if selected {
                visuals.selection.bg_fill
            } else {
                visuals.widgets.inactive.weak_bg_fill
            };
            let hover = if selected {
                visuals
                    .selection
                    .bg_fill
                    .lerp_to_gamma(visuals.widgets.hovered.weak_bg_fill, 0.45)
            } else {
                visuals.widgets.hovered.weak_bg_fill
            };
            let active = if selected {
                visuals
                    .selection
                    .bg_fill
                    .lerp_to_gamma(visuals.widgets.active.weak_bg_fill, 0.6)
            } else {
                visuals.widgets.active.weak_bg_fill
            };
            let fill = idle
                .lerp_to_gamma(hover, hover_t)
                .lerp_to_gamma(active, press_t);
            let stroke = if selected {
                visuals.selection.stroke
            } else {
                // Keep the outline width constant (the idle width) and fade
                // only its colour. A width that grew on hover made egui lay
                // the button out wider mid-frame, pushing every neighbouring
                // tab sideways.
                let idle = visuals.widgets.inactive.bg_stroke;
                let hovered = visuals.widgets.hovered.bg_stroke;
                egui::Stroke::new(
                    idle.width.max(1.0),
                    idle.color.lerp_to_gamma(hovered.color, hover_t),
                )
            };
            (fill, stroke)
        }
        ButtonEmphasis::Primary => {
            // The accent colour is stored as `hyperlink_color` by `theme::apply`.
            let accent = visuals.hyperlink_color;
            let idle = if enabled {
                accent
            } else {
                accent.gamma_multiply(0.45)
            };
            let hover = accent.lerp_to_gamma(egui::Color32::WHITE, 0.16);
            let active = accent.lerp_to_gamma(egui::Color32::BLACK, 0.16);
            let fill = if enabled {
                idle.lerp_to_gamma(hover, hover_t)
                    .lerp_to_gamma(active, press_t)
            } else {
                idle
            };
            let outline = accent.lerp_to_gamma(egui::Color32::BLACK, 0.3);
            let stroke =
                egui::Stroke::new(visuals.widgets.inactive.bg_stroke.width.max(1.0), outline);
            (fill, stroke)
        }
    };

    ui.add_enabled(enabled, button.fill(fill).stroke(stroke))
}

/// Stable identity for an application icon. Row indices change after every
/// refresh, so the cache is keyed by the source icon and the app location.
fn app_icon_key(app: &AppInfo) -> String {
    format!(
        "{}\u{1f}{}\u{1f}{}",
        app.display_icon, app.name, app.install_location
    )
}

/// Decode one application icon on the icon worker thread and return a small
/// bitmap that is ready to upload. Icons are drawn at 16 px; keeping the
/// original 256 px bitmap wastes GPU memory and makes scrolling slow on weak
/// machines.
fn load_icon_image(app: &AppInfo, log: &Log) -> Option<egui::ColorImage> {
    let path = icon::extract_app_icon(&app.display_icon, Some(app), log)?;
    let img = image::open(&path).ok()?;
    const ICON_PX: u32 = 32;
    let img = if img.width() > ICON_PX || img.height() > ICON_PX {
        img.resize(ICON_PX, ICON_PX, image::imageops::FilterType::Triangle)
    } else {
        img
    };
    let rgba = img.to_rgba8();
    let size = [rgba.width() as usize, rgba.height() as usize];
    Some(egui::ColorImage::from_rgba_unmultiplied(
        size,
        rgba.as_raw(),
    ))
}

/// Largest char boundary at or below `index`.
/// Whether a progress job belongs in the log panel of the given feature.
fn progress_belongs_to(feature: Feature, job: &str) -> bool {
    match feature {
        Feature::UnpackPma => job == "repack",
        Feature::CaptureBackup => matches!(job, "capture" | "backup"),
        Feature::Restore => job == "restore",
        Feature::Leftovers | Feature::Autoruns | Feature::Protection => false,
    }
}

/// Step-by-step remediation advice shown in the Protection tab when the user
/// asks what to do after a detection.
const REMEDIATION_STEPS: &[&str] = &[
    "Disconnect this PC from the internet (Wi-Fi and cable) so malware cannot download more payloads, receive commands or send stolen data.",
    "Quarantine or delete every High-risk finding on the Protection tab. Quarantine is reversible; Delete removes the file permanently. Files in use are scheduled for deletion at the next restart.",
    "Restart Windows, then run a Quick scan again. A file scheduled for deletion disappears at boot; if a finding comes back, something is recreating it, so also remove the matching entry on the Autoruns tab.",
    "Review the Autoruns tab (Run/RunOnce, Startup folder, scheduled tasks, services) and remove entries you did not create. Real-time alerts with automatic blocking already remove the source when possible.",
    "Run a full scan with Microsoft Defender (Windows Security > Virus & threat protection > Scan options > Full scan). PUSA complements Defender with local heuristics; it does not replace it.",
    "If a file cannot be deleted or keeps coming back, restart in Safe Mode (Settings > System > Recovery > Restart now > Troubleshoot > Advanced options > Startup Settings > Restart > press 4 or 5), delete the file manually from its folder, then start Windows normally and rescan.",
    "After cleaning, change the passwords of important accounts (email, bank, social media) from another trusted device, because keyloggers and stealers may have captured credentials.",
    "Scan removable drives and check that no unknown programs were installed in Settings > Apps. If personal data was exposed, contact your bank or employer as appropriate.",
];

/// Severity colour used by the Protection tab for findings, alerts and
/// quarantine rows.
fn severity_color(severity: Severity, dark: bool) -> egui::Color32 {
    match severity {
        Severity::Low => {
            if dark {
                egui::Color32::from_rgb(176, 190, 214)
            } else {
                egui::Color32::from_rgb(70, 82, 100)
            }
        }
        Severity::Medium => {
            if dark {
                egui::Color32::from_rgb(240, 192, 92)
            } else {
                egui::Color32::from_rgb(138, 92, 0)
            }
        }
        Severity::High => {
            if dark {
                egui::Color32::from_rgb(255, 122, 122)
            } else {
                egui::Color32::from_rgb(168, 32, 32)
            }
        }
    }
}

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

/// A fixed-width, left-aligned, single-line table cell. egui's `add_sized`
/// centres label text, which made headers and rows sit in different columns.
fn table_cell(ui: &mut egui::Ui, width: f32, height: f32, text: egui::RichText) -> egui::Response {
    ui.allocate_ui_with_layout(
        egui::vec2(width, height),
        egui::Layout::left_to_right(egui::Align::Center),
        |ui| {
            // Without `set_min_size` egui shrinks the cell to the label's own
            // width, which misaligned the columns.
            ui.set_min_size(egui::vec2(width, height));
            ui.add(egui::Label::new(text).truncate())
        },
    )
    .inner
}

/// Colour used for heuristic autostart risk labels. Trusted entries use the
/// theme heading colour, "review" entries amber, and high indicators red.
fn autorun_risk_color(risk: AutorunRisk, dark: bool) -> egui::Color32 {
    match risk {
        AutorunRisk::Trusted => {
            if dark {
                egui::Color32::from_rgb(142, 207, 155)
            } else {
                egui::Color32::from_rgb(28, 110, 62)
            }
        }
        AutorunRisk::Low => {
            if dark {
                egui::Color32::from_rgb(176, 190, 214)
            } else {
                egui::Color32::from_rgb(70, 82, 100)
            }
        }
        AutorunRisk::Review => {
            if dark {
                egui::Color32::from_rgb(240, 192, 92)
            } else {
                egui::Color32::from_rgb(138, 92, 0)
            }
        }
        AutorunRisk::High => {
            if dark {
                egui::Color32::from_rgb(255, 122, 122)
            } else {
                egui::Color32::from_rgb(168, 32, 32)
            }
        }
    }
}

/// Open the item's folder in File Explorer or its key in Registry Editor.
fn open_trace_location(trace: &AppTrace) -> Result<(), String> {
    match trace.kind {
        TraceKind::AppData => shell_open::open_explorer(Path::new(&trace.location)),
        TraceKind::Registry | TraceKind::Service => shell_open::open_registry_key(&trace.location),
    }
}

/// Open the executable/file an autostart entry starts, falling back to the
/// registry key (Run/Service) or task XML when no file on disk is known.
fn open_autorun_location(entry: &AutorunEntry) -> Result<(), String> {
    if let Some(target) = entry.target.as_deref().filter(|t| !t.trim().is_empty()) {
        let path = Path::new(target);
        if path.exists() {
            return shell_open::open_explorer(path);
        }
        if let Some(parent) = path.parent().filter(|p| p.is_dir()) {
            return shell_open::open_explorer(parent);
        }
    }
    if entry.location.starts_with("HKCU\\") || entry.location.starts_with("HKLM\\") {
        return shell_open::open_registry_key(&entry.location);
    }
    if let Ok(root) = std::env::var("SystemRoot") {
        if !root.trim().is_empty() {
            let task = Path::new(&root)
                .join("System32")
                .join("Tasks")
                .join(entry.location.trim_start_matches('\\'));
            if task.exists() {
                return shell_open::open_explorer(&task);
            }
        }
    }
    Err(crate::i18n::trf(
        "No file location found for {}",
        &[&entry.name],
    ))
}

/// Launch the downloaded update setup silently with `/S` and install it over
/// the folder that holds the running PUSA executable. The setup closes the
/// running application before replacing its files.
fn launch_update(setup: &Path) -> Result<(), String> {
    use std::os::windows::process::CommandExt;
    const DETACHED_PROCESS: u32 = 0x0000_0008;
    let exe = std::env::current_exe().map_err(|e| {
        crate::i18n::trf(
            "Cannot locate the running PUSA executable: {}",
            &[&e.to_string()],
        )
    })?;
    let dir = exe
        .parent()
        .ok_or_else(|| crate::i18n::tr("Cannot determine the PUSA install folder").to_string())?;
    std::process::Command::new(setup)
        .arg("/S")
        .arg(format!("/D={}", dir.display()))
        .arg("--relaunch")
        .creation_flags(DETACHED_PROCESS)
        .spawn()
        .map(|_| ())
        .map_err(|e| {
            crate::i18n::trf(
                "Cannot start {}: {}",
                &[&setup.display().to_string(), &e.to_string()],
            )
        })
}

fn desktop_dir() -> String {
    std::env::var("USERPROFILE")
        .map(|p| format!(r"{}\Desktop", p))
        .unwrap_or_else(|_| r"C:\Users\Public\Desktop".to_string())
}

/// Default backup name inside `dir`. The time is included so backups made on
/// the same day do not start from the same path; the save path is made unique
/// again when the backup is created.
fn default_backup_path_in(dir: &str) -> String {
    let dir = dir.trim().trim_end_matches(['\\', '/']);
    let dir = if dir.is_empty() {
        desktop_dir()
    } else {
        dir.to_string()
    };
    format!(
        "{}\\PUSA-backup-{}.{}",
        dir,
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
    if app.is_store {
        let package = app.package_name.to_lowercase();
        const STORE_SYSTEM_EXACT: &[&str] = &[
            "microsoft.windowsstore",
            "microsoft.storepurchaseapp",
            "microsoft.startexperiencesapp",
            "microsoft.desktopappinstaller",
            "microsoft.sechealthui",
            "microsoft.applicationcompatibilityenhancements",
            "microsoft.widgetsplatformruntime",
        ];
        if STORE_SYSTEM_EXACT.contains(&package.as_str())
            || package.starts_with("microsoft.winget.")
            || package.starts_with("microsoftcorporationii.winappruntime")
            || package.starts_with("microsoft.languageexperiencepack")
            || package.ends_with("videoextension")
            || package.ends_with("videoextensions")
            || package.ends_with("imageextension")
            || package.ends_with("imageextensions")
            || package.ends_with("mediaextensions")
        {
            return true;
        }
    }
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
    fn store_system_components_are_hidden_but_real_store_apps_survive() {
        let store = |name: &str, package: &str| AppInfo {
            name: name.to_string(),
            package_name: package.to_string(),
            is_store: true,
            ..Default::default()
        };
        for (name, package) in [
            ("Microsoft Store", "Microsoft.WindowsStore"),
            ("HEVC Video Extensions", "Microsoft.HEVCVideoExtension"),
            ("AV1 Video Extension", "Microsoft.AV1VideoExtension"),
            ("Web Media Extensions", "Microsoft.WebMediaExtensions"),
            (
                "WinAppRuntime.Main.1.8",
                "MicrosoftCorporationII.WinAppRuntime.Main.1.8",
            ),
            ("Windows Package Manager Source", "Microsoft.Winget.Source"),
            (
                "Azərbaycan dilində Lokal Təcrübə Paketi",
                "Microsoft.LanguageExperiencePackaz-Latn-AZ",
            ),
        ] {
            assert!(is_system_dependency(&store(name, package)), "{name}");
        }
        let calculator = store("Windows Calculator", "Microsoft.WindowsCalculator");
        assert!(!is_system_dependency(&calculator));
        let whatsapp = store("WhatsApp", "5319275A.WhatsAppDesktop");
        assert!(!is_system_dependency(&whatsapp));
        let okular = store("Okular", "KDEe.V.Okular");
        assert!(!is_system_dependency(&okular));
    }

    #[test]
    fn short_tokens_use_word_boundaries() {
        assert!(!is_system_dependency(&app("Thrustmaster Control Panel")));
        assert!(!is_system_dependency(&app("JavaScript IDE")));
    }

    #[test]
    fn adaptive_order_sorts_by_main_action_usage_and_breaks_ties_manually() {
        let order = Feature::ALL.to_vec();
        let hidden = [false; FEATURE_COUNT];
        let mut usage = [0u64; FEATURE_COUNT];
        usage[Feature::Leftovers.index()] = 7;
        usage[Feature::Autoruns.index()] = 3;
        usage[Feature::Restore.index()] = 3;

        let visible = PusaApp::order_visible_tabs(&order, &hidden, true, &usage);
        assert_eq!(
            visible,
            vec![
                Feature::Leftovers,
                Feature::Restore,
                Feature::Autoruns,
                Feature::UnpackPma,
                Feature::CaptureBackup,
                Feature::Protection,
            ]
        );

        // Turning adaptive ordering off restores the manual order.
        let manual = PusaApp::order_visible_tabs(&order, &hidden, false, &usage);
        assert_eq!(manual, order);
    }

    #[test]
    fn adaptive_order_skips_hidden_tabs_and_keeps_one_tab_visible() {
        let order = Feature::ALL.to_vec();
        let mut hidden = [false; FEATURE_COUNT];
        hidden[Feature::Leftovers.index()] = true;
        let mut usage = [0u64; FEATURE_COUNT];
        usage[Feature::Leftovers.index()] = 99;
        let visible = PusaApp::order_visible_tabs(&order, &hidden, true, &usage);
        assert!(!visible.contains(&Feature::Leftovers));

        let all_hidden = [true; FEATURE_COUNT];
        let fallback = PusaApp::order_visible_tabs(&order, &all_hidden, true, &usage);
        assert_eq!(fallback, vec![Feature::CaptureBackup]);
    }

    #[test]
    fn switching_tabs_preserves_each_tabs_log_buffer() {
        let mut logs: [String; FEATURE_COUNT] = std::array::from_fn(|_| String::new());
        logs[Feature::CaptureBackup.index()] = "capture line\n".to_string();
        logs[Feature::Autoruns.index()] = "older autorun line\n".to_string();

        let loaded = switch_log_buffers(&mut logs, Feature::CaptureBackup, Feature::Autoruns);
        assert_eq!(loaded, "older autorun line\n");
        assert_eq!(logs[Feature::CaptureBackup.index()], "capture line\n");
        assert_eq!(logs[Feature::Autoruns.index()], "older autorun line\n");

        // Returning to the previous tab rebuilds its saved output.
        let loaded = switch_log_buffers(&mut logs, Feature::Autoruns, Feature::CaptureBackup);
        assert_eq!(loaded, "capture line\n");
        assert_eq!(logs[Feature::Autoruns.index()], "older autorun line\n");

        // Output written for the entered tab while it was in the background
        // is still shown when the user switches to it.
        logs[Feature::Restore.index()] = "background restore\n".to_string();
        let loaded = switch_log_buffers(&mut logs, Feature::CaptureBackup, Feature::Restore);
        assert_eq!(loaded, "background restore\n");
    }

    #[test]
    fn default_tab_order_puts_capture_first_and_unpack_last() {
        assert_eq!(settings::DEFAULT_TAB_ORDER.first(), Some(&"capture"));
        assert_eq!(settings::DEFAULT_TAB_ORDER.last(), Some(&"unpack"));
        assert!(settings::DEFAULT_TAB_ORDER.contains(&"protection"));
        assert_eq!(settings::DEFAULT_TAB_ORDER.len(), FEATURE_COUNT);
        for key in settings::DEFAULT_TAB_ORDER {
            assert!(Feature::from_key(key).is_some(), "unknown key {key}");
        }
    }

    #[test]
    fn sub_tab_animation_fades_and_slides_then_settles() {
        let ctx = egui::Context::default();
        let mut anim = SwapAnim::IDLE;
        anim.trigger(true, 10.0, -1.0);
        let (opacity, offset) = anim.sample(&ctx, true, 10.0);
        assert_eq!(opacity, 0.0);
        assert_eq!(offset, egui::vec2(-18.0, 0.0));

        let (opacity, offset) = anim.sample(&ctx, true, 10.11);
        assert!(opacity > 0.8 && opacity < 1.0, "{opacity}");
        assert!(offset.x < 0.0 && offset.x > -18.0, "{offset:?}");

        let (opacity, offset) = anim.sample(&ctx, true, 10.22);
        assert_eq!((opacity, offset), (1.0, egui::Vec2::ZERO));
        assert!(anim.start.is_none());
    }

    #[test]
    fn sub_tab_animation_is_instant_with_animations_off() {
        let ctx = egui::Context::default();
        let mut anim = SwapAnim::IDLE;
        anim.trigger(false, 10.0, 1.0);
        assert_eq!(anim.sample(&ctx, false, 10.0), (1.0, egui::Vec2::ZERO));

        // Turning animations off mid-transition snaps the pane immediately.
        anim.trigger(true, 10.0, 1.0);
        anim.finish();
        assert_eq!(anim.sample(&ctx, false, 10.01), (1.0, egui::Vec2::ZERO));
    }

    #[test]
    fn leftover_filters_have_a_display_order_for_slide_direction() {
        assert!(TraceFilter::Leftovers.order() < TraceFilter::Installed.order());
        assert!(TraceFilter::Installed.order() < TraceFilter::All.order());
    }

    #[test]
    fn action_status_wraps_full_text_in_narrow_pane() {
        let ctx = egui::Context::default();
        ctx.set_pixels_per_point(1.0);
        theme::apply(&ctx, ThemeKind::Light);
        let mut output = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(860.0, 700.0),
                )),
                ..Default::default()
            },
            |ui| {
                ui.set_width(224.0);
                PusaApp::action_status(
                    ui,
                    "0 leftover(s): 0 registry key(s), 0 AppData folder(s), 0 service(s)."
                        .to_string(),
                );
            },
        );
        fn collect(shape: &egui::Shape, out: &mut Vec<(String, f32, usize)>) {
            match shape {
                egui::Shape::Text(text) => out.push((
                    text.galley.job.text.clone(),
                    text.galley.size().y,
                    text.galley.rows.len(),
                )),
                egui::Shape::Vec(shapes) => {
                    for shape in shapes {
                        collect(shape, out);
                    }
                }
                _ => {}
            }
        }
        let mut texts = Vec::new();
        for clipped in &output.shapes {
            collect(&clipped.shape, &mut texts);
        }
        output.textures_delta.clear();
        assert_eq!(texts.len(), 1, "{texts:?}");
        assert!(
            texts[0].1 > 20.0,
            "status stayed a single truncated line: {texts:?}"
        );
        assert!(texts[0].2 >= 2, "status did not wrap: {texts:?}");
    }

    #[test]
    fn segoe_button_labels_are_visually_centered() {
        if !Path::new(r"C:\Windows\Fonts\segoeui.ttf").is_file() {
            return;
        }
        let ctx = egui::Context::default();
        ctx.set_pixels_per_point(1.0);
        install_segoe_ui_fonts(&ctx);
        theme::apply(&ctx, ThemeKind::Light);
        let mut rects: Vec<(String, egui::Rect)> = Vec::new();
        let mut output = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(800.0, 600.0),
                )),
                ..Default::default()
            },
            |ui| {
                let small = ui.add_sized(
                    [98.0, 22.0],
                    egui::Button::new(egui::RichText::new("Yerini").small()),
                );
                rects.push(("Yerini".to_string(), small.rect));
                let body = animated_button(ui, true, None, egui::Button::new("Select all"));
                rects.push(("Select all".to_string(), body.rect));
            },
        );

        fn collect(shape: &egui::Shape, out: &mut Vec<(String, egui::Rect)>) {
            match shape {
                egui::Shape::Text(text) => out.push((
                    text.galley.job.text.clone(),
                    text.galley.mesh_bounds.translate(text.pos.to_vec2()),
                )),
                egui::Shape::Vec(shapes) => {
                    for shape in shapes {
                        collect(shape, out);
                    }
                }
                _ => {}
            }
        }
        let mut texts: Vec<(String, egui::Rect)> = Vec::new();
        for clipped in &output.shapes {
            collect(&clipped.shape, &mut texts);
        }
        output.textures_delta.clear();
        for (label, rect) in &rects {
            let candidates: Vec<&(String, egui::Rect)> =
                texts.iter().filter(|(text, _)| text == label).collect();
            assert_eq!(candidates.len(), 1, "{label}");
            let ink = candidates[0].1;
            let dx = ink.center().x - rect.center().x;
            let dy = ink.center().y - rect.center().y;
            assert!(
                dx.abs() <= 0.75,
                "{label}: horizontal label offset {dx} (rect {rect:?}, ink {ink:?})"
            );
            assert!(
                dy.abs() <= 0.6,
                "{label}: vertical label offset {dy} (rect {rect:?}, ink {ink:?})"
            );
        }
    }
}

fn error_dialog(title: &str, text: &str) {
    let text = crate::i18n::tr_generated(text);
    let _ = rfd::MessageDialog::new()
        .set_level(rfd::MessageLevel::Error)
        .set_title(title)
        .set_description(&text)
        .show();
}
