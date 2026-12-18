//! Registry and AppData audit.
//!
//! Enumerates uninstall entries, the top-level software registry keys and the
//! top-level folders under the user's AppData locations. Every item is matched
//! against the applications Windows still lists as installed, so the GUI can
//! show what belongs to an installed application and what is left behind after
//! an application was uninstalled.
//!
//! Deletion only runs on items explicitly marked `Leftover` and `cleanable`,
//! and the GUI asks for confirmation before calling [`clean`]. Windows and
//! hardware-vendor keys/folders are marked `Protected` and never offered for
//! cleanup.

use std::collections::{HashMap, HashSet};
use std::env;
use std::fs;
use std::path::{Path, PathBuf};

use winreg::enums::*;
use winreg::RegKey;
use winreg::HKEY;

use crate::capture::{self, AppInfo};
use crate::core::Log;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TraceKind {
    Registry,
    AppData,
}

impl TraceKind {
    pub fn label(self) -> &'static str {
        match self {
            TraceKind::Registry => "Registry",
            TraceKind::AppData => "AppData",
        }
    }

    pub fn key(self) -> &'static str {
        match self {
            TraceKind::Registry => "reg",
            TraceKind::AppData => "appdata",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TraceStatus {
    Installed,
    Leftover,
    Protected,
}

impl TraceStatus {
    pub fn label(self) -> &'static str {
        match self {
            TraceStatus::Installed => "Installed",
            TraceStatus::Leftover => "Leftover",
            TraceStatus::Protected => "Protected",
        }
    }
}

#[derive(Clone, Debug)]
pub struct AppTrace {
    pub kind: TraceKind,
    pub status: TraceStatus,
    /// Installed application matched to this item, or the item's own name.
    pub app: String,
    /// Full filesystem path or registry path.
    pub location: String,
    /// Short location label shown next to the item (Roaming, Local, HKCU...).
    pub group: String,
    pub cleanable: bool,
}

impl AppTrace {
    pub fn key(&self) -> String {
        format!("{}|{}", self.kind.key(), self.location.to_lowercase())
    }
}

#[derive(Clone, Debug, Default)]
pub struct Report {
    pub traces: Vec<AppTrace>,
    pub installed: usize,
    pub leftovers: usize,
    pub leftover_registry: usize,
    pub leftover_appdata: usize,
    pub protected: usize,
}

pub fn leftover_count(traces: &[AppTrace]) -> usize {
    traces.iter().filter(|t| t.cleanable).count()
}

// ------------------------------------------------------------ normalisation

/// Lower-case alphanumeric form used to compare application, folder and key
/// names.
pub fn normalize(text: &str) -> String {
    text.chars()
        .filter(|c| c.is_alphanumeric())
        .flat_map(char::to_lowercase)
        .collect()
}

fn words(text: &str) -> Vec<String> {
    text.split(|c: char| !c.is_alphanumeric())
        .map(normalize)
        .filter(|w| {
            w.len() >= 3
                && !w.chars().all(|c| c.is_ascii_digit())
                && !GENERIC_WORDS.contains(&w.as_str())
        })
        .collect()
}

/// Words too generic to identify an application on their own.
const GENERIC_WORDS: &[&str] = &[
    "microsoft",
    "windows",
    "corporation",
    "company",
    "software",
    "application",
    "applications",
    "desktop",
    "version",
    "update",
    "updater",
    "installer",
    "setup",
    "program",
    "programs",
    "files",
    "edition",
    "release",
    "professional",
    "premium",
    "standard",
    "client",
    "service",
    "services",
    "driver",
    "drivers",
    "runtime",
    "framework",
    "redistributable",
    "enterprise",
    "community",
    "system",
    "component",
    "components",
    "library",
    "libraries",
    "tools",
    "suite",
    "studio",
    "player",
    "manager",
    "control",
    "center",
    "centre",
    "store",
    "plus",
    "free",
    "trial",
    "beta",
    "alpha",
    "preview",
    "online",
    "cloud",
    "mobile",
    "network",
    "security",
    "antivirus",
    "utility",
    "utilities",
    "editor",
    "viewer",
    "browser",
    "office",
    "point",
    "media",
    "video",
    "audio",
    "music",
    "photo",
    "photos",
    "image",
    "images",
    "games",
    "game",
    "launcher",
    "helper",
    "assistant",
    "support",
    "agent",
    "monitor",
    "creator",
    "builder",
    "calendar",
    "mail",
    "notes",
    "chat",
    "code",
    "codec",
    "codecs",
    "the",
    "and",
    "for",
    "from",
    "with",
    "inc",
    "ltd",
    "llc",
    "gmbh",
    "corp",
    "limited",
    "development",
    "developer",
    "developers",
    "foundation",
    "project",
    "projects",
    "technologies",
    "technology",
    "tech",
    "labs",
    "group",
    "team",
    "international",
    "global",
    "solutions",
    "digital",
    "networks",
    "communications",
    "products",
    "product",
    "ventures",
    "holdings",
    "industries",
    "systems",
    "consulting",
    "open",
    "source",
];

/// Hardware and PC-vendor names. Registry keys and AppData folders belonging
/// to these vendors are protected in both views.
const VENDORS: &[&str] = &[
    "intel",
    "nvidia",
    "amd",
    "advancedmicrodevices",
    "realtek",
    "creative",
    "soundblaster",
    "logitech",
    "razer",
    "corsair",
    "synaptics",
    "elan",
    "alps",
    "dell",
    "hewlettpackard",
    "hewlett",
    "packard",
    "hp",
    "lenovo",
    "asus",
    "acer",
    "samsung",
    "toshiba",
    "xiaomi",
    "huawei",
    "msi",
    "microstar",
    "gigabyte",
    "asrock",
    "evga",
    "zotac",
    "sapphire",
    "kingston",
    "sandisk",
    "seagate",
    "liteon",
    "tplink",
    "dlink",
    "netgear",
    "linksys",
    "vmware",
    "virtualbox",
    "qualcomm",
    "broadcom",
    "atheros",
    "marvell",
    "ricoh",
    "canon",
    "epson",
    "brother",
    "xerox",
];

/// Windows/hardware-vendor registry keys that must never be deleted as an
/// application leftover.
const PROTECTED_KEYS: &[&str] = &[
    "microsoft",
    "windows",
    "classes",
    "clients",
    "client",
    "policies",
    "registeredapplications",
    "currentversion",
    "wow6432node",
    "odbc",
    "secure",
    "schedule",
    "cryptography",
    "telephony",
    "defaultuserenvironment",
    "syncintegrationclients",
    "improviders",
    "asio",
    "khronos",
    "flexlmlicensemanager",
    "macrovision",
    "mozillaplugins",
    "jremetrics",
    "netscape",
    "openssh",
    "edge",
    "wine",
    "oem",
    "partner",
    "volatile",
    "sun",
    "java",
    "javasoft",
    "pusa",
    "pickussomeapp",
    "pickmeapp",
    "oracle",
];

/// AppData folders owned by Windows, drivers or well-known toolchains that
/// must never be deleted. Junction names from the Windows XP era are included
/// because they point at other profile folders.
const PROTECTED_APPDATA: &[&str] = &[
    "microsoft",
    "packages",
    "temp",
    "tmp",
    "programs",
    "windows",
    "d3dscache",
    "connecteddevicesplatform",
    "comms",
    "elevateddiagnostics",
    "fontcache",
    "grouppolicy",
    "iconcache",
    "maps",
    "publishers",
    "virtualstore",
    "wer",
    "shellexperiences",
    "speech",
    "tokenbroker",
    "unistore",
    "crashdumps",
    "placeholdertilelogofolder",
    "pusa",
    "pickussomeapp",
    "pickmeapp",
    "applicationdata",
    "history",
    "temporaryinternetfiles",
    "inetcache",
    "inetcookies",
    "desktop",
    "documents",
    "downloads",
    "favorites",
    "links",
    "netcache",
    "recent",
    "sendto",
    "startmenu",
    "templates",
    "cookies",
    "local",
    "locallow",
    "roaming",
    // Developer toolchains and shared caches that do not belong to one app.
    "npm",
    "npmcache",
    "pip",
    "uv",
    "matplotlib",
    "wsl",
    "squirreltemp",
    "peerdistrepub",
    "toastnotificationmanagercompat",
    "cache",
    "caches",
    "logs",
    "backup",
    "backups",
    "cef",
    "sentry",
    "winawdl",
    "voiceaccess",
    "sun",
    "java",
    "javasoft",
];

pub fn is_protected_registry_name(name: &str) -> bool {
    is_protected(name, PROTECTED_KEYS) || is_vendor(name)
}

pub fn is_protected_appdata_name(name: &str) -> bool {
    is_protected(name, PROTECTED_APPDATA) || is_vendor(name)
}

fn is_vendor(name: &str) -> bool {
    let n = normalize(name);
    if n.is_empty() {
        return false;
    }
    if VENDORS.contains(&n.as_str()) {
        return true;
    }
    if name
        .split(|c: char| !c.is_alphanumeric())
        .map(normalize)
        .any(|word| !word.is_empty() && VENDORS.contains(&word.as_str()))
    {
        return true;
    }
    // Compound names like `ASUSHitManager` or `XiaomiMi` start with the
    // vendor name; only names of four or more letters are used as prefixes so
    // short ones (`hp`, `amd`) do not catch unrelated folders.
    VENDORS
        .iter()
        .any(|vendor| vendor.len() >= 4 && n.starts_with(vendor))
}

/// True when the whole name or any of its words is on the protected list, so
/// both `NVIDIA` and `NVIDIA Corporation` stay protected.
fn is_protected(name: &str, list: &[&str]) -> bool {
    let n = normalize(name);
    if n.is_empty() {
        return false;
    }
    if list.contains(&n.as_str()) {
        return true;
    }
    name.split(|c: char| !c.is_alphanumeric())
        .map(normalize)
        .any(|word| !word.is_empty() && list.contains(&word.as_str()))
}

// ----------------------------------------------------------- installed index

#[derive(Default)]
struct InstalledIndex {
    exact: HashMap<String, String>,
    /// `(token, application name, weight)`. Tokens from the application name
    /// and install folder are stronger evidence than a token taken from the
    /// publisher, so `Google` prefers `Google Drive` over an unrelated Google
    /// SDK whose publisher is also Google.
    tokens: Vec<(String, String, u8)>,
    apps: Vec<AppInfo>,
}

fn exe_from_command(command: &str) -> Option<PathBuf> {
    let trimmed = command.trim();
    if trimmed.is_empty() {
        return None;
    }
    let expanded = core_expand(trimmed);
    let expanded = expanded.trim();
    let exe = if let Some(rest) = expanded.strip_prefix('"') {
        rest.split('"').next().unwrap_or(rest).to_string()
    } else if Path::new(expanded).is_file() {
        // DisplayIcon and UninstallString are often unquoted even when the
        // path contains spaces (`C:\Program Files\Google\...`). Treating the
        // first whitespace-separated token as the path would reduce it to
        // `C:\Program` and incorrectly mark a live application as a leftover.
        expanded.to_string()
    } else {
        let lower = expanded.to_ascii_lowercase();
        let mut found = None;
        for extension in [".exe", ".com", ".bat", ".cmd", ".msi", ".sys"] {
            if let Some(pos) = lower.find(extension) {
                let end = pos + extension.len();
                let candidate = expanded[..end].trim().trim_matches('"');
                if !candidate.is_empty() {
                    found = Some(candidate.to_string());
                    break;
                }
            }
        }
        found.unwrap_or_else(|| {
            expanded
                .split_whitespace()
                .next()
                .unwrap_or(expanded)
                .to_string()
        })
    };
    let exe = exe.trim().trim_end_matches(',');
    if exe.is_empty() {
        None
    } else {
        Some(PathBuf::from(exe))
    }
}

fn core_expand(text: &str) -> String {
    crate::core::expand_env_vars(text)
}

fn display_icon_executable(icon: &str) -> Option<PathBuf> {
    let trimmed = icon.trim();
    if trimmed.is_empty() || trimmed.starts_with('@') {
        return None;
    }
    let without_index = if let Some(pos) = trimmed.rfind(',') {
        // Only cut a trailing ",0" / ",-123" resource index.
        let tail = trimmed[pos + 1..].trim();
        if !tail.is_empty() && tail.parse::<i32>().is_ok() {
            &trimmed[..pos]
        } else {
            trimmed
        }
    } else {
        trimmed
    };
    exe_from_command(without_index)
}

/// Whether Windows still has this uninstall entry's application on disk.
pub fn app_is_installed(app: &AppInfo) -> bool {
    if app.system_component {
        return true;
    }
    let location = app.install_location.trim().trim_matches('"');
    if !location.is_empty() {
        let path = Path::new(location);
        if path.is_dir() || path.is_file() {
            return true;
        }
    }
    if let Some(exe) = display_icon_executable(&app.display_icon) {
        if exe.is_file() {
            return true;
        }
    }
    let uninstall = app.uninstall_string.to_lowercase();
    if uninstall.contains("msiexec") {
        return true;
    }
    if let Some(exe) = exe_from_command(&app.uninstall_string) {
        if exe.is_file() {
            return true;
        }
    }
    // Keep entries that a Windows installer product still owns.
    if let Some(exe) = display_icon_executable(&app.install_location) {
        if exe.is_file() {
            return true;
        }
    }
    false
}

impl InstalledIndex {
    fn build(apps: &[AppInfo]) -> Self {
        let mut index = InstalledIndex::default();
        for app in apps {
            if !app_is_installed(app) || app.system_component {
                continue;
            }
            index.apps.push(app.clone());
            let name = app.name.trim();
            let app_norm = normalize(name);
            if app_norm.is_empty() {
                continue;
            }
            index
                .exact
                .entry(app_norm.clone())
                .or_insert_with(|| name.to_string());

            let mut add_tokens = |text: &str, weight: u8| {
                for token in words(text) {
                    index.tokens.push((token, name.to_string(), weight));
                }
            };
            add_tokens(name, 3);
            add_tokens(&app.publisher, 1);
            if let Some(folder) = Path::new(app.install_location.trim().trim_matches('"'))
                .file_name()
                .and_then(|n| n.to_str())
            {
                let token = normalize(folder);
                if token.len() >= 3 && !GENERIC_WORDS.contains(&token.as_str()) {
                    index.tokens.push((token, name.to_string(), 2));
                }
            }
            for command in [&app.display_icon, &app.uninstall_string] {
                let exe = if command == &app.display_icon {
                    display_icon_executable(command)
                } else {
                    exe_from_command(command)
                };
                if let Some(stem) = exe
                    .as_ref()
                    .and_then(|p| p.file_stem())
                    .and_then(|s| s.to_str())
                {
                    let token = normalize(stem);
                    if token.len() >= 3
                        && !GENERIC_WORDS.contains(&token.as_str())
                        && !matches!(token.as_str(), "unins000" | "uninstall")
                    {
                        index.tokens.push((token, name.to_string(), 2));
                    }
                }
            }
        }
        index
    }

    fn match_name(&self, name: &str) -> Option<String> {
        let norm = normalize(name);
        if norm.is_empty() {
            return None;
        }
        if let Some(app) = self.exact.get(&norm) {
            return Some(app.clone());
        }
        if norm.len() < 3 {
            return None;
        }
        let mut best: Option<(&str, &str, u8)> = None;
        for (token, app, weight) in &self.tokens {
            if token.len() < 3 {
                continue;
            }
            // Short tokens only match the whole name, so `vlc` matches the
            // `vlc` folder without matching unrelated longer names.
            let hit = norm == *token
                || (token.len() >= 5
                    && norm.len() >= 5
                    && (norm.contains(token.as_str()) || token.contains(norm.as_str())));
            if hit {
                let better = match best {
                    None => true,
                    Some((best_token, _, best_weight)) => {
                        *weight > best_weight
                            || (*weight == best_weight && token.len() > best_token.len())
                    }
                };
                if better {
                    best = Some((token.as_str(), app.as_str(), *weight));
                }
                // A name/folder match beats a publisher match.
                if *token == norm && *weight >= 2 {
                    return Some(app.clone());
                }
            }
        }
        if let Some((_, app, _)) = best {
            return Some(app.to_string());
        }
        // Versioned, compound or vendor-prefixed names: `7-Zip` against
        // `7-Zip 26.03 (x64 edition)` and `GitForWindows` against `Git`.
        let mut prefix: Option<(&str, &str)> = None;
        for (full, app) in &self.exact {
            let hit = (norm.len() >= 4 && full.starts_with(&norm))
                || (full.len() >= 3 && norm.starts_with(full.as_str()));
            if hit && prefix.is_none_or(|(best, _)| full.len() > best.len()) {
                prefix = Some((full.as_str(), app.as_str()));
            }
        }
        prefix.map(|(_, app)| app.to_string())
    }
}

// ------------------------------------------------------------------- scanning

fn scan_registry_key(
    index: &InstalledIndex,
    traces: &mut Vec<AppTrace>,
    seen: &mut HashSet<String>,
    hive_name: &str,
    display_prefix: &str,
    open_path: &str,
    leaf: &str,
) {
    let location = format!("{}\\{}", display_prefix, leaf);
    let key = format!("reg|{}", location.to_lowercase());
    if !seen.insert(key) {
        return;
    }
    let group = hive_name.to_string();
    if is_protected_registry_name(leaf) {
        traces.push(AppTrace {
            kind: TraceKind::Registry,
            status: TraceStatus::Protected,
            app: leaf.to_string(),
            location,
            group,
            cleanable: false,
        });
        return;
    }
    match index.match_name(leaf) {
        Some(app) => traces.push(AppTrace {
            kind: TraceKind::Registry,
            status: TraceStatus::Installed,
            app,
            location,
            group,
            cleanable: false,
        }),
        None => traces.push(AppTrace {
            kind: TraceKind::Registry,
            status: TraceStatus::Leftover,
            app: leaf.to_string(),
            location,
            group,
            cleanable: true,
        }),
    }
    let _ = open_path;
}

fn scan_software_root(
    index: &InstalledIndex,
    traces: &mut Vec<AppTrace>,
    seen: &mut HashSet<String>,
    hive: HKEY,
    hive_name: &str,
    base: &str,
    display_prefix: &str,
) {
    let Ok(root) = RegKey::predef(hive).open_subkey_with_flags(base, KEY_READ | KEY_WOW64_64KEY)
    else {
        return;
    };
    let mut names: Vec<String> = root.enum_keys().flatten().collect();
    names.sort_by_key(|n| n.to_lowercase());
    for name in names {
        scan_registry_key(index, traces, seen, hive_name, display_prefix, base, &name);
    }
}

fn scan_uninstall_entries(
    index: &InstalledIndex,
    traces: &mut Vec<AppTrace>,
    seen: &mut HashSet<String>,
    apps: &[AppInfo],
) {
    for app in apps {
        let location = app.reg_path.trim().to_string();
        if location.is_empty() {
            continue;
        }
        let key = format!("reg|{}", location.to_lowercase());
        if !seen.insert(key) {
            continue;
        }
        let group = app.hive.clone();
        if app.system_component {
            // Windows and MSI component entries carry SystemComponent=1 and
            // must never be offered for cleanup.
            traces.push(AppTrace {
                kind: TraceKind::Registry,
                status: TraceStatus::Protected,
                app: app.name.clone(),
                location,
                group,
                cleanable: false,
            });
            continue;
        }
        if app_is_installed(app) {
            traces.push(AppTrace {
                kind: TraceKind::Registry,
                status: TraceStatus::Installed,
                app: app.name.clone(),
                location,
                group,
                cleanable: false,
            });
        } else {
            traces.push(AppTrace {
                kind: TraceKind::Registry,
                status: TraceStatus::Leftover,
                app: app.name.clone(),
                location,
                group,
                cleanable: true,
            });
        }
    }
    let _ = index;
}

fn scan_appdata_root(
    index: &InstalledIndex,
    traces: &mut Vec<AppTrace>,
    seen: &mut HashSet<String>,
    base: &Path,
    group: &str,
) {
    let Ok(entries) = fs::read_dir(base) else {
        return;
    };
    let mut folders: Vec<(String, PathBuf)> = entries
        .flatten()
        .filter_map(|entry| {
            let path = entry.path();
            let meta = fs::symlink_metadata(&path).ok()?;
            if !meta.file_type().is_dir() || meta.file_type().is_symlink() {
                return None;
            }
            let name = entry.file_name().to_string_lossy().to_string();
            Some((name, path))
        })
        .collect();
    folders.sort_by_key(|(name, _)| name.to_lowercase());
    for (name, path) in folders {
        let location = path.to_string_lossy().to_string();
        let key = format!("appdata|{}", location.to_lowercase());
        if !seen.insert(key) {
            continue;
        }
        let group = group.to_string();
        if is_protected_appdata_name(&name) {
            traces.push(AppTrace {
                kind: TraceKind::AppData,
                status: TraceStatus::Protected,
                app: name,
                location,
                group,
                cleanable: false,
            });
        } else if let Some(app) = index.match_name(&name) {
            traces.push(AppTrace {
                kind: TraceKind::AppData,
                status: TraceStatus::Installed,
                app,
                location,
                group,
                cleanable: false,
            });
        } else {
            traces.push(AppTrace {
                kind: TraceKind::AppData,
                status: TraceStatus::Leftover,
                app: name,
                location,
                group,
                cleanable: true,
            });
        }
    }
}

/// Scan the uninstall entries, top-level software registry keys and AppData
/// folders, classifying each item against the currently installed apps.
pub fn scan(log: &Log) -> Result<Report, String> {
    let apps = capture::list_installed_apps()?;
    let index = InstalledIndex::build(&apps);
    let mut traces = Vec::new();
    let mut seen = HashSet::new();

    // Stale and live uninstall entries.
    scan_uninstall_entries(&index, &mut traces, &mut seen, &apps);

    // Top-level software keys. Microsoft and WOW6432Node are protected at
    // the root; WOW6432Node's children are scanned separately below.
    scan_software_root(
        &index,
        &mut traces,
        &mut seen,
        HKEY_CURRENT_USER,
        "HKCU",
        r"Software",
        r"HKCU\Software",
    );
    scan_software_root(
        &index,
        &mut traces,
        &mut seen,
        HKEY_LOCAL_MACHINE,
        "HKLM",
        r"SOFTWARE",
        r"HKLM\SOFTWARE",
    );
    let wow = r"SOFTWARE\WOW6432Node";
    let wow_display = r"HKLM\SOFTWARE\WOW6432Node";
    scan_software_root(
        &index,
        &mut traces,
        &mut seen,
        HKEY_LOCAL_MACHINE,
        "HKLM",
        wow,
        wow_display,
    );

    // AppData top-level folders.
    if let Ok(base) = env::var("APPDATA") {
        if !base.trim().is_empty() {
            scan_appdata_root(&index, &mut traces, &mut seen, Path::new(&base), "Roaming");
        }
    }
    if let Ok(base) = env::var("LOCALAPPDATA") {
        if !base.trim().is_empty() {
            scan_appdata_root(&index, &mut traces, &mut seen, Path::new(&base), "Local");
        }
    }
    if let Ok(profile) = env::var("USERPROFILE") {
        if !profile.trim().is_empty() {
            let base = Path::new(&profile).join("AppData").join("LocalLow");
            if base.is_dir() {
                scan_appdata_root(&index, &mut traces, &mut seen, &base, "LocalLow");
            }
        }
    }

    traces.sort_by(|a, b| {
        let rank = |s: TraceStatus| match s {
            TraceStatus::Leftover => 0,
            TraceStatus::Installed => 1,
            TraceStatus::Protected => 2,
        };
        rank(a.status)
            .cmp(&rank(b.status))
            .then_with(|| a.kind.label().cmp(b.kind.label()))
            .then_with(|| a.app.to_lowercase().cmp(&b.app.to_lowercase()))
            .then_with(|| a.location.cmp(&b.location))
    });

    let installed = traces
        .iter()
        .filter(|t| t.status == TraceStatus::Installed)
        .count();
    let protected = traces
        .iter()
        .filter(|t| t.status == TraceStatus::Protected)
        .count();
    let leftover_registry = traces
        .iter()
        .filter(|t| t.cleanable && t.kind == TraceKind::Registry)
        .count();
    let leftover_appdata = traces
        .iter()
        .filter(|t| t.cleanable && t.kind == TraceKind::AppData)
        .count();
    let leftovers = leftover_registry + leftover_appdata;

    log(&format!(
        "Registry & AppData scan: {} installed item(s), {} leftover(s) ({} registry, {} AppData), {} protected.",
        installed, leftovers, leftover_registry, leftover_appdata, protected
    ));

    Ok(Report {
        traces,
        installed,
        leftovers,
        leftover_registry,
        leftover_appdata,
        protected,
    })
}

// ------------------------------------------------------------------- cleanup

#[derive(Clone, Debug, Default)]
pub struct CleanSummary {
    pub removed_registry: usize,
    pub removed_appdata: usize,
    pub failed: usize,
    pub failures: Vec<String>,
}

impl CleanSummary {
    pub fn removed(&self) -> usize {
        self.removed_registry + self.removed_appdata
    }
}

fn split_registry_location(location: &str) -> Option<(HKEY, String)> {
    let (hive, rest) = location.split_once('\\')?;
    let hk = match hive.to_uppercase().as_str() {
        "HKCU" | "HKEY_CURRENT_USER" => HKEY_CURRENT_USER,
        "HKLM" | "HKEY_LOCAL_MACHINE" => HKEY_LOCAL_MACHINE,
        _ => return None,
    };
    Some((hk, rest.trim_start_matches('\\').to_string()))
}

#[allow(clippy::permissions_set_readonly_false)]
fn force_remove_dir_all(path: &Path) -> std::io::Result<()> {
    match fs::remove_dir_all(path) {
        Ok(()) => Ok(()),
        Err(first) => {
            // Clear read-only attributes and try once more; locked files will
            // still fail and are reported to the user.
            for entry in walkdir::WalkDir::new(path).into_iter().flatten() {
                if let Ok(meta) = fs::metadata(entry.path()) {
                    let mut perms = meta.permissions();
                    if perms.readonly() {
                        perms.set_readonly(false);
                        let _ = fs::set_permissions(entry.path(), perms);
                    }
                }
            }
            fs::remove_dir_all(path).map_err(|second| {
                std::io::Error::new(
                    second.kind(),
                    format!("{} (after retry: {})", first, second),
                )
            })
        }
    }
}

/// Delete the selected leftover items. Items that are not marked cleanable are
/// ignored even if they are passed in.
pub fn clean(selected: &[AppTrace], log: &Log) -> CleanSummary {
    let mut summary = CleanSummary::default();
    for trace in selected {
        if trace.status != TraceStatus::Leftover || !trace.cleanable {
            continue;
        }
        match trace.kind {
            TraceKind::Registry => {
                let Some((hive, path)) = split_registry_location(&trace.location) else {
                    summary.failed += 1;
                    summary
                        .failures
                        .push(format!("{}: unsupported registry path", trace.location));
                    continue;
                };
                match RegKey::predef(hive).delete_subkey_all(&path) {
                    Ok(()) => {
                        summary.removed_registry += 1;
                        log(&format!("Removed registry key: {}", trace.location));
                    }
                    Err(e) => {
                        summary.failed += 1;
                        summary.failures.push(format!("{}: {}", trace.location, e));
                    }
                }
            }
            TraceKind::AppData => {
                let path = Path::new(&trace.location);
                if !path.is_dir() {
                    summary.removed_appdata += 1;
                    continue;
                }
                match force_remove_dir_all(path) {
                    Ok(()) => {
                        summary.removed_appdata += 1;
                        log(&format!("Removed AppData folder: {}", trace.location));
                    }
                    Err(e) => {
                        summary.failed += 1;
                        summary.failures.push(format!("{}: {}", trace.location, e));
                    }
                }
            }
        }
    }
    for failure in summary.failures.iter().take(20) {
        log(&format!("WARNING: could not remove {}", failure));
    }
    if summary.failed > 20 {
        log(&format!(
            "WARNING: {} more item(s) could not be removed.",
            summary.failed - 20
        ));
    }
    log(&format!(
        "Cleanup finished: {} removed ({} registry, {} AppData), {} failed.",
        summary.removed(),
        summary.removed_registry,
        summary.removed_appdata,
        summary.failed
    ));
    summary
}

/// True when `path` is a profile-owned AppData root; used by tests to keep
/// synthetic cleanup cases away from real user folders.
pub fn is_appdata_root(path: &Path) -> bool {
    for var in ["APPDATA", "LOCALAPPDATA"] {
        if let Ok(base) = env::var(var) {
            if path.starts_with(PathBuf::from(base)) {
                return true;
            }
        }
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    fn app(name: &str, publisher: &str, location: &str) -> AppInfo {
        AppInfo {
            name: name.to_string(),
            publisher: publisher.to_string(),
            install_location: location.to_string(),
            ..Default::default()
        }
    }

    #[test]
    fn normalizes_names_for_matching() {
        assert_eq!(normalize("Visual Studio Code 1.2"), "visualstudiocode12");
        assert_eq!(normalize("7-Zip"), "7zip");
    }

    #[test]
    fn google_drive_style_unquoted_path_with_spaces_is_installed() {
        let root = std::env::temp_dir().join(format!("pusa_google_test_{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let drive_dir = root.join("Google Drive");
        let sdk_dir = root.join("Android SDK");
        fs::create_dir_all(&drive_dir).unwrap();
        fs::create_dir_all(&sdk_dir).unwrap();
        let drive_exe = drive_dir.join("GoogleDriveFS.exe");
        fs::write(&drive_exe, b"x").unwrap();
        let exe_text = drive_exe.to_string_lossy().to_string();
        let drive = AppInfo {
            name: "Google Drive".to_string(),
            publisher: "Google LLC".to_string(),
            install_location: exe_text.clone(),
            display_icon: format!("{},0", exe_text),
            uninstall_string: exe_text.clone(),
            ..Default::default()
        };
        let sdk = AppInfo {
            name: "Android SDK Platform-Tools".to_string(),
            publisher: "Google LLC".to_string(),
            install_location: sdk_dir.to_string_lossy().to_string(),
            ..Default::default()
        };
        assert!(app_is_installed(&drive));
        let index = InstalledIndex::build(&[sdk, drive]);
        assert_eq!(index.match_name("Google").as_deref(), Some("Google Drive"));
        assert_eq!(
            exe_from_command(&exe_text).as_deref(),
            Some(drive_exe.as_path())
        );
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn matches_installed_names_and_publishers() {
        let dir = std::env::temp_dir().join(format!("pusa_index_test_{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let apps = vec![app("Mozilla Firefox", "Mozilla", &dir.to_string_lossy())];
        let index = InstalledIndex::build(&apps);
        assert_eq!(
            index.match_name("Firefox").as_deref(),
            Some("Mozilla Firefox")
        );
        assert_eq!(
            index.match_name("Mozilla").as_deref(),
            Some("Mozilla Firefox")
        );
        assert_eq!(index.match_name("Random Tool"), None);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn protects_windows_and_driver_entries() {
        assert!(is_protected_registry_name("Microsoft"));
        assert!(is_protected_registry_name("NVIDIA Corporation"));
        assert!(is_protected_registry_name("ASUSHitManager"));
        assert!(is_protected_registry_name("FLEXlm License Manager"));
        assert!(is_protected_registry_name("MozillaPlugins"));
        assert!(!is_protected_registry_name("SomeGameStudio"));
        assert!(is_protected_appdata_name("Microsoft"));
        assert!(is_protected_appdata_name("Temp"));
        assert!(is_protected_appdata_name("HP"));
        assert!(is_protected_appdata_name("Sun"));
        assert!(!is_protected_appdata_name("SomeGameStudio"));
    }

    #[test]
    fn stale_uninstall_entries_are_leftovers() {
        let stale = app("Old App", "Old", r"C:\Does\Not\Exist\OldApp");
        assert!(!app_is_installed(&stale));
        let msi = AppInfo {
            name: "MSI App".to_string(),
            uninstall_string: "MsiExec.exe /I{00000000-0000-0000-0000-000000000000}".to_string(),
            ..Default::default()
        };
        assert!(app_is_installed(&msi));
    }

    #[test]
    fn removes_a_selected_appdata_leftover() {
        let root = std::env::temp_dir().join(format!("pusa_leftover_test_{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(root.join("nested")).unwrap();
        fs::write(root.join("nested").join("file.txt"), "x").unwrap();
        let trace = AppTrace {
            kind: TraceKind::AppData,
            status: TraceStatus::Leftover,
            app: "Test".to_string(),
            location: root.to_string_lossy().to_string(),
            group: "Local".to_string(),
            cleanable: true,
        };
        let log: Log = std::sync::Arc::new(|_| {});
        let summary = clean(&[trace], &log);
        assert_eq!(summary.removed_appdata, 1);
        assert_eq!(summary.failed, 0);
        assert!(!root.exists());
    }

    #[test]
    fn ignores_protected_and_installed_items() {
        let root = std::env::temp_dir().join(format!("pusa_leftover_keep_{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).unwrap();
        let trace = AppTrace {
            kind: TraceKind::AppData,
            status: TraceStatus::Protected,
            app: "Microsoft".to_string(),
            location: root.to_string_lossy().to_string(),
            group: "Local".to_string(),
            cleanable: false,
        };
        let log: Log = std::sync::Arc::new(|_| {});
        let summary = clean(&[trace], &log);
        assert_eq!(summary.removed(), 0);
        assert!(root.exists());
        let _ = fs::remove_dir_all(&root);
    }
}
