//! Registry, AppData and Windows service audit.
//!
//! Enumerates uninstall entries, the top-level software registry keys, the
//! top-level folders under the user's AppData locations and the Windows
//! service registry entries. Every item is matched against the applications
//! Windows still lists as installed, so the GUI can show what belongs to an
//! installed application and what is left behind after an application was
//! uninstalled.
//!
//! Deletion only runs on items explicitly marked `Leftover` and `cleanable`,
//! and the GUI asks for confirmation before calling [`clean`]. Windows,
//! Microsoft and hardware-vendor keys/folders/services are marked `Protected`
//! and never offered for cleanup.

use std::collections::{HashMap, HashSet};
use std::env;
use std::fs;
use std::fs::File;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use winreg::enums::*;
use winreg::types::FromRegValue;
use winreg::RegKey;
use winreg::HKEY;

use crate::capture::{self, AppInfo};
use crate::core::Log;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TraceKind {
    Registry,
    AppData,
    Service,
}

impl TraceKind {
    pub fn label(self) -> &'static str {
        match self {
            TraceKind::Registry => "Registry",
            TraceKind::AppData => "AppData",
            TraceKind::Service => "Service",
        }
    }

    pub fn key(self) -> &'static str {
        match self {
            TraceKind::Registry => "reg",
            TraceKind::AppData => "appdata",
            TraceKind::Service => "svc",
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
    pub leftover_services: usize,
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

/// Lower-case alphanumeric words without filtering, split only on
/// punctuation or whitespace.
fn plain_words(text: &str) -> Vec<String> {
    text.split(|c: char| !c.is_alphanumeric())
        .filter(|word| !word.is_empty())
        .map(|word| word.to_lowercase())
        .collect()
}

/// Lower-case alphanumeric words including generic and short words, with
/// camel-case boundaries split so `FileSqueezer` does not match `files`.
fn full_words(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut current = String::new();
    let mut prev_lower = false;
    for c in text.chars() {
        if !c.is_alphanumeric() {
            if !current.is_empty() {
                out.push(std::mem::take(&mut current).to_lowercase());
            }
            prev_lower = false;
            continue;
        }
        if c.is_uppercase() && prev_lower && !current.is_empty() {
            out.push(std::mem::take(&mut current).to_lowercase());
        }
        prev_lower = c.is_lowercase() || c.is_numeric();
        current.push(c);
    }
    if !current.is_empty() {
        out.push(current.to_lowercase());
    }
    out
}

fn contains_word_sequence(haystack: &[String], needle: &[String]) -> bool {
    !needle.is_empty()
        && needle.len() <= haystack.len()
        && haystack
            .windows(needle.len())
            .any(|window| window == needle)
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
    "visual",
    "win",
    "x64",
    "x86",
    "amd64",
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
    "appdatalow",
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

/// Machine-wide folders under `C:\ProgramData` that belong to Windows
/// servicing/updates or to the Windows Installer database and must never be
/// offered for deletion. Combined with the AppData rules (`Microsoft`,
/// `Package Cache`, `Start Menu`, hardware vendors and so on).
const PROTECTED_PROGRAMDATA: &[&str] = &[
    "packagecache",
    "softwaredistribution",
    "usoprivate",
    "usoshared",
    "whesvc",
    "fnp",
    "boostinterprocess",
    "ssh",
    "flexnet",
];

pub fn is_protected_programdata_name(name: &str) -> bool {
    if is_protected_appdata_name(name) {
        return true;
    }
    // Installer registry backups are named `regid.<version>.<vendor>`.
    if normalize(name).starts_with("regid") {
        return true;
    }
    is_protected(name, PROTECTED_PROGRAMDATA)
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
    /// Lower-case word sequences of installed application names, used for
    /// whole-word matching (`Visual Studio Code` inside
    /// `Microsoft Visual Studio Code`) without partial-word false positives.
    word_forms: Vec<(Vec<String>, String)>,
    /// Lower-case install folders and executables of installed applications.
    /// Registry values pointing inside one of these paths belong to the app.
    locations: Vec<(String, String)>,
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

fn normalize_path(text: &str) -> String {
    text.trim()
        .trim_matches('"')
        .replace('/', "\\")
        .trim_end_matches('\\')
        .to_ascii_lowercase()
}

/// A specific application folder has at least a drive plus two path segments;
/// roots such as `C:\` or `C:\Program Files` are not app locations.
fn path_is_specific(path: &str) -> bool {
    let parts = path.split('\\').filter(|part| !part.is_empty()).count();
    path.len() >= 5 && parts >= 3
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
    fn add_location(&mut self, raw: &str, app: &str) {
        let expanded = core_expand(raw.trim().trim_matches('"'));
        let path = PathBuf::from(expanded.trim().trim_matches('"'));
        let mut push = |candidate: &Path| {
            let text = normalize_path(&candidate.to_string_lossy());
            if path_is_specific(&text)
                && !self.locations.iter().any(|(existing, _)| existing == &text)
            {
                self.locations.push((text, app.to_string()));
            }
        };
        if path.is_file() {
            push(&path);
            if let Some(parent) = path.parent() {
                push(parent);
            }
        } else if path.is_dir() {
            push(&path);
        }
    }

    /// Match a registry string value that points at an installed application's
    /// executable or install folder (for example `InstallPath`, `DisplayIcon`
    /// or `UninstallString`).
    fn value_matches_installed(&self, value: &str) -> Option<String> {
        if self.locations.is_empty() || value.trim().is_empty() {
            return None;
        }
        let mut candidates: Vec<String> = Vec::new();
        if let Some(exe) = exe_from_command(value) {
            candidates.push(normalize_path(&exe.to_string_lossy()));
        }
        let expanded = core_expand(value.trim().trim_matches('"'));
        candidates.push(normalize_path(&expanded));
        for candidate in candidates {
            if candidate.len() < 5 {
                continue;
            }
            for (location, app) in &self.locations {
                if candidate == *location || candidate.starts_with(&format!("{}\\", location)) {
                    return Some(app.clone());
                }
            }
        }
        None
    }

    /// True when an installed application itself lives inside `folder`, such
    /// as a per-user app installed under `%LOCALAPPDATA%\<App>`.
    fn folder_contains_installed_app(&self, folder: &Path) -> Option<String> {
        let folder_text = normalize_path(&folder.to_string_lossy());
        if !path_is_specific(&folder_text) {
            return None;
        }
        let prefix = format!("{}\\", folder_text);
        self.locations
            .iter()
            .find(|(location, _)| location == &folder_text || location.starts_with(&prefix))
            .map(|(_, app)| app.clone())
    }

    /// Match descriptive text (INF file, service display name, driver version
    /// resource) against the names, folders and executables of installed apps.
    fn match_metadata(&self, text: &str) -> Option<String> {
        if text.trim().is_empty() {
            return None;
        }
        let lower = text.to_ascii_lowercase();
        let compact = normalize(&lower);
        let mut best: Option<(&str, &str, u8)> = None;
        for (token, app, weight) in &self.tokens {
            if *weight < 2 || token.len() < 4 {
                continue;
            }
            let alphabetic = token.chars().filter(|c| c.is_ascii_alphabetic()).count();
            if alphabetic < 4 {
                continue;
            }
            let hit = lower.contains(token.as_str()) || compact.contains(token.as_str());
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
            }
        }
        best.map(|(_, app, _)| app.to_string())
    }

    fn add_app_locations(&mut self, app: &AppInfo, name: &str) {
        self.add_location(&app.install_location, name);
        if let Some(exe) = display_icon_executable(&app.display_icon) {
            self.add_location(&exe.to_string_lossy(), name);
        }
        if let Some(exe) = exe_from_command(&app.uninstall_string) {
            self.add_location(&exe.to_string_lossy(), name);
        }
    }

    fn build(apps: &[AppInfo]) -> Self {
        let mut index = InstalledIndex::default();
        for app in apps {
            if !app_is_installed(app) {
                continue;
            }
            let name = app.name.trim();
            index.add_app_locations(app, name);
            if app.system_component {
                // System-component entries are hidden from Apps & Features
                // and skipped for name matching, but they still own their
                // install folder. Keep that location as ownership evidence so
                // per-user applications installed under AppData are never
                // offered for cleanup.
                continue;
            }
            index.apps.push(app.clone());
            let app_norm = normalize(name);
            if app_norm.is_empty() {
                continue;
            }
            index
                .exact
                .entry(app_norm.clone())
                .or_insert_with(|| name.to_string());
            let app_words = full_words(name);
            if !app_words.is_empty() {
                index.word_forms.push((app_words, name.to_string()));
            }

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
                // Split generic locations such as `Program Files (x86)` into
                // words and drop the generic parts; otherwise `programfilesx86`
                // becomes a token that matches unrelated names like `files`.
                for token in words(folder) {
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
                    for token in words(stem) {
                        if !matches!(token.as_str(), "unins000" | "uninstall") {
                            index.tokens.push((token, name.to_string(), 2));
                        }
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
        let plain = plain_words(name);
        let camel = full_words(name);
        let mut best: Option<(&str, &str, u8)> = None;
        for (token, app, weight) in &self.tokens {
            if token.len() < 3 {
                continue;
            }
            // Tokens must match a whole word in the folder/key name (for
            // example `cloudflare` in `com.cloudflare` or `simon` in
            // `SimonTatham`). A long token may also be a prefix of a word
            // (`opencode` in `@opencodedesktop-updater`), but matching a
            // shorter word inside a longer token is what made `files` match
            // `programfilesx86`.
            let hit = norm == *token
                || plain.iter().any(|word| word == token)
                || camel.iter().any(|word| {
                    word == token || (token.len() >= 5 && word.starts_with(token.as_str()))
                });
            if !hit {
                continue;
            }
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
            if *weight >= 2 {
                return Some(app.clone());
            }
        }
        if let Some((_, app, _)) = best {
            return Some(app.to_string());
        }
        // Versioned, compound or vendor-prefixed names: `7-Zip` against
        // `7-Zip 26.03 (x64 edition)`, `GitForWindows` against `Git` and
        // `Visual Studio Code` against `Microsoft Visual Studio Code`. Match
        // whole words at word boundaries so `files` never matches
        // `FileSqueezer` and `Visual Studio Setup` never matches a `Visual`
        // C++ component.
        let name_words = full_words(name);
        if !name_words.is_empty() {
            let mut best: Option<(&[String], &str)> = None;
            for (app_words, app) in &self.word_forms {
                let hit = contains_word_sequence(app_words, &name_words)
                    || contains_word_sequence(&name_words, app_words);
                if hit && best.is_none_or(|(best_words, _)| app_words.len() > best_words.len()) {
                    best = Some((app_words.as_slice(), app.as_str()));
                }
            }
            if let Some((_, app)) = best {
                return Some(app.to_string());
            }
        }
        None
    }
}

// ------------------------------------------------------- registry evidence

#[derive(Default)]
struct KeyEvidence {
    windows_owned: bool,
    installed_app: Option<String>,
}

/// Lower-case substrings that identify values pointing into Windows-owned or
/// Microsoft-owned locations (for example a native-messaging host registered
/// by Windows Defender under a browser vendor's registry key).
fn windows_owned_markers() -> &'static [String] {
    static MARKERS: OnceLock<Vec<String>> = OnceLock::new();
    MARKERS.get_or_init(|| {
        let mut out: Vec<String> = vec![
            "\\programdata\\microsoft\\".to_string(),
            "\\windows defender\\".to_string(),
            "%programdata%\\microsoft".to_string(),
            "\\systemroot\\".to_string(),
            "%windir%\\".to_string(),
            "%systemroot%\\".to_string(),
            "\\program files\\windows defender\\".to_string(),
            "\\program files (x86)\\windows defender\\".to_string(),
            "\\program files\\common files\\microsoft\\".to_string(),
            "\\program files (x86)\\common files\\microsoft\\".to_string(),
            "\\program files\\windowsapps\\".to_string(),
        ];
        let push = |out: &mut Vec<String>, var: &str, suffix: &str| {
            if let Ok(base) = env::var(var) {
                let base = normalize_path(&base);
                if base.len() >= 3 {
                    out.push(format!("{}{}", base, suffix));
                }
            }
        };
        for var in ["WINDIR", "SystemRoot"] {
            push(&mut out, var, "\\");
        }
        for var in ["ProgramData", "APPDATA", "LOCALAPPDATA"] {
            push(&mut out, var, "\\microsoft\\");
        }
        if let Ok(profile) = env::var("USERPROFILE") {
            let base = normalize_path(&profile);
            if base.len() >= 3 {
                for suffix in [
                    "\\appdata\\local\\microsoft\\",
                    "\\appdata\\roaming\\microsoft\\",
                    "\\appdata\\locallow\\microsoft\\",
                ] {
                    out.push(format!("{}{}", base, suffix));
                }
            }
        }
        out
    })
}

fn text_references_windows(text: &str) -> bool {
    if text.trim().is_empty() {
        return false;
    }
    let lower = text.replace('/', "\\").to_ascii_lowercase();
    windows_owned_markers()
        .iter()
        .any(|marker| lower.contains(marker.as_str()))
}

fn registry_key_is_empty(hive: HKEY, path: &str) -> bool {
    let Ok(key) = RegKey::predef(hive).open_subkey_with_flags(path, KEY_READ | KEY_WOW64_64KEY)
    else {
        return false;
    };
    key.enum_values().next().is_none() && key.enum_keys().next().is_none()
}

fn scan_registry_tree_evidence(
    index: &InstalledIndex,
    hive: HKEY,
    path: &str,
    depth: u8,
    budget: &mut usize,
    evidence: &mut KeyEvidence,
) {
    if depth == 0 || *budget == 0 {
        return;
    }
    *budget -= 1;
    let Ok(key) = RegKey::predef(hive).open_subkey_with_flags(path, KEY_READ | KEY_WOW64_64KEY)
    else {
        return;
    };
    for (_, raw) in key.enum_values().flatten() {
        if let Ok(text) = String::from_reg_value(&raw) {
            if text_references_windows(&text) {
                evidence.windows_owned = true;
            }
            if evidence.installed_app.is_none() {
                if let Some(app) = index.value_matches_installed(&text) {
                    evidence.installed_app = Some(app);
                }
            }
        }
        if evidence.windows_owned && evidence.installed_app.is_some() {
            break;
        }
    }
    if depth <= 1 {
        return;
    }
    let mut subkeys: Vec<String> = key.enum_keys().flatten().collect();
    subkeys.sort_by_key(|name| name.to_lowercase());
    for sub in subkeys.into_iter().take(32) {
        if *budget == 0 {
            break;
        }
        let sub_path = format!("{}\\{}", path.trim_end_matches('\\'), sub);
        scan_registry_tree_evidence(index, hive, &sub_path, depth - 1, budget, evidence);
        if evidence.windows_owned && evidence.installed_app.is_some() {
            break;
        }
    }
}

// ----------------------------------------------------------- driver/services

enum ServiceMatch {
    Installed(String),
    Protected,
}

fn value_string_from_key(key: &RegKey, name: &str) -> Option<String> {
    let raw = key.get_raw_value(name).ok()?;
    String::from_reg_value(&raw).ok()
}

fn inf_path_from_display(display: &str) -> Option<PathBuf> {
    let after_at = display.trim().strip_prefix('@')?;
    let candidate = after_at
        .split([',', ';'])
        .next()
        .unwrap_or("")
        .trim()
        .trim_matches('"');
    if candidate.is_empty() {
        return None;
    }
    let expanded = core_expand(candidate);
    let path = PathBuf::from(expanded.trim().trim_matches('"'));
    if !path
        .extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("inf"))
    {
        return None;
    }
    if path.is_absolute() {
        return path.is_file().then_some(path);
    }
    let windir = env::var("WINDIR")
        .or_else(|_| env::var("SystemRoot"))
        .ok()?;
    let full = PathBuf::from(windir).join("INF").join(&path);
    full.is_file().then_some(full)
}

fn read_text_file_limited(path: &Path, max: usize) -> Option<String> {
    let file = File::open(path).ok()?;
    let mut bytes = Vec::new();
    file.take(max as u64).read_to_end(&mut bytes).ok()?;
    if bytes.is_empty() {
        return None;
    }
    if bytes.len() >= 2 && bytes[0] == 0xff && bytes[1] == 0xfe {
        let units: Vec<u16> = bytes[2..]
            .chunks_exact(2)
            .map(|pair| u16::from_le_bytes([pair[0], pair[1]]))
            .collect();
        return Some(String::from_utf16_lossy(&units));
    }
    // INF files are often UTF-16LE without a byte-order mark.
    if bytes.len() >= 4 {
        let pairs = bytes.len() / 2;
        let zero_high = bytes
            .chunks_exact(2)
            .filter(|pair| pair[1] == 0 && pair[0] != 0)
            .count();
        if zero_high * 4 >= pairs {
            let units: Vec<u16> = bytes
                .chunks_exact(2)
                .map(|pair| u16::from_le_bytes([pair[0], pair[1]]))
                .collect();
            return Some(String::from_utf16_lossy(&units));
        }
    }
    Some(String::from_utf8_lossy(&bytes).to_string())
}

fn resolve_image_file(image: &str) -> Option<PathBuf> {
    let expanded = core_expand(image.trim().trim_matches('"'));
    let mut text = expanded.trim();
    if let Some(rest) = text.strip_prefix(r"\??\") {
        text = rest;
    }
    if text.is_empty() {
        return None;
    }
    let windir = env::var("WINDIR").or_else(|_| env::var("SystemRoot")).ok();
    let path = if let Some(rest) = text.strip_prefix(r"\SystemRoot\") {
        PathBuf::from(windir.as_deref()?).join(rest)
    } else if let Some(rest) = crate::core::strip_prefix_ci(text, r"SystemRoot\") {
        PathBuf::from(windir.as_deref()?).join(rest.trim_start_matches('\\'))
    } else {
        let candidate = PathBuf::from(text);
        if candidate.is_absolute() {
            candidate
        } else {
            let root = PathBuf::from(windir.as_deref()?);
            let direct = root.join(text);
            if direct.is_file() {
                direct
            } else {
                root.join("System32").join("drivers").join(text)
            }
        }
    };
    path.is_file().then_some(path)
}

fn path_inside_windows_dir(path: &Path) -> bool {
    let Some(root) = env::var("WINDIR")
        .or_else(|_| env::var("SystemRoot"))
        .ok()
        .filter(|value| !value.trim().is_empty())
    else {
        return false;
    };
    let root = normalize_path(&root);
    let text = normalize_path(&path.to_string_lossy());
    text == root || text.starts_with(&format!("{}\\", root))
}

fn service_owner_from_metadata(
    index: &InstalledIndex,
    metadata: &str,
    driver_path: Option<&Path>,
) -> Option<ServiceMatch> {
    if let Some(app) = index.match_metadata(metadata) {
        return Some(ServiceMatch::Installed(app));
    }
    if driver_path.is_some_and(path_inside_windows_dir) || text_references_windows(metadata) {
        return Some(ServiceMatch::Protected);
    }
    None
}

/// A software key such as `HKLM\SOFTWARE\tap0901` is named after a Windows
/// service/driver rather than the application. Follow the service's display
/// name, INF file and driver version resource to find the installed program
/// that owns it.
fn service_owner_for_key(index: &InstalledIndex, leaf: &str) -> Option<ServiceMatch> {
    let services = RegKey::predef(HKEY_LOCAL_MACHINE)
        .open_subkey_with_flags(
            r"SYSTEM\CurrentControlSet\Services",
            KEY_READ | KEY_WOW64_64KEY,
        )
        .ok()?;
    let service = services.open_subkey(leaf).ok()?;
    let display = value_string_from_key(&service, "DisplayName").unwrap_or_default();
    let image = value_string_from_key(&service, "ImagePath").unwrap_or_default();
    let mut metadata = format!("{} {}", display, image);
    if let Some(inf) = inf_path_from_display(&display) {
        if let Some(text) = read_text_file_limited(&inf, 256 * 1024) {
            metadata.push(' ');
            metadata.push_str(&text);
        }
    }
    let driver_path = resolve_image_file(&image);
    if let Some(path) = driver_path.as_deref() {
        metadata.push(' ');
        metadata.push_str(&path.to_string_lossy());
        let info = crate::core::file_version_info(path);
        metadata.push_str(&format!(
            " {} {} {} {}",
            info.description, info.product, info.company, info.version
        ));
    }
    match service_owner_from_metadata(index, &metadata, driver_path.as_deref()) {
        Some(found) => Some(found),
        // The service still exists; treat an unrecognised service-owned key
        // as protected rather than deleting it as an application leftover.
        None => Some(ServiceMatch::Protected),
    }
}

// ------------------------------------------------------------------- scanning

fn scan_registry_key(
    index: &InstalledIndex,
    traces: &mut Vec<AppTrace>,
    seen: &mut HashSet<String>,
    hive: HKEY,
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
    let full_path = format!("{}\\{}", open_path.trim_end_matches('\\'), leaf);
    if registry_key_is_empty(hive, &full_path) {
        // Empty keys are transient debris created by Windows and apps; there
        // is nothing to clean, so do not present them as leftovers.
        return;
    }
    if let Some(app) = index.match_name(leaf) {
        traces.push(AppTrace {
            kind: TraceKind::Registry,
            status: TraceStatus::Installed,
            app,
            location,
            group,
            cleanable: false,
        });
        return;
    }
    let mut evidence = KeyEvidence::default();
    let mut budget = 128usize;
    scan_registry_tree_evidence(index, hive, &full_path, 4, &mut budget, &mut evidence);
    if evidence.windows_owned {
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
    if let Some(app) = evidence.installed_app {
        traces.push(AppTrace {
            kind: TraceKind::Registry,
            status: TraceStatus::Installed,
            app,
            location,
            group,
            cleanable: false,
        });
        return;
    }
    if let Some(owner) = service_owner_for_key(index, leaf) {
        let (status, app) = match owner {
            ServiceMatch::Installed(app) => (TraceStatus::Installed, app),
            ServiceMatch::Protected => (TraceStatus::Protected, leaf.to_string()),
        };
        traces.push(AppTrace {
            kind: TraceKind::Registry,
            status,
            app,
            location,
            group,
            cleanable: false,
        });
        return;
    }
    traces.push(AppTrace {
        kind: TraceKind::Registry,
        status: TraceStatus::Leftover,
        app: leaf.to_string(),
        location,
        group,
        cleanable: true,
    });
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
        scan_registry_key(
            index,
            traces,
            seen,
            hive,
            hive_name,
            display_prefix,
            base,
            &name,
        );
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

fn is_reparse_point(meta: &fs::Metadata) -> bool {
    use std::os::windows::fs::MetadataExt;
    const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x400;
    meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0
}

fn scan_folder_root(
    index: &InstalledIndex,
    traces: &mut Vec<AppTrace>,
    seen: &mut HashSet<String>,
    base: &Path,
    group: &str,
    protected: fn(&str) -> bool,
) {
    let Ok(entries) = fs::read_dir(base) else {
        return;
    };
    let mut folders: Vec<(String, PathBuf)> = entries
        .flatten()
        .filter_map(|entry| {
            let path = entry.path();
            let meta = fs::symlink_metadata(&path).ok()?;
            if !meta.file_type().is_dir() || is_reparse_point(&meta) {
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
        if protected(&name) {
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
        } else if let Some(app) = index.folder_contains_installed_app(&path) {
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

fn scan_appdata_root(
    index: &InstalledIndex,
    traces: &mut Vec<AppTrace>,
    seen: &mut HashSet<String>,
    base: &Path,
    group: &str,
) {
    scan_folder_root(index, traces, seen, base, group, is_protected_appdata_name);
}

fn scan_programdata_root(
    index: &InstalledIndex,
    traces: &mut Vec<AppTrace>,
    seen: &mut HashSet<String>,
    base: &Path,
) {
    scan_folder_root(
        index,
        traces,
        seen,
        base,
        "ProgramData",
        is_protected_programdata_name,
    );
}

// --------------------------------------------------------------- services

fn resolve_service_image(image: &str) -> Option<PathBuf> {
    if let Some(exe) = exe_from_command(image) {
        if let Some(path) = resolve_image_file(&exe.to_string_lossy()) {
            return Some(path);
        }
        if exe.is_file() {
            return Some(exe);
        }
    }
    resolve_image_file(image)
}

fn service_display_label(name: &str, display: &str) -> String {
    let trimmed = display.trim().trim_matches('"');
    if trimmed.is_empty() || trimmed.starts_with('@') {
        name.to_string()
    } else {
        trimmed.to_string()
    }
}

fn is_protected_service_name(name: &str) -> bool {
    is_protected(name, &["microsoft", "windows"]) || is_vendor(name)
}

/// Classify one entry under `HKLM\SYSTEM\CurrentControlSet\Services`.
///
/// Installed ownership is checked first (install folders, executables and
/// version/INF metadata), then Windows/Microsoft/vendor protection. Anything
/// left is a service whose program is no longer installed.
fn classify_service(
    index: &InstalledIndex,
    name: &str,
    display: &str,
    image: &str,
    service_dll: &str,
) -> (TraceStatus, String) {
    let label = service_display_label(name, display);
    let mut effective_image = if image.trim().is_empty() {
        service_dll.trim().to_string()
    } else {
        image.trim().to_string()
    };
    // A few services run inside svchost.exe and register their real code via
    // Parameters\ServiceDll. When that DLL lives outside Windows, use it as
    // the identifying binary instead of the shared Windows host.
    if !service_dll.trim().is_empty() {
        let host_path = resolve_service_image(image);
        let dll_path = resolve_service_image(service_dll);
        if host_path.as_deref().is_some_and(path_inside_windows_dir)
            && dll_path
                .as_deref()
                .is_some_and(|path| !path_inside_windows_dir(path))
        {
            effective_image = service_dll.trim().to_string();
        }
    }
    let image_path = resolve_service_image(&effective_image);

    let mut metadata = format!("{} {}", name, display);
    if !effective_image.is_empty() {
        metadata.push(' ');
        metadata.push_str(&effective_image);
    }
    if !service_dll.trim().is_empty() && !effective_image.eq_ignore_ascii_case(service_dll.trim()) {
        metadata.push(' ');
        metadata.push_str(service_dll);
    }
    if let Some(inf) = inf_path_from_display(display) {
        if let Some(text) = read_text_file_limited(&inf, 256 * 1024) {
            metadata.push(' ');
            metadata.push_str(&text);
        }
    }
    if let Some(path) = image_path.as_deref() {
        metadata.push(' ');
        metadata.push_str(&path.to_string_lossy());
        let info = crate::core::file_version_info(path);
        metadata.push_str(&format!(
            " {} {} {} {}",
            info.description, info.product, info.company, info.version
        ));
    }

    if let Some(app) = index.value_matches_installed(&effective_image) {
        return (TraceStatus::Installed, app);
    }
    if let Some(app) = index.value_matches_installed(image) {
        return (TraceStatus::Installed, app);
    }
    if let Some(app) = index.match_metadata(&metadata) {
        return (TraceStatus::Installed, app);
    }
    if let Some(app) = index.match_name(display) {
        return (TraceStatus::Installed, app);
    }
    if let Some(app) = index.match_name(name) {
        return (TraceStatus::Installed, app);
    }

    if image_path.as_deref().is_some_and(path_inside_windows_dir)
        || text_references_windows(&metadata)
        || is_protected_service_name(name)
        || is_protected_service_name(display)
        || is_vendor(&effective_image)
    {
        return (TraceStatus::Protected, label);
    }
    // Unknown entries without a usable executable path are kept protected so
    // a malformed service record is never offered for deletion.
    let trimmed = effective_image.trim();
    if trimmed.is_empty()
        || (image_path.is_none()
            && !trimmed.contains('\\')
            && !trimmed.contains('/')
            && !trimmed.contains(':'))
    {
        return (TraceStatus::Protected, label);
    }
    (TraceStatus::Leftover, label)
}

fn scan_services(index: &InstalledIndex, traces: &mut Vec<AppTrace>, seen: &mut HashSet<String>) {
    let Ok(root) = RegKey::predef(HKEY_LOCAL_MACHINE).open_subkey_with_flags(
        r"SYSTEM\CurrentControlSet\Services",
        KEY_READ | KEY_WOW64_64KEY,
    ) else {
        return;
    };
    let mut names: Vec<String> = root.enum_keys().flatten().collect();
    names.sort_by_key(|name| name.to_lowercase());
    for name in names {
        let Ok(key) = root.open_subkey_with_flags(&name, KEY_READ | KEY_WOW64_64KEY) else {
            continue;
        };
        let display = value_string_from_key(&key, "DisplayName").unwrap_or_default();
        let image = value_string_from_key(&key, "ImagePath").unwrap_or_default();
        let service_dll = key
            .open_subkey_with_flags("Parameters", KEY_READ | KEY_WOW64_64KEY)
            .ok()
            .and_then(|parameters| value_string_from_key(&parameters, "ServiceDll"))
            .unwrap_or_default();
        if display.trim().is_empty() && image.trim().is_empty() && service_dll.trim().is_empty() {
            continue;
        }
        let location = format!(r"HKLM\SYSTEM\CurrentControlSet\Services\{}", name);
        if !seen.insert(format!("svc|{}", location.to_lowercase())) {
            continue;
        }
        let (status, app) = classify_service(index, &name, &display, &image, &service_dll);
        traces.push(AppTrace {
            kind: TraceKind::Service,
            status,
            app,
            location,
            group: "Services".to_string(),
            cleanable: status == TraceStatus::Leftover,
        });
    }
}

/// Scan the uninstall entries, top-level software registry keys, AppData
/// folders and Windows services, classifying each item against the currently
/// installed apps.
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

    // Windows services (and drivers) registered under CurrentControlSet.
    scan_services(&index, &mut traces, &mut seen);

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

    // Machine-wide application data (for example Firefox's
    // `ProgramData\Mozilla-<GUID>` update/uninstall folder). Windows service
    // and Installer folders are marked protected by the scanner.
    if let Ok(base) = env::var("ProgramData") {
        if !base.trim().is_empty() {
            let base = PathBuf::from(base);
            if base.is_dir() {
                scan_programdata_root(&index, &mut traces, &mut seen, &base);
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
    let leftover_services = traces
        .iter()
        .filter(|t| t.cleanable && t.kind == TraceKind::Service)
        .count();
    let leftovers = leftover_registry + leftover_appdata + leftover_services;

    log(&format!(
        "Registry, AppData & services scan: {} installed item(s), {} leftover(s) ({} registry, {} AppData, {} service(s)), {} protected.",
        installed, leftovers, leftover_registry, leftover_appdata, leftover_services, protected
    ));

    Ok(Report {
        traces,
        installed,
        leftovers,
        leftover_registry,
        leftover_appdata,
        leftover_services,
        protected,
    })
}

// ------------------------------------------------------------------- cleanup

#[derive(Clone, Debug, Default)]
pub struct CleanSummary {
    pub removed_registry: usize,
    pub removed_appdata: usize,
    pub removed_services: usize,
    pub failed: usize,
    pub failures: Vec<String>,
}

impl CleanSummary {
    pub fn removed(&self) -> usize {
        self.removed_registry + self.removed_appdata + self.removed_services
    }
}

fn service_name_from_location(location: &str) -> Option<&str> {
    let prefix = r"HKLM\SYSTEM\CurrentControlSet\Services\";
    let name = location.get(prefix.len()..)?;
    if !location
        .get(..prefix.len())
        .is_some_and(|head| head.eq_ignore_ascii_case(prefix))
        || name.is_empty()
        || name.contains('\\')
    {
        return None;
    }
    Some(name)
}

/// Remove a service through the Service Control Manager. Deleting through the
/// SCM also lets Windows clean up the service's registry key correctly.
fn delete_service(name: &str) -> Result<(), String> {
    use windows::core::PCWSTR;
    use windows::Win32::System::Services::{
        CloseServiceHandle, DeleteService, OpenSCManagerW, OpenServiceW, SC_MANAGER_CONNECT,
        SERVICE_ALL_ACCESS,
    };

    let wide: Vec<u16> = name.encode_utf16().chain(std::iter::once(0)).collect();
    unsafe {
        let scm = OpenSCManagerW(PCWSTR::null(), PCWSTR::null(), SC_MANAGER_CONNECT)
            .map_err(|e| e.to_string())?;
        let result = match OpenServiceW(scm, PCWSTR(wide.as_ptr()), SERVICE_ALL_ACCESS) {
            Ok(service) => {
                let deleted = DeleteService(service).map_err(|e| e.to_string());
                let _ = CloseServiceHandle(service);
                deleted
            }
            Err(error) => Err(error.to_string()),
        };
        let _ = CloseServiceHandle(scm);
        result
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
                let Ok(meta) = fs::symlink_metadata(path) else {
                    summary.removed_appdata += 1;
                    continue;
                };
                if is_reparse_point(&meta) {
                    summary.failed += 1;
                    summary
                        .failures
                        .push(format!("{}: is a link or reparse point", trace.location));
                    continue;
                }
                if !meta.file_type().is_dir() {
                    summary.failed += 1;
                    summary
                        .failures
                        .push(format!("{}: is not a folder", trace.location));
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
            TraceKind::Service => {
                let Some(name) = service_name_from_location(&trace.location) else {
                    summary.failed += 1;
                    summary
                        .failures
                        .push(format!("{}: unsupported service path", trace.location));
                    continue;
                };
                match delete_service(name) {
                    Ok(()) => {
                        summary.removed_services += 1;
                        log(&format!("Removed service: {}", trace.location));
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
        "Cleanup finished: {} removed ({} registry, {} AppData, {} service(s)), {} failed.",
        summary.removed(),
        summary.removed_registry,
        summary.removed_appdata,
        summary.removed_services,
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
    fn matches_installed_app_compounds_without_partial_word_false_positives() {
        let root =
            std::env::temp_dir().join(format!("pusa_compound_match_test_{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).unwrap();
        let dotnet_exe = root.join("dotnet-runtime-7.0.20-win-x64.exe");
        fs::write(&dotnet_exe, b"MZ").unwrap();
        let dotnet_exe_text = dotnet_exe.to_string_lossy().to_string();
        let location = root.to_string_lossy().to_string();
        let apps = vec![
            app("PuTTY release 0.84 (64-bit)", "Simon Tatham", &location),
            app("Cloudflare One Client", "Cloudflare, Inc.", &location),
            app("SparkProxy VPN", "SparkProxy Community", &location),
            AppInfo {
                name: "Microsoft .NET Runtime - 7.0.20 (x64)".to_string(),
                publisher: "Microsoft Corporation".to_string(),
                install_location: location.clone(),
                display_icon: format!("{},0", dotnet_exe_text),
                uninstall_string: format!("\"{}\" /uninstall", dotnet_exe_text),
                ..Default::default()
            },
            app("FileSqueezer", "Amin Ismayilov", &location),
            app(
                "Microsoft Visual Studio Build Tools 2022",
                "Microsoft Corporation",
                &location,
            ),
        ];
        let index = InstalledIndex::build(&apps);
        assert_eq!(
            index.match_name("SimonTatham").as_deref(),
            Some("PuTTY release 0.84 (64-bit)")
        );
        assert_eq!(
            index.match_name("com.cloudflare").as_deref(),
            Some("Cloudflare One Client")
        );
        assert_eq!(
            index.match_name("SparkProxy Tunnel").as_deref(),
            Some("SparkProxy VPN")
        );
        assert_eq!(
            index.match_name("com.sparkproxy").as_deref(),
            Some("SparkProxy VPN")
        );
        assert_eq!(
            index.match_name("dotnet").as_deref(),
            Some("Microsoft .NET Runtime - 7.0.20 (x64)")
        );
        assert_eq!(index.match_name("Visual Studio Setup"), None);
        assert_eq!(index.match_name("files"), None);
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn protects_windows_and_driver_entries() {
        assert!(is_protected_registry_name("Microsoft"));
        assert!(is_protected_registry_name("AppDataLow"));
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
        assert!(is_protected_programdata_name("Microsoft"));
        assert!(is_protected_programdata_name("Package Cache"));
        assert!(is_protected_programdata_name("SoftwareDistribution"));
        assert!(is_protected_programdata_name("USOPrivate"));
        assert!(is_protected_programdata_name("USOShared"));
        assert!(is_protected_programdata_name("regid.1986-12.com.adobe"));
        assert!(is_protected_programdata_name("Realtek"));
        assert!(!is_protected_programdata_name(
            "Mozilla-1de4eec8-1241-4177-a864-e594e8d1fb38"
        ));
    }

    #[test]
    fn programdata_folders_are_matched_or_reported_as_leftovers() {
        let root =
            std::env::temp_dir().join(format!("pusa_programdata_scan_{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let pd = root.join("ProgramData");
        let apps_root = root.join("apps");
        let adobe_dir = apps_root.join("Adobe Acrobat");
        let firefox_dir = apps_root.join("Mozilla Firefox");
        for dir in [&adobe_dir, &firefox_dir] {
            fs::create_dir_all(dir).unwrap();
        }
        let mozilla = "Mozilla-1de4eec8-1241-4177-a864-e594e8d1fb38";
        for name in [
            mozilla,
            "Microsoft",
            "Package Cache",
            "SoftwareDistribution",
            "USOPrivate",
            "regid.1986-12.com.adobe",
            "Adobe",
        ] {
            fs::create_dir_all(pd.join(name)).unwrap();
        }
        let installed = app(
            "Adobe Acrobat Reader",
            "Adobe Inc.",
            &adobe_dir.to_string_lossy(),
        );
        let index = InstalledIndex::build(&[installed]);
        let mut traces = Vec::new();
        let mut seen = HashSet::new();
        scan_programdata_root(&index, &mut traces, &mut seen, &pd);

        let by_name = |name: &str| {
            traces
                .iter()
                .find(|trace| trace.app == name)
                .unwrap_or_else(|| panic!("missing trace for {name}"))
        };
        let firefox = by_name(mozilla);
        assert_eq!(firefox.status, TraceStatus::Leftover);
        assert!(firefox.cleanable);
        assert_eq!(firefox.group, "ProgramData");
        assert_eq!(firefox.location, pd.join(mozilla).to_string_lossy());
        let adobe = by_name("Adobe Acrobat Reader");
        assert_eq!(adobe.status, TraceStatus::Installed);
        assert!(!adobe.cleanable);
        for name in [
            "Microsoft",
            "Package Cache",
            "SoftwareDistribution",
            "USOPrivate",
            "regid.1986-12.com.adobe",
        ] {
            assert_eq!(by_name(name).status, TraceStatus::Protected, "{name}");
            assert!(!by_name(name).cleanable, "{name}");
        }

        // Once Firefox is installed its ProgramData folder is no longer a
        // leftover.
        let firefox_installed = app("Mozilla Firefox", "Mozilla", &firefox_dir.to_string_lossy());
        let index = InstalledIndex::build(&[firefox_installed]);
        let mut traces = Vec::new();
        let mut seen = HashSet::new();
        scan_programdata_root(&index, &mut traces, &mut seen, &pd);
        let firefox = traces
            .iter()
            .find(|trace| trace.location == pd.join(mozilla).to_string_lossy())
            .unwrap();
        assert_eq!(firefox.status, TraceStatus::Installed);
        assert_eq!(firefox.app, "Mozilla Firefox");
        assert!(!firefox.cleanable);
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn detects_windows_owned_value_paths() {
        assert!(text_references_windows(
            r"C:\ProgramData\Microsoft\Windows Defender\Platform\4.18\host.json"
        ));
        assert!(text_references_windows(
            r"C:\Windows\System32\drivers\example.sys"
        ));
        assert!(!text_references_windows(
            r"C:\Program Files\Google\Chrome\Application\chrome.exe"
        ));
        assert!(!text_references_windows(""));
    }

    #[test]
    fn matches_driver_metadata_and_install_locations_to_installed_apps() {
        let root =
            std::env::temp_dir().join(format!("pusa_driver_index_test_{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let app_dir = root.join("OpenVPN");
        fs::create_dir_all(&app_dir).unwrap();
        let exe = app_dir.join("openvpn.exe");
        fs::write(&exe, b"x").unwrap();
        let app = app(
            "OpenVPN 2.6.6-I001 amd64",
            "OpenVPN Technologies",
            &app_dir.to_string_lossy(),
        );
        let index = InstalledIndex::build(&[app.clone()]);
        assert_eq!(
            index
                .match_metadata("Copyright (C) 2002-2014 OpenVPN Technologies, Inc.")
                .as_deref(),
            Some("OpenVPN 2.6.6-I001 amd64")
        );
        let exe_text = exe.to_string_lossy().to_string();
        assert_eq!(
            index.value_matches_installed(&exe_text).as_deref(),
            Some("OpenVPN 2.6.6-I001 amd64")
        );
        assert_eq!(
            index.folder_contains_installed_app(&app_dir).as_deref(),
            Some("OpenVPN 2.6.6-I001 amd64")
        );
        assert!(matches!(
            service_owner_from_metadata(
                &index,
                "TAP-Windows Adapter V9 OpenVPN Technologies INF",
                None
            ),
            Some(ServiceMatch::Installed(_))
        ));
        assert!(matches!(
            service_owner_from_metadata(
                &index,
                r"C:\ProgramData\Microsoft\Windows Defender\Platform\x.json",
                None
            ),
            Some(ServiceMatch::Protected)
        ));
        assert!(service_owner_from_metadata(&index, "Some unrelated driver", None).is_none());
        let _ = fs::remove_dir_all(&root);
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
    fn per_user_install_location_is_not_a_leftover() {
        let root =
            std::env::temp_dir().join(format!("pusa_per_user_install_{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let appdata = root.join("Local").join("PowerToys");
        fs::create_dir_all(&appdata).unwrap();
        fs::write(appdata.join("PowerToys.exe"), b"MZ").unwrap();
        let location = appdata.to_string_lossy().to_string();

        let user_entry = AppInfo {
            name: "PowerToys (Preview) x64".to_string(),
            publisher: "Microsoft Corporation".to_string(),
            install_location: location.clone(),
            ..Default::default()
        };
        let index = InstalledIndex::build(&[user_entry]);
        assert_eq!(
            index.match_name("PowerToys").as_deref(),
            Some("PowerToys (Preview) x64")
        );
        assert_eq!(
            index.folder_contains_installed_app(&appdata).as_deref(),
            Some("PowerToys (Preview) x64")
        );

        // A system-component duplicate is not used for name matching, but its
        // install folder still proves the AppData directory belongs to an app.
        let system_entry = AppInfo {
            name: "PowerToys (Preview)".to_string(),
            install_location: location,
            system_component: true,
            ..Default::default()
        };
        let index = InstalledIndex::build(&[system_entry]);
        assert!(index.match_name("PowerToys").is_none());
        assert_eq!(
            index.folder_contains_installed_app(&appdata).as_deref(),
            Some("PowerToys (Preview)")
        );
        let _ = fs::remove_dir_all(&root);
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
    fn removes_an_empty_appdata_leftover_folder() {
        let root =
            std::env::temp_dir().join(format!("pusa_empty_leftover_test_{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).unwrap();
        let trace = AppTrace {
            kind: TraceKind::AppData,
            status: TraceStatus::Leftover,
            app: "OldApp".to_string(),
            location: root.to_string_lossy().to_string(),
            group: "Roaming".to_string(),
            cleanable: true,
        };
        let log: Log = std::sync::Arc::new(|_| {});
        let summary = clean(&[trace], &log);
        assert_eq!(summary.removed_appdata, 1);
        assert_eq!(summary.failed, 0);
        assert!(!root.exists());
    }

    #[test]
    fn empty_appdata_folders_keep_installed_apps_but_drop_false_name_matches() {
        let root =
            std::env::temp_dir().join(format!("pusa_empty_appdata_scan_{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let roaming = root.join("Roaming");
        let apps = root.join("apps");
        let vc_dir = apps.join("VC");
        let program_files = apps.join("Program Files (x86)");
        let slack_dir = apps.join("Slack");
        let code_dir = apps.join("Code");
        fs::create_dir_all(roaming.join("files")).unwrap();
        fs::create_dir_all(roaming.join("Visual Studio Setup")).unwrap();
        fs::create_dir_all(roaming.join("Microsoft")).unwrap();
        fs::create_dir_all(roaming.join("Slack")).unwrap();
        fs::create_dir_all(roaming.join("Code")).unwrap();
        for dir in [&vc_dir, &program_files, &slack_dir, &code_dir] {
            fs::create_dir_all(dir).unwrap();
        }
        let apps = vec![
            app(
                "Microsoft Visual C++ 2005 Redistributable",
                "Microsoft Corporation",
                &vc_dir.to_string_lossy(),
            ),
            app(
                "iVMS-4200",
                "Hangzhou Hikvision Digital Technology Co., Ltd.",
                &program_files.to_string_lossy(),
            ),
            app("Slack", "Slack Technologies", &slack_dir.to_string_lossy()),
            app(
                "Microsoft Visual Studio Code",
                "Microsoft Corporation",
                &code_dir.to_string_lossy(),
            ),
        ];
        let index = InstalledIndex::build(&apps);
        let mut traces = Vec::new();
        let mut seen = HashSet::new();
        scan_appdata_root(&index, &mut traces, &mut seen, &roaming, "Roaming");

        let by_name = |name: &str| {
            traces
                .iter()
                .find(|trace| trace.app == name)
                .unwrap_or_else(|| panic!("missing trace for {name}"))
        };
        for name in ["files", "Visual Studio Setup"] {
            let trace = by_name(name);
            assert_eq!(trace.status, TraceStatus::Leftover, "{name}");
            assert!(trace.cleanable, "{name}");
        }
        let slack = by_name("Slack");
        assert_eq!(slack.status, TraceStatus::Installed);
        assert!(!slack.cleanable);
        let code = by_name("Microsoft Visual Studio Code");
        assert_eq!(code.status, TraceStatus::Installed);
        assert!(!code.cleanable);
        let protected = by_name("Microsoft");
        assert_eq!(protected.status, TraceStatus::Protected);
        assert!(!protected.cleanable);
        let _ = fs::remove_dir_all(&root);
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

    #[test]
    fn maps_service_locations_to_service_names() {
        assert_eq!(
            service_name_from_location(r"HKLM\SYSTEM\CurrentControlSet\Services\OldVendorSvc"),
            Some("OldVendorSvc")
        );
        assert_eq!(
            service_name_from_location(r"hklm\system\currentcontrolset\services\OldVendorSvc"),
            Some("OldVendorSvc")
        );
        assert_eq!(
            service_name_from_location(
                r"HKLM\SYSTEM\CurrentControlSet\Services\OldVendorSvc\Parameters"
            ),
            None
        );
        assert_eq!(
            service_name_from_location(r"HKLM\SYSTEM\CurrentControlSet\Services\"),
            None
        );
        assert_eq!(
            service_name_from_location(r"HKLM\SOFTWARE\OldVendorSvc"),
            None
        );
    }

    #[test]
    fn classifies_services_as_installed_protected_or_leftover() {
        let root =
            std::env::temp_dir().join(format!("pusa_service_classify_{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let app_dir = root.join("DemoApp");
        fs::create_dir_all(&app_dir).unwrap();
        let exe = app_dir.join("DemoAppService.exe");
        fs::write(&exe, b"MZ").unwrap();
        let installed = app(
            "DemoApplication",
            "Demo Software",
            &app_dir.to_string_lossy(),
        );
        let index = InstalledIndex::build(&[installed]);

        let service_exe = exe.to_string_lossy().to_string();
        let (status, owner) = classify_service(
            &index,
            "DemoAppSvc",
            "DemoApplication Service",
            &format!("\"{}\" --service", service_exe),
            "",
        );
        assert_eq!(status, TraceStatus::Installed);
        assert_eq!(owner, "DemoApplication");

        let (status, _) = classify_service(
            &index,
            "DiskSvc",
            "Disk Service",
            r"\SystemRoot\System32\drivers\disk.sys",
            "",
        );
        assert_eq!(status, TraceStatus::Protected);

        let (status, _) = classify_service(
            &index,
            "OldVendorSvc",
            "Old Vendor Background Service",
            r"C:\Program Files\Old Vendor\OldApp\service.exe",
            "",
        );
        assert_eq!(status, TraceStatus::Leftover);

        let (status, _) = classify_service(&index, "UnknownSvc", "Unknown Service", "", "");
        assert_eq!(status, TraceStatus::Protected);

        let _ = fs::remove_dir_all(&root);
    }
}
