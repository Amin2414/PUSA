//! Discover installed applications, capture their files/registry/OS integration
//! and drive the Rust setup builder.

use std::collections::{HashMap, HashSet};
use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use pusa_shared::{RegKeyData, RegRoot, RegValueData, RegValueKind};
use regex::Regex;
use serde::{Deserialize, Serialize};
use winreg::enums::*;
use winreg::{RegKey, RegValue, HKEY};

use windows::core::{Interface, BSTR, HSTRING, VARIANT};
use windows::Win32::NetworkManagement::WindowsFirewall::{
    INetFwPolicy2, INetFwRule, NetFwPolicy2, NET_FW_PROFILE2_ALL, NET_FW_PROFILE2_DOMAIN,
    NET_FW_PROFILE2_PRIVATE, NET_FW_PROFILE2_PUBLIC, NET_FW_RULE_DIR_IN,
};
use windows::Win32::System::ApplicationInstallationAndServicing::{
    MsiInstallProductW, MsiSetInternalUI, INSTALLUILEVEL_NONE,
};
use windows::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED,
};
use windows::Win32::System::Ole::IEnumVARIANT;
use windows::Win32::System::TaskScheduler::{
    ITaskFolder, ITaskService, TaskScheduler, TASK_ENUM_HIDDEN,
};

use crate::core::{self, Log};
use crate::progress;
use crate::setup;

// ---------------------------------------------------------------- data model

#[derive(Clone, Debug, Default)]
pub struct AppInfo {
    pub name: String,
    pub version: String,
    pub publisher: String,
    pub install_location: String,
    pub uninstall_string: String,
    pub display_icon: String,
    pub hive: String,
    pub uninstall_key: String,
    pub reg_path: String,
    /// True when Windows marks the entry as a system component.
    pub system_component: bool,
    /// True for Microsoft Store packages discovered through package
    /// management instead of the classic Uninstall registry.
    pub is_store: bool,
    pub package_family_name: String,
    pub package_name: String,
    pub package_full_name: String,
    pub store_product_id: String,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct TaskInfo {
    pub name: String,
    pub path: String,
    pub file: String,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct FirewallRule {
    pub name: String,
    pub direction: String,
    pub action: String,
    pub enabled: String,
    pub profile: String,
    pub protocol: String,
    pub localport: String,
    pub remoteport: String,
    pub program: String,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct EnvVar {
    pub kind: String,
    pub scope: String,
    pub name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub value: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub original: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub entries: Option<Vec<String>>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct DriverInfo {
    pub name: String,
    pub sys: String,
    pub file: String,
    pub display_name: String,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct ServiceInfo {
    pub name: String,
    pub image_rel: String,
    pub args: String,
    pub display_name: String,
    pub object_name: String,
    pub description: String,
    pub group: String,
    #[serde(rename = "type")]
    pub service_type: Option<u32>,
    pub start: Option<u32>,
    pub error_control: Option<u32>,
    pub tag: Option<u32>,
    pub delayed: Option<u32>,
    pub sid_type: Option<u32>,
    pub failure_flag: Option<u32>,
    pub failure_actions: Vec<u8>,
    pub depend: Vec<String>,
    pub privileges: Vec<String>,
    pub driver: bool,
    pub file: String,
}

#[derive(Clone, Debug, Default)]
pub struct MsiProduct {
    pub product_code: String,
    pub msi: String,
    pub transforms: Vec<String>,
    pub display_name: String,
    pub version: String,
}

// ------------------------------------------------------------- registry utils

fn raw_to_string(rv: &RegValue) -> String {
    match rv.vtype {
        REG_SZ | REG_EXPAND_SZ => {
            let units: Vec<u16> = rv
                .bytes
                .chunks_exact(2)
                .map(|c| u16::from_le_bytes([c[0], c[1]]))
                .collect();
            String::from_utf16_lossy(&units)
                .trim_end_matches('\0')
                .to_string()
        }
        REG_MULTI_SZ => {
            let units: Vec<u16> = rv
                .bytes
                .chunks_exact(2)
                .map(|c| u16::from_le_bytes([c[0], c[1]]))
                .collect();
            String::from_utf16_lossy(&units)
        }
        _ => String::new(),
    }
}

fn multi_string(rv: &RegValue) -> Vec<String> {
    let s = raw_to_string(rv);
    s.split('\0')
        .map(str::trim)
        .filter(|x| !x.is_empty())
        .map(str::to_string)
        .collect()
}

fn reg_dword(rv: &RegValue) -> Option<u32> {
    if rv.bytes.len() >= 4 {
        Some(u32::from_le_bytes([
            rv.bytes[0],
            rv.bytes[1],
            rv.bytes[2],
            rv.bytes[3],
        ]))
    } else {
        None
    }
}

fn reg_read_string(key: &RegKey, name: &str) -> String {
    key.get_raw_value(name)
        .map(|v| raw_to_string(&v))
        .unwrap_or_default()
}

fn reg_read_dword(key: &RegKey, name: &str) -> Option<u32> {
    key.get_raw_value(name).ok().and_then(|v| reg_dword(&v))
}

fn open_key(root: HKEY, path: &str) -> Option<RegKey> {
    RegKey::predef(root)
        .open_subkey_with_flags(path, KEY_READ | KEY_WOW64_64KEY)
        .ok()
}

const UNINSTALL_PATHS: [(HKEY, &str); 3] = [
    (
        HKEY_LOCAL_MACHINE,
        r"SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall",
    ),
    (
        HKEY_LOCAL_MACHINE,
        r"SOFTWARE\WOW6432Node\Microsoft\Windows\CurrentVersion\Uninstall",
    ),
    (
        HKEY_CURRENT_USER,
        r"SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall",
    ),
];

fn norm_key(name: &str) -> String {
    let s = name.to_lowercase();
    let re1 = Regex::new(r"\b\d+(?:\.\d+)+\b").unwrap();
    let s = re1.replace_all(&s, "");
    let re2 = Regex::new(r"\b(?:x\d+|\d+bit|beta|rc?|release|version)\b").unwrap();
    let s = re2.replace_all(&s, "");
    s.chars().filter(|c| c.is_ascii_alphanumeric()).collect()
}

fn clean_name(s: &str) -> String {
    s.chars()
        .filter(|c| c.is_ascii_alphanumeric())
        .flat_map(char::to_lowercase)
        .collect()
}

pub fn list_installed_apps() -> Result<Vec<AppInfo>, String> {
    let mut apps = Vec::new();
    for (hk, base) in UNINSTALL_PATHS {
        let hive_name = if hk == HKEY_LOCAL_MACHINE {
            "HKLM"
        } else {
            "HKCU"
        };
        let Some(root) = open_key(hk, base) else {
            continue;
        };
        for name in root.enum_keys().flatten() {
            let full = format!("{}\\{}", base, name);
            let Some(k) = open_key(hk, &full) else {
                continue;
            };
            let display = reg_read_string(&k, "DisplayName");
            if display.trim().is_empty() {
                continue;
            }
            apps.push(AppInfo {
                name: display,
                version: reg_read_string(&k, "DisplayVersion"),
                publisher: reg_read_string(&k, "Publisher"),
                install_location: reg_read_string(&k, "InstallLocation"),
                uninstall_string: reg_read_string(&k, "UninstallString"),
                display_icon: reg_read_string(&k, "DisplayIcon"),
                hive: hive_name.to_string(),
                uninstall_key: name,
                reg_path: format!("{}\\{}", hive_name, full),
                system_component: reg_read_dword(&k, "SystemComponent").unwrap_or(0) == 1,
                ..Default::default()
            });
        }
    }

    let mut seen = HashSet::new();
    let mut out = Vec::new();
    for a in apps {
        if seen.insert((a.name.to_lowercase(), a.version.clone())) {
            out.push(a);
        }
    }
    out.extend(crate::store::list_store_apps());
    out.sort_by(|a, b| {
        a.name
            .to_lowercase()
            .cmp(&b.name.to_lowercase())
            .then_with(|| b.is_store.cmp(&a.is_store))
    });
    Ok(dedupe_apps(out))
}

fn dedupe_apps(apps: Vec<AppInfo>) -> Vec<AppInfo> {
    let mut group: HashMap<String, AppInfo> = HashMap::new();
    let mut order: Vec<String> = Vec::new();
    for a in apps {
        let key = {
            let k = norm_key(&a.name);
            if k.is_empty() {
                a.name.to_lowercase()
            } else {
                k
            }
        };
        if !group.contains_key(&key) {
            order.push(key.clone());
            group.insert(key, a);
            continue;
        }
        let cur = group.get(&key).unwrap();
        // A system-component entry is hidden from Apps & Features and the
        // leftovers index ignores it. When the same application also has a
        // real uninstall entry (for example an HKLM component entry plus an
        // HKCU per-user entry), the visible entry must win so the app stays
        // installed instead of its AppData folder being reported as leftover.
        if a.system_component != cur.system_component {
            if !a.system_component && cur.system_component {
                group.insert(key, a);
            }
            continue;
        }
        // A Store package entry is more useful than a classic entry that only
        // points at the protected WindowsApps folder or has no readable files.
        if a.is_store != cur.is_store {
            if a.is_store && !cur.is_store {
                let folder = guess_install_folder(cur);
                let low = folder.to_lowercase();
                if folder.is_empty()
                    || low.contains("\\windowsapps")
                    || !folder_has_exe(Path::new(&folder), 3)
                {
                    group.insert(key, a);
                }
            } else {
                // A classic entry that actually has readable files is more
                // useful than the Store package entry sharing its name.
                let folder = guess_install_folder(&a);
                let low = folder.to_lowercase();
                if !folder.is_empty()
                    && !low.contains("\\windowsapps")
                    && folder_has_exe(Path::new(&folder), 3)
                {
                    group.insert(key, a);
                }
            }
            continue;
        }
        let a_folder = guess_install_folder(&a);
        let cur_folder = guess_install_folder(cur);
        let a_has = folder_has_exe(Path::new(&a_folder), 3);
        let cur_has = folder_has_exe(Path::new(&cur_folder), 3);
        if a_has && !cur_has
            || (a_has
                && cur_has
                && core::dir_size(Path::new(&a_folder)) > core::dir_size(Path::new(&cur_folder)))
        {
            group.insert(key, a);
        }
    }
    order.into_iter().filter_map(|k| group.remove(&k)).collect()
}

// ---------------------------------------------------------- folder discovery

const BIN_DIRS: [&str; 9] = [
    "bin", "bin32", "bin64", "32bit", "64bit", "amd64", "x64", "ia64", "arm64",
];

fn pub_root(dirpath: &Path) -> PathBuf {
    let mut dir = dirpath.to_path_buf();
    for _ in 0..3 {
        let is_bin = dir
            .file_name()
            .and_then(|s| s.to_str())
            .map(|s| BIN_DIRS.contains(&s.to_lowercase().as_str()))
            .unwrap_or(false);
        if is_bin {
            if let Some(parent) = dir.parent() {
                dir = parent.to_path_buf();
            } else {
                break;
            }
        } else {
            break;
        }
    }
    dir
}

fn program_files() -> Vec<PathBuf> {
    ["ProgramFiles", "ProgramFiles(x86)"]
        .iter()
        .filter_map(|v| env::var(v).ok())
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .collect()
}

fn folder_has_exe(folder: &Path, depth: u32) -> bool {
    let Ok(entries) = fs::read_dir(folder) else {
        return false;
    };
    let entries: Vec<_> = entries.flatten().collect();
    for e in &entries {
        if e.path().is_file()
            && e.file_name()
                .to_string_lossy()
                .to_lowercase()
                .ends_with(".exe")
        {
            return true;
        }
    }
    if depth > 1 {
        for e in &entries {
            if e.path().is_dir() && folder_has_exe(&e.path(), depth - 1) {
                return true;
            }
        }
    }
    false
}

fn find_programfiles_match(app_info: &AppInfo) -> String {
    let want = clean_name(&app_info.name);
    if want.is_empty() {
        return String::new();
    }
    let mut folders: Vec<(String, PathBuf)> = Vec::new();
    for pf in program_files() {
        if let Ok(entries) = fs::read_dir(&pf) {
            for e in entries.flatten() {
                let path = e.path();
                if path.is_dir() {
                    folders.push((clean_name(&e.file_name().to_string_lossy()), path));
                }
            }
        }
    }
    folders.sort_by(|a, b| a.0.cmp(&b.0));
    for test in [0u8, 1, 2] {
        for (d, folder) in &folders {
            let hit = match test {
                0 => d == &want,
                1 => want.contains(d),
                _ => d.contains(&want),
            };
            if hit && folder_has_exe(folder, 3) {
                return folder.to_string_lossy().to_string();
            }
        }
    }
    String::new()
}

pub fn guess_install_folder(app_info: &AppInfo) -> String {
    let loc = &app_info.install_location;
    if !loc.is_empty() && Path::new(loc).is_dir() {
        return core::normalize_path(Path::new(loc))
            .to_string_lossy()
            .to_string();
    }
    let un = app_info.uninstall_string.replace('"', "");
    for token in un.split_whitespace() {
        if token.to_lowercase().ends_with(".exe") && Path::new(token).is_file() {
            return pub_root(Path::new(token).parent().unwrap_or(Path::new(".")))
                .to_string_lossy()
                .to_string();
        }
    }
    let icon = &app_info.display_icon;
    if let Ok(re) = Regex::new(r#"^"?([^",]+\.exe)"#) {
        if let Some(m) = re.captures(icon) {
            let p = m.get(1).map(|m| m.as_str()).unwrap_or("");
            if Path::new(p).is_file() {
                return pub_root(Path::new(p).parent().unwrap_or(Path::new(".")))
                    .to_string_lossy()
                    .to_string();
            }
        }
    }
    find_programfiles_match(app_info)
}

/// Name fragments used by helper executables that Windows often registers as
/// an application icon (crash reporters, updaters, uninstallers). A shortcut
/// must never point at one of these when the real program is present.
const HELPER_HINTS: &[&str] = &[
    "crash",
    "reporter",
    "crashpad",
    "werfault",
    "handler",
    "helper",
    "service",
    "updat",
    "unins",
    "setup",
    "install",
    "repair",
    "telemetry",
    "diagnos",
    "diag",
    "elevat",
    "notif",
    "license",
    "registr",
    "report",
    "feedback",
    "support",
];

/// Command-line tools bundled with larger applications. They are real
/// executables but never the program the user launches.
const TOOL_EXES: &[&str] = &[
    "ffmpeg",
    "ffplay",
    "ffprobe",
    "7z",
    "7za",
    "7zg",
    "aria2c",
    "curl",
    "wget",
    "node",
    "npm",
    "python",
    "pythonw",
    "java",
    "javaw",
    "vc_redist.x64",
    "vcredist_x64",
    "dxsetup",
    "dxwebsetup",
];

/// Words of an application name, used to build its acronym ("Free Download
/// Manager" -> "fdm").
fn name_words(app_name: &str) -> Vec<String> {
    app_name
        .split(|c: char| !c.is_ascii_alphanumeric())
        .map(|word| word.to_lowercase())
        .filter(|word| word.len() >= 2)
        .collect()
}

fn is_helper_exe(stem: &str) -> bool {
    HELPER_HINTS.iter().any(|hint| stem.contains(hint))
}

fn is_tool_exe(stem: &str) -> bool {
    TOOL_EXES.iter().any(|tool| stem == *tool)
}

/// Score how likely `path` is the application's main executable.
///
/// The score prefers names matching the application name (including its
/// acronym, which catches "fdm.exe" for Free Download Manager), files in the
/// install root and larger binaries, and strongly penalises helper tools.
fn exe_rank(app_name: &str, path: &Path, root: &Path) -> i32 {
    let stem = path
        .file_stem()
        .map(|stem| clean_name(&stem.to_string_lossy()))
        .unwrap_or_default();
    if stem.is_empty() {
        return i32::MIN;
    }
    let want = clean_name(app_name);
    let words = name_words(app_name);
    let acronym: String = words
        .iter()
        .filter_map(|word| word.chars().next())
        .collect();
    let mut score = 0;
    if !want.is_empty() {
        if stem == want {
            score += 120;
        } else if acronym.len() >= 2 && stem == acronym {
            score += 100;
        } else if want.contains(&stem) && stem.len() >= 4 {
            score += 70;
        } else if stem.contains(&want) && want.len() >= 4 {
            score += 60;
        } else if words.iter().any(|word| clean_name(word) == stem) {
            score += 60;
        } else if acronym.len() >= 2 && stem.contains(&acronym) {
            score += 25;
        }
    }

    let depth = path
        .strip_prefix(root)
        .map(|rel| rel.components().count().saturating_sub(1))
        .unwrap_or(3)
        .min(4) as i32;
    score -= depth * 15;
    if depth == 0 {
        score += 15;
    }

    if is_helper_exe(&stem) {
        score -= 250;
    }
    if is_tool_exe(&stem) {
        score -= 150;
    }
    if let Ok(meta) = fs::metadata(path) {
        if meta.len() >= 1_000_000 {
            score += 20;
        } else if meta.len() < 150_000 {
            score -= 15;
        }
    }
    score
}

pub fn best_exe(app_info: &AppInfo, folder: &str) -> Option<String> {
    let root = Path::new(folder);
    let mut best: Option<(i32, String)> = None;
    for entry in walkdir::WalkDir::new(folder).into_iter().flatten() {
        if !entry.file_type().is_file() {
            continue;
        }
        let name = entry.file_name().to_string_lossy();
        if !name.to_lowercase().ends_with(".exe") {
            continue;
        }
        let score = exe_rank(&app_info.name, entry.path(), root);
        if best.as_ref().map(|(top, _)| score > *top).unwrap_or(true) {
            best = Some((score, entry.path().to_string_lossy().to_string()));
        }
    }
    best.filter(|(score, _)| *score >= 0).map(|(_, path)| path)
}

pub fn detect_main_exe(app_info: &AppInfo, folder: Option<&str>) -> Option<String> {
    let loc = folder
        .map(str::to_string)
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| app_info.install_location.clone());
    let folder_best = if !loc.is_empty() && Path::new(&loc).is_dir() {
        best_exe(app_info, &loc)
    } else {
        None
    };

    let icon = &app_info.display_icon;
    if let Ok(re) = Regex::new(r#"^"?([^",]+\.exe)"#) {
        if let Some(m) = re.captures(icon) {
            let p = m.get(1).map(|m| m.as_str()).unwrap_or("");
            if Path::new(p).is_file() {
                let stem = Path::new(p)
                    .file_stem()
                    .map(|stem| clean_name(&stem.to_string_lossy()))
                    .unwrap_or_default();
                // Some installers register a helper (Free Download Manager
                // points DisplayIcon at crashreporter.exe). In that case fall
                // back to the best executable found in the install folder.
                if !is_helper_exe(&stem) && !is_tool_exe(&stem) {
                    return Some(p.to_string());
                }
            }
        }
    }
    folder_best
}

// --------------------------------------------------------------- services

fn split_image_path(img: &str) -> (String, String) {
    let img = img.trim();
    if img.is_empty() {
        return (String::new(), String::new());
    }
    if let Some(rest) = img.strip_prefix('"') {
        if let Some(end) = rest.find('"') {
            return (rest[..end].to_string(), rest[end + 1..].trim().to_string());
        }
    }
    if let Some(sp) = img.find(' ') {
        (img[..sp].to_string(), img[sp + 1..].trim().to_string())
    } else {
        (img.to_string(), String::new())
    }
}

pub fn find_services_for_folder(folder: &str) -> Vec<ServiceInfo> {
    let folder = core::normalize_path(Path::new(folder))
        .to_string_lossy()
        .to_string();
    if folder.is_empty() || !Path::new(&folder).is_dir() {
        return Vec::new();
    }
    let base = folder.trim_end_matches('\\').to_lowercase();
    let Some(root) = open_key(HKEY_LOCAL_MACHINE, r"SYSTEM\CurrentControlSet\Services") else {
        return Vec::new();
    };
    let mut found = Vec::new();
    for name in root.enum_keys().flatten() {
        let Some(sk) = open_key(
            HKEY_LOCAL_MACHINE,
            &format!(r"SYSTEM\CurrentControlSet\Services\{}", name),
        ) else {
            continue;
        };
        let img = reg_read_string(&sk, "ImagePath");
        if img.is_empty() {
            continue;
        }
        let (exe, args) = split_image_path(&img);
        let exe = core::normalize_path(Path::new(&core::expand_env_vars(&exe)))
            .to_string_lossy()
            .to_string();
        let exe_low = exe.to_lowercase();
        if exe_low != base && !exe_low.starts_with(&format!("{}\\", base)) {
            continue;
        }
        let rel = core::strip_prefix_ci(&exe, &folder)
            .unwrap_or("")
            .to_string();
        let display_name = reg_read_string(&sk, "DisplayName");
        let object_name = reg_read_string(&sk, "ObjectName");
        let service_type = reg_read_dword(&sk, "Type");
        let depend = sk
            .get_raw_value("DependOnService")
            .map(|v| multi_string(&v))
            .unwrap_or_default()
            .into_iter()
            .filter(|d| d.to_lowercase() != name.to_lowercase())
            .collect();
        let privileges = sk
            .get_raw_value("RequiredPrivileges")
            .map(|v| multi_string(&v))
            .unwrap_or_default();
        let failure_actions = sk
            .get_raw_value("FailureActions")
            .map(|v| v.bytes.to_vec())
            .unwrap_or_default();
        found.push(ServiceInfo {
            name: name.clone(),
            image_rel: rel.replace('/', "\\"),
            args,
            display_name: if display_name.is_empty() {
                name.clone()
            } else {
                display_name
            },
            object_name: if object_name.is_empty() {
                "LocalSystem".to_string()
            } else {
                object_name
            },
            description: reg_read_string(&sk, "Description"),
            group: reg_read_string(&sk, "Group"),
            service_type,
            start: reg_read_dword(&sk, "Start"),
            error_control: reg_read_dword(&sk, "ErrorControl"),
            tag: reg_read_dword(&sk, "Tag"),
            delayed: reg_read_dword(&sk, "DelayedAutostart"),
            sid_type: reg_read_dword(&sk, "ServiceSidType"),
            failure_flag: reg_read_dword(&sk, "FailureActionsOnNonCrashFailures"),
            failure_actions,
            depend,
            privileges,
            driver: matches!(service_type, Some(1) | Some(2)),
            file: Path::new(&exe)
                .file_name()
                .map(|s| s.to_string_lossy().to_string())
                .unwrap_or_default(),
        });
    }
    found
}

// ------------------------------------------------------------------- MSI

fn pack_guid(guid: &str) -> Option<String> {
    let s: String = guid
        .trim()
        .trim_matches(['{', '}'])
        .chars()
        .filter(|c| *c != '-')
        .collect();
    if s.len() != 32 || !s.chars().all(|c| c.is_ascii_hexdigit()) {
        return None;
    }
    let rev = |part: &str| part.chars().rev().collect::<String>();
    let mut out = String::new();
    out.push_str(&rev(&s[0..8]));
    out.push_str(&rev(&s[8..12]));
    out.push_str(&rev(&s[12..16]));
    for i in (16..32).step_by(2) {
        out.push_str(&rev(&s[i..i + 2]));
    }
    Some(out.to_uppercase())
}

fn unpack_guid(packed: &str) -> Option<String> {
    let p = packed.to_uppercase();
    if p.len() != 32 || !p.chars().all(|c| c.is_ascii_hexdigit()) {
        return None;
    }
    let rev = |part: &str| part.chars().rev().collect::<String>();
    let mut s = String::new();
    s.push_str(&rev(&p[0..8]));
    s.push_str(&rev(&p[8..12]));
    s.push_str(&rev(&p[12..16]));
    for i in (16..32).step_by(2) {
        s.push_str(&rev(&p[i..i + 2]));
    }
    Some(format!(
        "{{{}-{}-{}-{}-{}}}",
        &s[0..8],
        &s[8..12],
        &s[12..16],
        &s[16..20],
        &s[20..32]
    ))
}

fn is_msi_app(app_info: &AppInfo) -> bool {
    let key = app_info.uninstall_key.trim();
    let guid = Regex::new(r"^\{[0-9a-fA-F-]{36}\}$").unwrap();
    guid.is_match(key) || app_info.uninstall_string.to_lowercase().contains("msiexec")
}

#[derive(Default)]
struct InstallProps {
    local_package: String,
    display_name: String,
    display_version: String,
}

fn msi_install_properties(product_code: &str) -> Option<InstallProps> {
    let packed = pack_guid(product_code)?;
    let root = r"SOFTWARE\Microsoft\Windows\CurrentVersion\Installer\UserData";
    let mut sids = Vec::new();
    if let Some(k) = open_key(HKEY_LOCAL_MACHINE, root) {
        for sid in k.enum_keys().flatten() {
            sids.push(sid);
        }
    }
    if sids.is_empty() {
        sids.push("S-1-5-18".to_string());
    }
    if let Some(pos) = sids.iter().position(|s| s == "S-1-5-18") {
        let sid = sids.remove(pos);
        sids.insert(0, sid);
    }
    for sid in sids {
        let path = format!(r"{}\{}\Products\{}\InstallProperties", root, sid, packed);
        let Some(k) = open_key(HKEY_LOCAL_MACHINE, &path) else {
            continue;
        };
        return Some(InstallProps {
            local_package: reg_read_string(&k, "LocalPackage"),
            display_name: reg_read_string(&k, "DisplayName"),
            display_version: reg_read_string(&k, "DisplayVersion"),
        });
    }
    None
}

pub fn find_msi_product(app_info: &AppInfo) -> Option<MsiProduct> {
    let mut candidates: Vec<String> = Vec::new();
    let key = app_info.uninstall_key.trim();
    let guid = Regex::new(r"^\{[0-9a-fA-F-]{36}\}$").unwrap();
    if guid.is_match(key) {
        candidates.push(key.to_string());
        if msi_install_properties(key).is_none() {
            candidates.pop();
        }
    }

    let name = app_info.name.trim().to_lowercase();
    let mut packed_keys = Vec::new();
    for (hive, root) in [
        (HKEY_LOCAL_MACHINE, r"SOFTWARE\Classes\Installer\Products"),
        (
            HKEY_LOCAL_MACHINE,
            r"SOFTWARE\WOW6432Node\Classes\Installer\Products",
        ),
        (HKEY_CURRENT_USER, r"SOFTWARE\Classes\Installer\Products"),
    ] {
        let Some(k) = open_key(hive, root) else {
            continue;
        };
        for sub in k.enum_keys().flatten() {
            let Some(sk) = open_key(hive, &format!(r"{}\{}", root, sub)) else {
                continue;
            };
            let pname = reg_read_string(&sk, "ProductName");
            if pname.trim().to_lowercase() == name {
                packed_keys.push(sub);
            }
        }
    }
    for packed in packed_keys {
        if let Some(code) = unpack_guid(&packed) {
            if !candidates.contains(&code) {
                candidates.push(code);
            }
        }
    }

    for code in candidates {
        let Some(props) = msi_install_properties(&code) else {
            continue;
        };
        let msi = props.local_package;
        if msi.is_empty() || !Path::new(&msi).is_file() {
            continue;
        }
        let mut transforms = Vec::new();
        let stem = Path::new(&msi).with_extension("mst");
        if stem.is_file() {
            transforms.push(stem.to_string_lossy().to_string());
        }
        let in_dir = Path::new(&msi)
            .parent()
            .unwrap_or(Path::new("."))
            .join(format!("{}.mst", code));
        if in_dir.is_file() {
            transforms.push(in_dir.to_string_lossy().to_string());
        }
        return Some(MsiProduct {
            product_code: code,
            msi,
            transforms,
            display_name: props.display_name,
            version: props.display_version,
        });
    }
    None
}

pub fn msi_is_selfcontained(msi_path: &str, log: &Log) -> bool {
    let tmp = core::workflow_dir("msi_check");
    let _ = fs::remove_dir_all(&tmp);
    core::ensure_dir(&tmp);
    log("Checking that the cached MSI is self-contained (this takes a moment)...");
    let command = format!("ACTION=ADMIN TARGETDIR=\"{}\"", tmp.to_string_lossy());
    let code = unsafe {
        MsiSetInternalUI(INSTALLUILEVEL_NONE, None);
        MsiInstallProductW(&HSTRING::from(msi_path), &HSTRING::from(command))
    };
    let count = core::file_count(&tmp);
    let _ = fs::remove_dir_all(&tmp);
    if matches!(code, 0 | 3010 | 1641) && count > 0 {
        log(&format!(
            "Cached MSI is self-contained ({} files) - the setup will use it.",
            count
        ));
        true
    } else {
        log(&format!(
            "Cached MSI needs its original source (code {}, {} files) - using file capture.",
            code, count
        ));
        false
    }
}

// -------------------------------------------------------- environment vars

pub fn find_env_vars(folder: &str, log: &Log) -> Vec<EnvVar> {
    let folder = core::normalize_path(Path::new(folder))
        .to_string_lossy()
        .to_string();
    if folder.is_empty() {
        return Vec::new();
    }
    let base = folder.trim_end_matches('\\').to_lowercase();
    let mut out = Vec::new();
    for (hive, path, scope) in [
        (
            HKEY_LOCAL_MACHINE,
            r"SYSTEM\CurrentControlSet\Control\Session Manager\Environment",
            "machine",
        ),
        (HKEY_CURRENT_USER, r"Environment", "user"),
    ] {
        let Some(k) = open_key(hive, path) else {
            continue;
        };
        for (name, rv) in k.enum_values().flatten() {
            if rv.vtype != REG_SZ && rv.vtype != REG_EXPAND_SZ {
                continue;
            }
            let val = raw_to_string(&rv);
            if val.is_empty() {
                continue;
            }
            if name.eq_ignore_ascii_case("path") {
                let mut entries = Vec::new();
                for part in val.split(';') {
                    let part = part.trim();
                    if part.is_empty() {
                        continue;
                    }
                    let p = core::normalize_path(Path::new(&core::expand_env_vars(part)))
                        .to_string_lossy()
                        .to_string();
                    let low = p.to_lowercase();
                    if low == base || low.starts_with(&format!("{}\\", base)) {
                        if let Some(rel) = core::rel_if_inside(Path::new(&folder), Path::new(&p)) {
                            entries.push(rel.to_string_lossy().to_string());
                        }
                    }
                }
                if !entries.is_empty() {
                    out.push(EnvVar {
                        kind: "path".to_string(),
                        scope: scope.to_string(),
                        name: "Path".to_string(),
                        value: None,
                        original: None,
                        entries: Some(entries),
                    });
                }
            } else {
                let expanded = core::expand_env_vars(&val).to_lowercase();
                if expanded.contains(&base) {
                    out.push(EnvVar {
                        kind: "value".to_string(),
                        scope: scope.to_string(),
                        name,
                        value: Some(val),
                        original: Some(folder.clone()),
                        entries: None,
                    });
                }
            }
        }
    }
    if !out.is_empty() {
        log(&format!("Environment variables: {}", out.len()));
    }
    out
}

// ------------------------------------------------------ scheduled tasks

fn com_ready() {
    unsafe {
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
    }
}

fn task_folder_of(path: &str) -> String {
    match path.rfind('\\') {
        Some(0) => "\\".to_string(),
        Some(pos) => format!("{}\\", &path[..pos]),
        None => "\\".to_string(),
    }
}

fn safe_task_file(path: &str, name: &str) -> String {
    let mut file: String = format!("{}{}", path, name)
        .chars()
        .map(|c| match c {
            '\\' | '/' | ':' | '*' | '?' | '"' | '<' | '>' | '|' => '_',
            other => other,
        })
        .collect();
    if !file.to_lowercase().ends_with(".xml") {
        file.push_str(".xml");
    }
    file.chars().take(120).collect()
}

/// How confidently a scheduled task can be linked to an application.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TaskRelation {
    /// The task XML points inside the application's install folder or at its
    /// main executable, so it definitely belongs to the application.
    Related,
    /// The task name, path or XML mentions the application, but its command
    /// is outside the install folder. PUSA asks the user before including it.
    Uncertain,
}

/// Callback asked to confirm a scheduled task whose relation to an
/// application cannot be proven from its path. Returning `false` (the default
/// answer) leaves the task out of the capture.
pub type TaskConfirm<'a> = dyn Fn(&str, &TaskCandidate) -> bool + 'a;

/// One scheduled task found while inspecting an application.
#[derive(Clone, Debug)]
pub struct TaskCandidate {
    pub info: TaskInfo,
    pub full_path: String,
    pub xml: String,
    pub relation: TaskRelation,
}

impl TaskCandidate {
    /// Command line shown to the user when PUSA asks whether to include an
    /// uncertain scheduled task.
    pub fn command(&self) -> String {
        let command = xml_text_element(&self.xml, "command").unwrap_or_default();
        let arguments = xml_text_element(&self.xml, "arguments").unwrap_or_default();
        match (command.is_empty(), arguments.is_empty()) {
            (false, false) => format!("{} {}", command, arguments),
            (false, true) => command,
            (true, false) => arguments,
            (true, true) => String::new(),
        }
    }
}

/// Extract the text of the first `<tag>...</tag>` element, case-insensitively.
fn xml_text_element(xml: &str, tag: &str) -> Option<String> {
    let low = xml.to_lowercase();
    let open_prefix = format!("<{}", tag);
    let mut search_from = 0usize;
    while let Some(found) = low[search_from..].find(&open_prefix) {
        let start = search_from + found;
        let after = start + open_prefix.len();
        let boundary = low[after..].chars().next();
        if matches!(boundary, Some(c) if c == '>' || c.is_whitespace() || c == '/') {
            let open_end = low[after..].find('>').map(|pos| after + pos)?;
            if low[after..open_end].trim_end().ends_with('/') {
                return None;
            }
            let close = format!("</{}>", tag);
            let end = low[open_end..].find(&close).map(|pos| open_end + pos)?;
            let text = xml[open_end + 1..end].trim();
            if text.is_empty() {
                return None;
            }
            return Some(
                text.replace("&quot;", "\"")
                    .replace("&apos;", "'")
                    .replace("&lt;", "<")
                    .replace("&gt;", ">")
                    .replace("&amp;", "&"),
            );
        }
        search_from = after;
    }
    None
}

fn collect_tasks_raw(
    folder: &ITaskFolder,
    out: &mut Vec<(String, String, String, String)>,
    depth: usize,
) {
    unsafe {
        if let Ok(tasks) = folder.GetTasks(TASK_ENUM_HIDDEN.0) {
            if let Ok(count) = tasks.Count() {
                for i in 0..count {
                    let Ok(task) = tasks.get_Item(&VARIANT::from(i)) else {
                        continue;
                    };
                    let Ok(xml) = task.Xml() else {
                        continue;
                    };
                    let name = task.Name().map(|n| n.to_string()).unwrap_or_default();
                    if name.is_empty() {
                        continue;
                    }
                    let full_path = task.Path().map(|p| p.to_string()).unwrap_or_default();
                    if full_path.is_empty() {
                        continue;
                    }
                    let path = task_folder_of(&full_path);
                    out.push((full_path, name, path, xml.to_string()));
                }
            }
        }
        if depth >= 3 {
            return;
        }
        if let Ok(folders) = folder.GetFolders(0) {
            if let Ok(count) = folders.Count() {
                for i in 0..count {
                    if let Ok(sub) = folders.get_Item(&VARIANT::from(i)) {
                        collect_tasks_raw(&sub, out, depth + 1);
                    }
                }
            }
        }
    }
}

const GENERIC_TASK_TOKENS: &[&str] = &[
    "microsoft",
    "windows",
    "update",
    "updates",
    "updater",
    "service",
    "services",
    "helper",
    "launcher",
    "setup",
    "install",
    "installer",
    "uninstall",
    "agent",
    "client",
    "desktop",
    "application",
    "applications",
    "app",
    "apps",
    "system",
    "manager",
    "center",
    "centre",
    "control",
    "store",
    "cloud",
    "experience",
    "preview",
    "runtime",
    "host",
    "driver",
    "drivers",
    "task",
    "tasks",
    "scheduler",
    "background",
    "startup",
    "start",
    "boot",
    "auto",
    "automatic",
    "user",
    "users",
    "program",
    "programs",
    "software",
    "tool",
    "tools",
    "suite",
    "edition",
    "version",
    "exe",
    "dll",
    "msi",
    "x64",
    "x86",
    "arm64",
    "64bit",
    "32bit",
    "32",
    "64",
    "corporation",
    "corp",
    "company",
    "limited",
    "ltd",
    "inc",
    "gmbh",
    "technologies",
    "technology",
    "solutions",
];

/// Whether `haystack` contains `token`. Short tokens must appear as a whole
/// word so `code` does not match `encode`; longer application names may match
/// inside compound task names such as `GoogleUpdateTaskMachine`.
fn identity_token_in(haystack: &str, token: &str) -> bool {
    if token.len() >= 6 {
        return haystack.contains(token);
    }
    let bytes = haystack.as_bytes();
    let mut start = 0;
    while let Some(pos) = haystack[start..].find(token) {
        let at = start + pos;
        let before_ok = at == 0 || !bytes[at - 1].is_ascii_alphanumeric();
        let after = at + token.len();
        let after_ok = after >= bytes.len() || !bytes[after].is_ascii_alphanumeric();
        if before_ok && after_ok {
            return true;
        }
        let step = token.chars().next().map(|c| c.len_utf8()).unwrap_or(1);
        start = at + step;
        if start >= haystack.len() {
            break;
        }
    }
    false
}

/// Whether `haystack` mentions `path` as a path, not as the prefix of a
/// different folder name (`C:\Apps\Foo` must not match `C:\Apps\Foobar`).
fn xml_mentions_path(haystack: &str, path: &str) -> bool {
    if path.is_empty() {
        return false;
    }
    let mut start = 0usize;
    while let Some(pos) = haystack[start..].find(path) {
        let at = start + pos;
        let after = at + path.len();
        let next_ok = haystack[after..]
            .chars()
            .next()
            .map(|c| !c.is_ascii_alphanumeric() && c != '_' && c != '.' && c != '-')
            .unwrap_or(true);
        if next_ok {
            return true;
        }
        start = after;
        if start >= haystack.len() {
            break;
        }
    }
    false
}

/// Classify one scheduled task against an application.
///
/// `Related` is only returned when the task XML references the install folder
/// or main executable. When the task merely mentions the application name in
/// its name, path or arguments, it is `Uncertain` so the user can decide.
fn task_relation(
    app_names: &[&str],
    main_exe: Option<&str>,
    folder: &str,
    task_name: &str,
    task_path: &str,
    xml: &str,
) -> Option<TaskRelation> {
    let xml_low = xml.to_lowercase().replace('/', "\\");
    let folder_norm = core::normalize_path(Path::new(folder))
        .to_string_lossy()
        .to_lowercase();
    let folder_key = folder_norm.trim_end_matches('\\');
    if folder_key.len() >= 4 && folder_key.contains('\\') && xml_mentions_path(&xml_low, folder_key)
    {
        return Some(TaskRelation::Related);
    }
    if let Some(exe) = main_exe {
        let exe_norm = core::normalize_path(Path::new(exe))
            .to_string_lossy()
            .to_lowercase();
        if xml_mentions_path(&xml_low, &exe_norm) {
            return Some(TaskRelation::Related);
        }
    }

    let mut tokens: Vec<String> = Vec::new();
    for name in app_names {
        for token in name
            .to_lowercase()
            .split(|c: char| !c.is_alphanumeric())
            .filter(|t| t.len() >= 4 && !GENERIC_TASK_TOKENS.contains(t))
        {
            tokens.push(token.to_string());
        }
    }
    if let Some(exe) = main_exe {
        if let Some(stem) = Path::new(exe).file_stem().and_then(|s| s.to_str()) {
            let low = stem.to_lowercase();
            if low.len() >= 4 && !GENERIC_TASK_TOKENS.contains(&low.as_str()) {
                tokens.push(low);
            }
        }
    }
    tokens.sort();
    tokens.dedup();
    if tokens.is_empty() {
        return None;
    }
    let haystack = format!("{} {} {}", task_name, task_path, xml).to_lowercase();
    if tokens
        .iter()
        .any(|token| identity_token_in(&haystack, token))
    {
        return Some(TaskRelation::Uncertain);
    }
    None
}

/// Enumerate scheduled tasks that are related or potentially related to an
/// application. Strongly related tasks are matched by install path; uncertain
/// candidates only mention the application by name and need user approval.
pub fn inspect_scheduled_tasks(
    app_info: &AppInfo,
    app_display: &str,
    folder: &str,
    main_exe: Option<&str>,
    log: &Log,
) -> Vec<TaskCandidate> {
    let folder = core::normalize_path(Path::new(folder))
        .to_string_lossy()
        .to_string();
    if folder.is_empty() {
        return Vec::new();
    }
    com_ready();
    let mut raw = Vec::new();
    unsafe {
        let service: ITaskService =
            match CoCreateInstance(&TaskScheduler, None, CLSCTX_INPROC_SERVER) {
                Ok(service) => service,
                Err(e) => {
                    log(&format!("Task Scheduler unavailable: {}", e));
                    return Vec::new();
                }
            };
        let empty = VARIANT::default();
        if let Err(e) = service.Connect(&empty, &empty, &empty, &empty) {
            log(&format!("Task Scheduler connect failed: {}", e));
            return Vec::new();
        }
        match service.GetFolder(&BSTR::from("\\")) {
            Ok(root) => collect_tasks_raw(&root, &mut raw, 0),
            Err(e) => log(&format!("Cannot open the task folder: {}", e)),
        }
    }

    let app_names = [app_info.name.as_str(), app_display];
    let mut out = Vec::new();
    let mut seen = HashSet::new();
    for (full_path, name, path, xml) in raw {
        if !seen.insert(full_path.to_lowercase()) {
            continue;
        }
        let Some(relation) = task_relation(&app_names, main_exe, &folder, &name, &path, &xml)
        else {
            continue;
        };
        let file = safe_task_file(&path, &name);
        out.push(TaskCandidate {
            info: TaskInfo { name, path, file },
            full_path,
            xml,
            relation,
        });
    }
    out.sort_by(|a, b| a.full_path.to_lowercase().cmp(&b.full_path.to_lowercase()));
    out
}

/// Write the selected tasks' XML files into `dest_dir` and return the
/// `TaskInfo` list stored in the setup payload. Tasks whose relation is
/// uncertain are included only when `confirm` agrees; without a callback the
/// answer defaults to No.
pub fn stage_scheduled_tasks(
    candidates: &[TaskCandidate],
    dest_dir: &Path,
    app_display: &str,
    confirm: Option<&TaskConfirm<'_>>,
    log: &Log,
) -> Vec<TaskInfo> {
    if candidates.is_empty() || !dest_dir.is_dir() {
        return Vec::new();
    }
    let mut out = Vec::new();
    let mut seen = HashSet::new();
    for candidate in candidates {
        if progress::cancelled() {
            break;
        }
        if !seen.insert(candidate.full_path.to_lowercase()) {
            continue;
        }
        let include = match candidate.relation {
            TaskRelation::Related => {
                log(&format!(
                    "Scheduled task matched the install folder: {}",
                    candidate.full_path
                ));
                true
            }
            TaskRelation::Uncertain => {
                let approved = confirm
                    .map(|ask| ask(app_display, candidate))
                    .unwrap_or(false);
                if approved {
                    log(&format!(
                        "Including scheduled task: {}",
                        candidate.full_path
                    ));
                } else {
                    log(&format!(
                        "Skipped uncertain scheduled task: {}",
                        candidate.full_path
                    ));
                }
                approved
            }
        };
        if !include {
            continue;
        }
        let dest = dest_dir.join(&candidate.info.file);
        match fs::write(&dest, candidate.xml.as_bytes()) {
            Ok(_) => out.push(candidate.info.clone()),
            Err(e) => log(&format!(
                "WARNING: could not copy scheduled task {}: {}",
                candidate.full_path, e
            )),
        }
    }
    if !out.is_empty() {
        log(&format!("Scheduled tasks: {}", out.len()));
    }
    out
}

// -------------------------------------------------------------- firewall

fn firewall_profiles(mask: i32) -> String {
    if mask <= 0 || mask == NET_FW_PROFILE2_ALL.0 {
        return "Any".to_string();
    }
    let mut names = Vec::new();
    if mask & NET_FW_PROFILE2_DOMAIN.0 != 0 {
        names.push("Domain");
    }
    if mask & NET_FW_PROFILE2_PRIVATE.0 != 0 {
        names.push("Private");
    }
    if mask & NET_FW_PROFILE2_PUBLIC.0 != 0 {
        names.push("Public");
    }
    if names.is_empty() {
        "Any".to_string()
    } else {
        names.join(", ")
    }
}

fn firewall_protocol(value: i32) -> String {
    match value {
        6 => "TCP".to_string(),
        17 => "UDP".to_string(),
        1 => "ICMPv4".to_string(),
        58 => "ICMPv6".to_string(),
        256 | 0 => "Any".to_string(),
        other => other.to_string(),
    }
}

fn ports(value: BSTR) -> String {
    let text = value.to_string();
    let text = text.trim();
    if text.is_empty() || text == "*" || text.eq_ignore_ascii_case("any") {
        "Any".to_string()
    } else {
        text.to_string()
    }
}

pub fn find_firewall_rules(folder: &str, log: &Log) -> Vec<FirewallRule> {
    let folder = core::normalize_path(Path::new(folder))
        .to_string_lossy()
        .to_string();
    if folder.is_empty() {
        return Vec::new();
    }
    let base = folder.trim_end_matches('\\').to_lowercase();
    com_ready();
    let mut out: Vec<FirewallRule> = Vec::new();
    let mut seen = HashSet::new();
    unsafe {
        let policy: INetFwPolicy2 =
            match CoCreateInstance(&NetFwPolicy2, None, CLSCTX_INPROC_SERVER) {
                Ok(policy) => policy,
                Err(e) => {
                    log(&format!("Windows Firewall unavailable: {}", e));
                    return Vec::new();
                }
            };
        let rules = match policy.Rules() {
            Ok(rules) => rules,
            Err(e) => {
                log(&format!("Windows Firewall rules unavailable: {}", e));
                return Vec::new();
            }
        };
        let Ok(unknown) = rules._NewEnum() else {
            return Vec::new();
        };
        let Ok(enumerator) = unknown.cast::<IEnumVARIANT>() else {
            return Vec::new();
        };
        loop {
            let mut item = [VARIANT::default()];
            let mut fetched = 0u32;
            let hr = enumerator.Next(&mut item, &mut fetched);
            if hr.is_err() || fetched == 0 {
                break;
            }
            let rule = match windows::core::IUnknown::try_from(&item[0])
                .map(|unknown| unknown.cast::<INetFwRule>())
            {
                Ok(Ok(rule)) => rule,
                _ => continue,
            };
            let Ok(program) = rule.ApplicationName() else {
                continue;
            };
            let program = program.to_string();
            if program.is_empty() {
                continue;
            }
            let program_low = program.to_lowercase();
            if program_low != base && !program_low.starts_with(&format!("{}\\", base)) {
                continue;
            }
            let name = rule.Name().map(|n| n.to_string()).unwrap_or_default();
            if name.is_empty() {
                continue;
            }
            let direction = match rule.Direction() {
                Ok(dir) if dir.0 == NET_FW_RULE_DIR_IN.0 => "Inbound",
                _ => "Outbound",
            };
            let action = match rule.Action() {
                Ok(action) if action.0 == 0 => "Block",
                _ => "Allow",
            };
            let enabled = rule
                .Enabled()
                .map(|value| if value.0 != 0 { "True" } else { "False" })
                .unwrap_or("True");
            let profile = rule
                .Profiles()
                .map(firewall_profiles)
                .unwrap_or_else(|_| "Any".to_string());
            let protocol = rule
                .Protocol()
                .map(firewall_protocol)
                .unwrap_or_else(|_| "Any".to_string());
            let local_port = rule
                .LocalPorts()
                .map(ports)
                .unwrap_or_else(|_| "Any".to_string());
            let remote_port = rule
                .RemotePorts()
                .map(ports)
                .unwrap_or_else(|_| "Any".to_string());
            let program_rel = program[base.len()..].to_string();
            let key = format!(
                "{}|{}|{}|{}|{}|{}",
                name, direction, program_rel, protocol, local_port, remote_port
            );
            if seen.insert(key) {
                out.push(FirewallRule {
                    name,
                    direction: direction.to_string(),
                    action: action.to_string(),
                    enabled: enabled.to_string(),
                    profile,
                    protocol,
                    localport: local_port,
                    remoteport: remote_port,
                    program: program_rel,
                });
            }
        }
    }
    if !out.is_empty() {
        log(&format!("Firewall rules: {}", out.len()));
    }
    out
}

// ---------------------------------------------------------------- drivers

pub fn find_drivers_for_app(
    app: &str,
    publisher: &str,
    _folder: &str,
    log: &Log,
) -> Vec<DriverInfo> {
    let sysroot = env::var("SystemRoot").unwrap_or_else(|_| r"C:\Windows".to_string());
    let drv_dir = Path::new(&sysroot).join("System32").join("drivers");
    let low = drv_dir.to_string_lossy().to_lowercase();
    let tokens: Vec<String> = Regex::new(r"[\s\-_,.]+")
        .unwrap()
        .split(&format!("{} {}", app, publisher))
        .filter(|t| t.len() >= 4)
        .map(|t| t.to_lowercase())
        .collect();
    if tokens.is_empty() {
        return Vec::new();
    }
    let Some(root) = open_key(HKEY_LOCAL_MACHINE, r"SYSTEM\CurrentControlSet\Services") else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for name in root.enum_keys().flatten() {
        let Some(sk) = open_key(
            HKEY_LOCAL_MACHINE,
            &format!(r"SYSTEM\CurrentControlSet\Services\{}", name),
        ) else {
            continue;
        };
        let (Some(stype), img) = (
            reg_read_dword(&sk, "Type"),
            reg_read_string(&sk, "ImagePath"),
        ) else {
            continue;
        };
        if stype != 1 && stype != 2 {
            continue;
        }
        let (exe, _) = split_image_path(&img);
        let exe = exe.replace(r"\SystemRoot\", &format!("{}\\", sysroot));
        let exe = core::normalize_path(Path::new(&core::expand_env_vars(&exe)))
            .to_string_lossy()
            .to_string();
        let exe_low = exe.to_lowercase();
        if !exe_low.starts_with(&format!("{}\\", low)) {
            continue;
        }
        let mut blob = format!("{} {}", name, exe).to_lowercase();
        blob.push(' ');
        blob.push_str(&reg_read_string(&sk, "DisplayName").to_lowercase());
        blob.push(' ');
        blob.push_str(&reg_read_string(&sk, "Description").to_lowercase());
        if !tokens.iter().any(|t| blob.contains(t)) {
            continue;
        }
        if !Path::new(&exe).is_file() || !exe_lower_ends_with_sys(&exe) {
            continue;
        }
        out.push(DriverInfo {
            name: name.clone(),
            sys: exe.clone(),
            file: Path::new(&exe)
                .file_name()
                .map(|s| s.to_string_lossy().to_string())
                .unwrap_or_default(),
            display_name: name,
        });
        if out.len() >= 8 {
            break;
        }
    }
    if !out.is_empty() {
        log(&format!(
            "Kernel drivers: {}",
            out.iter()
                .map(|d| d.name.as_str())
                .collect::<Vec<_>>()
                .join(", ")
        ));
    }
    out
}

fn exe_lower_ends_with_sys(exe: &str) -> bool {
    exe.to_lowercase().ends_with(".sys")
}

// ------------------------------------------------------- Classes registry

struct ClassScan {
    count: usize,
    hits: Vec<String>,
    seen: HashSet<String>,
    start: Instant,
    budget: Duration,
    max_keys: usize,
    max_hits: usize,
    needle: String,
    skip: Vec<&'static str>,
}

fn walk_classes(hive: HKEY, rel: &str, depth: usize, tag: &str, scan: &mut ClassScan) {
    if depth > 6
        || scan.count >= scan.max_keys
        || scan.hits.len() >= scan.max_hits
        || scan.start.elapsed() > scan.budget
    {
        return;
    }
    let Some(key) = RegKey::predef(hive)
        .open_subkey_with_flags(rel, KEY_READ)
        .ok()
    else {
        return;
    };
    scan.count += 1;
    let rel_low = rel.to_lowercase();
    let mut matched_here = false;
    for (_name, rv) in key.enum_values().flatten() {
        if let Some(s) = {
            let v = raw_to_string(&rv);
            if v.is_empty() {
                None
            } else {
                Some(v)
            }
        } {
            if core::expand_env_vars(&s)
                .to_lowercase()
                .contains(&scan.needle)
            {
                if !scan.skip.iter().any(|s| rel_low.contains(s)) {
                    let full = format!("{}\\{}", tag, rel);
                    if scan.seen.insert(full.clone()) {
                        scan.hits.push(full);
                    }
                }
                matched_here = true;
                break;
            }
        }
    }
    let _ = matched_here;
    let subs: Vec<String> = key.enum_keys().flatten().collect();
    drop(key);
    for s in subs {
        walk_classes(hive, &format!("{}\\{}", rel, s), depth + 1, tag, scan);
        if scan.hits.len() >= scan.max_hits
            || scan.count >= scan.max_keys
            || scan.start.elapsed() > scan.budget
        {
            break;
        }
    }
}

pub fn find_class_registry_refs(folder: &str, log: &Log) -> Vec<String> {
    let folder = core::normalize_path(Path::new(folder))
        .to_string_lossy()
        .to_string();
    if folder.is_empty() {
        return Vec::new();
    }
    let mut scan = ClassScan {
        count: 0,
        hits: Vec::new(),
        seen: HashSet::new(),
        start: Instant::now(),
        budget: Duration::from_secs(25),
        max_keys: 40000,
        max_hits: 25,
        needle: folder.to_lowercase(),
        skip: vec![
            "muicache",
            "recentdocs",
            "\\shell\\",
            "\\mru",
            "\\installer\\",
            "\\windows\\currentversion\\explorer",
            "\\appdata\\",
            "\\temporary",
        ],
    };
    for (hive, root, tag) in [
        (HKEY_LOCAL_MACHINE, r"SOFTWARE\Classes", "HKLM"),
        (HKEY_CURRENT_USER, r"SOFTWARE\Classes", "HKCU"),
    ] {
        walk_classes(hive, root, 0, tag, &mut scan);
    }
    if !scan.hits.is_empty() {
        log(&format!(
            "Extra registry keys referencing the app: {}",
            scan.hits.len()
        ));
    }
    scan.hits
}

// ------------------------------------------------------- registry candidates

fn clean_reg_text(s: &str) -> String {
    s.chars()
        .filter(|c| c.is_alphanumeric() || matches!(c, '_' | ' ' | '.' | '-'))
        .collect::<String>()
        .trim()
        .to_string()
}

pub fn candidate_registry_keys(app_info: &AppInfo) -> Vec<String> {
    if app_info.is_store {
        return crate::store::store_registry_keys(app_info);
    }
    let mut keys = Vec::new();
    let name = &app_info.name;
    let publisher = &app_info.publisher;
    let loc = &app_info.install_location;

    if !app_info.reg_path.is_empty() {
        keys.push(app_info.reg_path.clone());
    } else if !app_info.uninstall_key.is_empty() {
        keys.push(format!(
            r"HKLM\SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall\{}",
            app_info.uninstall_key
        ));
    }

    if let Some(main) = detect_main_exe(app_info, None) {
        let exe_name = Path::new(&main)
            .file_name()
            .map(|s| s.to_string_lossy().to_string())
            .unwrap_or_default();
        if !exe_name.is_empty() {
            keys.push(format!(
                r"HKLM\SOFTWARE\Microsoft\Windows\CurrentVersion\App Paths\{}",
                exe_name
            ));
        }
    }

    let name_tok = clean_reg_text(name).to_lowercase();
    let pub_tok = clean_reg_text(publisher).to_lowercase();
    let name_words: Vec<String> = Regex::new(r"[\s\-_,.]+")
        .unwrap()
        .split(name)
        .filter(|w| w.len() >= 4)
        .map(|w| w.to_lowercase())
        .collect();
    if !pub_tok.is_empty() || !name_tok.is_empty() {
        if let Some(root) = open_key(HKEY_LOCAL_MACHINE, "SOFTWARE") {
            for sub in root.enum_keys().flatten() {
                let low = sub.to_lowercase();
                if (!pub_tok.is_empty() && low.contains(&pub_tok))
                    || (!loc.is_empty() && low.contains(&loc.to_lowercase()))
                    || name_words.iter().any(|w| w == &low)
                {
                    keys.push(format!(r"HKLM\SOFTWARE\{}", sub));
                }
            }
        }
    }
    keys
}

/// Read every value of an existing registry key as serialisable manifest data.
/// Returns `None` when the key does not exist.
fn read_identity_values(hk: HKEY, path: &str) -> Option<Vec<RegValueData>> {
    let key = open_key(hk, path)?;
    let mut values: Vec<RegValueData> = key
        .enum_values()
        .flatten()
        .filter_map(|(name, rv)| {
            // Uninstall entries only carry small metadata strings/dwords. Skip
            // unexpectedly large blobs instead of bloating every setup.
            if rv.bytes.len() > 256 * 1024 {
                return None;
            }
            Some(RegValueData {
                name,
                value: value_kind(&rv),
            })
        })
        .collect();
    values.sort_by(|a, b| a.name.cmp(&b.name));
    Some(values)
}

fn split_hive_path(full: &str) -> Option<(String, String)> {
    let text = full.trim().trim_start_matches('\\');
    let (hive, rest) = text.split_once('\\')?;
    let hive = hive.to_ascii_uppercase();
    if hive != "HKLM" && hive != "HKCU" {
        return None;
    }
    let path = rest.trim_start_matches('\\').trim_end_matches('\\');
    if path.is_empty() {
        return None;
    }
    Some((hive, path.to_string()))
}

fn identity_hive_key(hive: &str) -> Option<HKEY> {
    if hive.eq_ignore_ascii_case("HKLM") {
        Some(HKEY_LOCAL_MACHINE)
    } else if hive.eq_ignore_ascii_case("HKCU") {
        Some(HKEY_CURRENT_USER)
    } else {
        None
    }
}

/// Capture the original classic application's uninstall and App Paths metadata
/// so the built setup can preserve the app's update identity.
fn capture_app_identity(
    app_info: &AppInfo,
    main_exe: Option<&str>,
    log: &Log,
) -> Option<pusa_shared::AppIdentity> {
    if app_info.is_store {
        return None;
    }
    let mut identity = pusa_shared::AppIdentity::default();

    let uninstall_target = if !app_info.reg_path.trim().is_empty() {
        split_hive_path(&app_info.reg_path)
    } else if !app_info.uninstall_key.trim().is_empty() {
        let hive = app_info.hive.trim().to_ascii_uppercase();
        if hive == "HKLM" || hive == "HKCU" {
            Some((
                hive,
                format!(
                    r"SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall\{}",
                    app_info.uninstall_key.trim()
                ),
            ))
        } else {
            None
        }
    } else {
        None
    };
    if let Some((hive, path)) = uninstall_target {
        if let Some(hk) = identity_hive_key(&hive) {
            if let Some(values) = read_identity_values(hk, &path) {
                identity.hive = hive;
                identity.uninstall_path = path;
                identity.uninstall_values = values;
            }
        }
    }

    let exe_name = main_exe
        .and_then(|exe| Path::new(exe).file_name())
        .map(|name| name.to_string_lossy().to_string())
        .unwrap_or_default();
    if !exe_name.trim().is_empty() {
        for (hive, hk, base) in [
            (
                "HKLM",
                HKEY_LOCAL_MACHINE,
                r"SOFTWARE\Microsoft\Windows\CurrentVersion\App Paths",
            ),
            (
                "HKLM",
                HKEY_LOCAL_MACHINE,
                r"SOFTWARE\WOW6432Node\Microsoft\Windows\CurrentVersion\App Paths",
            ),
            (
                "HKCU",
                HKEY_CURRENT_USER,
                r"SOFTWARE\Microsoft\Windows\CurrentVersion\App Paths",
            ),
        ] {
            let path = format!(r"{}\{}", base, exe_name);
            if let Some(values) = read_identity_values(hk, &path) {
                identity.app_paths_hive = hive.to_string();
                identity.app_paths_path = path;
                identity.app_paths_exe = exe_name.clone();
                identity.app_paths_values = values;
                break;
            }
        }
    }

    if identity.is_empty() {
        return None;
    }
    log(&format!(
        "Captured original uninstall/update identity: {} ({} uninstall value(s), {} App Paths value(s))",
        if identity.uninstall_path.is_empty() {
            identity.app_paths_path.as_str()
        } else {
            identity.uninstall_path.as_str()
        },
        identity.uninstall_values.len(),
        identity.app_paths_values.len()
    ));
    Some(identity)
}

pub fn key_exists(full_path: &str) -> bool {
    let roots: [(&str, HKEY); 4] = [
        ("HKLM", HKEY_LOCAL_MACHINE),
        ("HKCU", HKEY_CURRENT_USER),
        ("HKCR", HKEY_CLASSES_ROOT),
        ("HKU", HKEY_USERS),
    ];
    let upper = full_path.to_uppercase();
    for (prefix, root) in roots {
        if upper.starts_with(&format!("{}\\", prefix)) {
            let sub = &full_path[prefix.len() + 1..];
            return RegKey::predef(root)
                .open_subkey_with_flags(sub, KEY_READ)
                .is_ok();
        }
    }
    false
}

fn reg_target(full_path: &str) -> Option<(HKEY, RegRoot, String, String)> {
    let text = full_path.trim().trim_end_matches('\\');
    let (hive, rest) = text.split_once('\\')?;
    let rest = rest.trim_start_matches('\\').to_string();
    match hive.to_uppercase().as_str() {
        "HKLM" => Some((HKEY_LOCAL_MACHINE, RegRoot::Hklm, rest.clone(), rest)),
        "HKCU" => Some((HKEY_CURRENT_USER, RegRoot::Hkcu, rest.clone(), rest)),
        "HKCR" => {
            let write = if rest.is_empty() {
                r"SOFTWARE\Classes".to_string()
            } else {
                format!(r"SOFTWARE\Classes\{}", rest)
            };
            Some((HKEY_CLASSES_ROOT, RegRoot::Hklm, rest, write))
        }
        _ => None,
    }
}

fn is_uninstall_path(path: &str) -> bool {
    let low = path.to_lowercase();
    low.starts_with(r"software\microsoft\windows\currentversion\uninstall\")
        || low.starts_with(r"software\wow6432node\microsoft\windows\currentversion\uninstall\")
}

fn value_kind(rv: &RegValue) -> RegValueKind {
    match rv.vtype {
        REG_SZ => RegValueKind::Sz(raw_to_string(rv)),
        REG_EXPAND_SZ => RegValueKind::ExpandSz(raw_to_string(rv)),
        REG_MULTI_SZ => RegValueKind::MultiSz(multi_string(rv)),
        REG_DWORD => reg_dword(rv)
            .map(RegValueKind::Dword)
            .unwrap_or_else(|| RegValueKind::Binary(rv.bytes.to_vec())),
        REG_QWORD => {
            if rv.bytes.len() >= 8 {
                let mut buf = [0u8; 8];
                buf.copy_from_slice(&rv.bytes[..8]);
                RegValueKind::Qword(u64::from_le_bytes(buf))
            } else {
                RegValueKind::Binary(rv.bytes.to_vec())
            }
        }
        _ => RegValueKind::Binary(rv.bytes.to_vec()),
    }
}

fn collect_reg(
    hk: HKEY,
    read_path: &str,
    write_path: &str,
    root: RegRoot,
    depth: usize,
    budget: &mut usize,
    out: &mut Vec<RegKeyData>,
) {
    if depth > 16 || *budget == 0 || is_uninstall_path(write_path) {
        return;
    }
    *budget -= 1;
    let Ok(key) = RegKey::predef(hk).open_subkey_with_flags(read_path, KEY_READ | KEY_WOW64_64KEY)
    else {
        return;
    };
    let values: Vec<RegValueData> = key
        .enum_values()
        .flatten()
        .map(|(name, rv)| RegValueData {
            name,
            value: value_kind(&rv),
        })
        .collect();
    if !values.is_empty() {
        out.push(RegKeyData {
            root,
            path: write_path.to_string(),
            values,
        });
    }
    let children: Vec<String> = key.enum_keys().flatten().collect();
    drop(key);
    for child in children {
        let read = if read_path.is_empty() {
            child.clone()
        } else {
            format!("{}\\{}", read_path, child)
        };
        let write = if write_path.is_empty() {
            child.clone()
        } else {
            format!("{}\\{}", write_path, child)
        };
        collect_reg(hk, &read, &write, root, depth + 1, budget, out);
    }
}

/// Read a registry tree natively, producing structured data for the manifest.
pub fn export_reg_key(full_path: &str, log: &Log) -> Vec<RegKeyData> {
    if !key_exists(full_path) {
        log(&format!(
            " - registry key not present, skipped: {}",
            full_path
        ));
        return Vec::new();
    }
    let Some((hk, root, read_path, write_path)) = reg_target(full_path) else {
        log(&format!(
            " - registry hive not supported, skipped: {}",
            full_path
        ));
        return Vec::new();
    };
    if is_uninstall_path(&write_path) {
        log(&format!(
            " - uninstall entry skipped (the setup writes its own): {}",
            full_path
        ));
        return Vec::new();
    }
    let mut out = Vec::new();
    let mut budget = 8192usize;
    collect_reg(hk, &read_path, &write_path, root, 0, &mut budget, &mut out);
    if out.is_empty() {
        log(&format!(" - no readable values under {}", full_path));
    } else {
        log(&format!(
            " - captured {} key(s) below {}",
            out.len(),
            full_path
        ));
    }
    out
}

// ---------------------------------------------------------------- copy utils

fn copy_tree(src: &Path, dst: &Path, log: &Log) -> Result<bool, String> {
    core::ensure_dir(dst);
    let mut ok = true;
    let mut failures = 0usize;
    let total = core::file_count(src).max(1);
    let mut done = 0usize;
    for entry in walkdir::WalkDir::new(src)
        .into_iter()
        .filter_map(Result::ok)
    {
        progress::check()?;
        let rel = match entry.path().strip_prefix(src) {
            Ok(rel) if !rel.as_os_str().is_empty() => rel,
            _ => continue,
        };
        let target = dst.join(rel);
        if entry.file_type().is_dir() {
            let _ = fs::create_dir_all(&target);
            continue;
        }
        if !entry.file_type().is_file() {
            continue;
        }
        if let Some(parent) = target.parent() {
            let _ = fs::create_dir_all(parent);
        }
        if let Err(e) = fs::copy(entry.path(), &target) {
            ok = false;
            failures += 1;
            if failures <= 10 {
                log(&format!(
                    "WARNING: could not copy {} ({})",
                    entry.path().display(),
                    e
                ));
            }
        }
        done += 1;
        if done % 8 == 0 || done == total {
            progress::set(done as f32 / total as f32, "Copying application files");
        }
    }
    if failures > 10 {
        log(&format!(
            "WARNING: {} more file(s) could not be copied.",
            failures - 10
        ));
    }
    Ok(ok)
}

// ------------------------------------------------------------- AppData files

fn normalize_appdata_name(text: &str) -> String {
    text.chars()
        .filter(|c| c.is_alphanumeric())
        .flat_map(char::to_lowercase)
        .collect()
}

/// Application identity without trailing version numbers or installer-style
/// suffixes, so `ElectronMail 5.3.11 (x64 edition)` becomes `electronmail`.
fn appdata_identity(text: &str) -> String {
    let mut tokens: Vec<String> = text
        .split(|c: char| !c.is_alphanumeric())
        .map(normalize_appdata_name)
        .filter(|token| !token.is_empty())
        .collect();
    while let Some(last) = tokens.last() {
        let is_version = last.chars().all(|c| c.is_ascii_digit())
            || matches!(
                last.as_str(),
                "x64"
                    | "x86"
                    | "x32"
                    | "win64"
                    | "win32"
                    | "edition"
                    | "version"
                    | "setup"
                    | "installer"
            );
        if is_version {
            tokens.pop();
        } else {
            break;
        }
    }
    tokens.concat()
}

fn appdata_candidates(app: &str, info: &AppInfo, main_exe: Option<&str>) -> Vec<String> {
    let mut sources = vec![app.to_string(), info.name.clone()];
    let install = info.install_location.trim().trim_matches('"');
    if !install.is_empty() {
        if let Some(leaf) = Path::new(install)
            .file_name()
            .and_then(|name| name.to_str())
        {
            sources.push(leaf.to_string());
        }
    }
    if let Some(exe) = main_exe {
        if let Some(stem) = Path::new(exe).file_stem().and_then(|name| name.to_str()) {
            sources.push(stem.to_string());
        }
    }
    let mut candidates: Vec<String> = sources
        .iter()
        .flat_map(|source| {
            let normalized = normalize_appdata_name(source);
            let identity = appdata_identity(source);
            [identity, normalized]
        })
        .filter(|candidate| candidate.len() >= 3)
        .collect();
    candidates.sort();
    candidates.dedup();
    candidates
}

fn appdata_folder_matches(folder: &str, candidates: &[String]) -> bool {
    let norm = normalize_appdata_name(folder);
    if norm.len() < 3 {
        return false;
    }
    for candidate in candidates {
        if norm == *candidate {
            return true;
        }
        let (short, long) = if norm.len() <= candidate.len() {
            (&norm, candidate)
        } else {
            (candidate, &norm)
        };
        // Accept `electron-mail` for `ElectronMail 5.3.11` (or the reverse)
        // but reject short vendor prefixes such as `Google` for `Google Drive`.
        if short.len() >= 6
            && long.starts_with(short.as_str())
            && short.len() * 100 >= long.len() * 75
        {
            return true;
        }
    }
    false
}

/// Top-level AppData folders that belong to the captured application. Matching
/// is name-based because installers commonly pick a folder name that differs
/// from the display name (`ElectronMail 5.3.11` -> `electron-mail`).
fn discover_appdata_folders(
    app: &str,
    info: &AppInfo,
    main_exe: Option<&str>,
    roots: &[(&str, PathBuf)],
) -> Vec<(String, PathBuf)> {
    let candidates = appdata_candidates(app, info, main_exe);
    if candidates.is_empty() {
        return Vec::new();
    }
    let mut found: Vec<(String, PathBuf)> = Vec::new();
    for (kind, root) in roots {
        let Ok(entries) = fs::read_dir(root) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if !path.is_dir() {
                continue;
            }
            let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
                continue;
            };
            if name.eq_ignore_ascii_case("Packages")
                || crate::leftovers::is_protected_appdata_name(name)
            {
                continue;
            }
            if appdata_folder_matches(name, &candidates) {
                found.push(((*kind).to_string(), path));
            }
        }
    }
    found.sort_by(|a, b| {
        a.1.to_string_lossy()
            .to_lowercase()
            .cmp(&b.1.to_string_lossy().to_lowercase())
    });
    found.dedup_by(|a, b| {
        a.0.eq_ignore_ascii_case(&b.0)
            && a.1
                .to_string_lossy()
                .eq_ignore_ascii_case(&b.1.to_string_lossy())
    });
    found
}

fn appdata_roots() -> Vec<(&'static str, PathBuf)> {
    let mut roots = Vec::new();
    if let Ok(base) = env::var("APPDATA") {
        if !base.trim().is_empty() {
            roots.push(("Roaming", PathBuf::from(base)));
        }
    }
    if let Ok(base) = env::var("LOCALAPPDATA") {
        if !base.trim().is_empty() {
            roots.push(("Local", PathBuf::from(base)));
        }
    }
    if let Ok(profile) = env::var("USERPROFILE") {
        if !profile.trim().is_empty() {
            roots.push((
                "LocalLow",
                PathBuf::from(profile).join("AppData").join("LocalLow"),
            ));
        }
    }
    roots
}

fn appdata_display(kind: &str, name: &str) -> String {
    match kind {
        "Roaming" => format!("%APPDATA%\\{}", name),
        "Local" => format!("%LOCALAPPDATA%\\{}", name),
        _ => format!("%USERPROFILE%\\AppData\\LocalLow\\{}", name),
    }
}

fn copy_into(
    src: &str,
    payload: &Path,
    rel_name: &str,
    log: &Log,
    copied: &mut usize,
) -> Result<(), String> {
    if src.is_empty() || !Path::new(src).is_dir() {
        return Ok(());
    }
    let dst = payload.join(rel_name);
    let display = if rel_name == "." {
        "$INSTDIR".to_string()
    } else {
        format!("$INSTDIR\\{}", rel_name.replace('/', "\\"))
    };
    log(&format!("Copying {} -> {}", src, display));
    if copy_tree(Path::new(src), &dst, log)? {
        *copied += 1;
    } else {
        log(&format!(
            "WARNING: some files could not be copied from {}",
            src
        ));
    }
    Ok(())
}

// ------------------------------------------------------------- capture flow

#[allow(clippy::too_many_arguments)]
pub fn capture_app(
    app_info: &AppInfo,
    out_exe: &Path,
    app_display: &str,
    scope: &str,
    include_appdata: bool,
    create_shortcuts: bool,
    reg_keys: Option<Vec<String>>,
    log: &Log,
    install_folder: Option<String>,
    capture_registry: bool,
    include_tasks: bool,
    confirm_task: Option<&TaskConfirm<'_>>,
) -> Result<String, String> {
    let result = capture_app_inner(
        app_info,
        out_exe,
        app_display,
        scope,
        include_appdata,
        create_shortcuts,
        reg_keys,
        log,
        install_folder,
        capture_registry,
        include_tasks,
        confirm_task,
    );
    if progress::cancelled() {
        // A cancelled capture must not leave a half-written setup or staged
        // payload behind for the next run to mistake for a finished product.
        let _ = fs::remove_file(out_exe);
        let _ = fs::remove_dir_all(core::workflow_dir("capture").join("payload"));
        return Err(progress::CANCELLED.to_string());
    }
    result
}

#[allow(clippy::too_many_arguments)]
fn capture_app_inner(
    app_info: &AppInfo,
    out_exe: &Path,
    app_display: &str,
    scope: &str,
    include_appdata: bool,
    create_shortcuts: bool,
    reg_keys: Option<Vec<String>>,
    log: &Log,
    install_folder: Option<String>,
    capture_registry: bool,
    include_tasks: bool,
    confirm_task: Option<&TaskConfirm<'_>>,
) -> Result<String, String> {
    progress::check()?;
    let app = if app_display.trim().is_empty() {
        app_info.name.clone()
    } else {
        app_display.to_string()
    };
    let mut scope = scope.to_string();
    let is_store = app_info.is_store;
    let loc = if is_store {
        // A Store package lives under the protected WindowsApps folder and is
        // reinstalled by identity rather than copied from disk.
        scope = "user".to_string();
        String::new()
    } else {
        install_folder
            .filter(|s| !s.trim().is_empty())
            .or_else(|| {
                let g = guess_install_folder(app_info);
                if g.is_empty() {
                    None
                } else {
                    Some(g)
                }
            })
            .unwrap_or_default()
    };
    if is_store {
        log(&format!(
            "Microsoft Store package: {} ({})",
            app_info.package_full_name, app_info.package_family_name
        ));
        log("Store package files are installed from Microsoft Store; only user data and registry are captured.");
    } else if !loc.is_empty() {
        log(&format!("Install folder: {}", loc));
    }

    // Preferred path for MSI apps: reinstall the original cached package.
    progress::set(0.03, "Checking the installed application");
    if !is_store && is_msi_app(app_info) {
        if let Some(msi) = find_msi_product(app_info) {
            log(&format!(
                "Windows Installer product found: {}",
                msi.product_code
            ));
            log(&format!("Cached package: {}", msi.msi));
            if msi_is_selfcontained(&msi.msi, log) {
                log("Building an exact installer from the original MSI.");
                let opts = setup::SetupOptions {
                    app_name: app,
                    publisher: if app_info.publisher.is_empty() {
                        app_info.name.clone()
                    } else {
                        app_info.publisher.clone()
                    },
                    version: if app_info.version.is_empty() {
                        msi.version.clone()
                    } else {
                        app_info.version.clone()
                    },
                    scope: "admin".to_string(),
                    out_exe: out_exe.to_path_buf(),
                    msi: Some(msi),
                    icon_source: detect_main_exe(app_info, None).map(PathBuf::from),
                    ..Default::default()
                };
                progress::scope("Building an installer from the MSI", 0.05, 0.92, || {
                    progress::check()?;
                    setup::build_setup(opts, log)
                })?;
                progress::set(0.99, "Finishing the installer");
                return Ok(out_exe.to_string_lossy().to_string());
            }
        } else {
            log("No cached MSI found - using file capture.");
        }
    }

    let work = core::workflow_dir("capture");
    let payload = work.join("payload");
    let _ = fs::remove_dir_all(&payload);
    core::ensure_dir(&payload);
    let mut copied = 0usize;

    if !is_store {
        progress::scope("Collecting application files", 0.05, 0.35, || {
            copy_into(&loc, &payload, ".", log, &mut copied)
        })?;
    }

    let main_exe = if is_store {
        None
    } else {
        detect_main_exe(app_info, if loc.is_empty() { None } else { Some(&loc) })
    };
    let main_rel = main_exe.as_deref().and_then(|exe| {
        if !loc.is_empty() && Path::new(exe).is_absolute() {
            core::rel_if_inside(Path::new(&loc), Path::new(exe))
                .map(|p| p.to_string_lossy().replace('\\', "/"))
        } else {
            None
        }
    });
    let app_identity = capture_app_identity(app_info, main_exe.as_deref(), log);

    if include_appdata {
        let roots = appdata_roots();
        // Store packages keep their state below %LOCALAPPDATA%\Packages and are
        // captured separately; discovering classic AppData folders as well
        // could pick up an unrelated desktop app with the same name.
        let folders = if is_store {
            Vec::new()
        } else {
            discover_appdata_folders(&app, app_info, main_exe.as_deref(), &roots)
        };
        progress::scope(
            "Collecting AppData",
            0.40,
            0.12,
            || -> Result<(), String> {
                if is_store {
                    crate::store::capture_package_data(app_info, &payload, log)?;
                }
                if folders.is_empty() && !is_store {
                    log("No matching AppData folder was found for this application.");
                }
                for (kind, path) in &folders {
                    progress::check()?;
                    let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
                        continue;
                    };
                    let rel = format!("_pusa\\appdata\\{}\\{}", kind, name);
                    let display = appdata_display(kind, name);
                    log(&format!(
                        "Copying AppData {} -> {}",
                        path.display(),
                        display
                    ));
                    let dst = payload.join(&rel);
                    if copy_tree(path, &dst, log)? {
                        copied += 1;
                    }
                }
                Ok(())
            },
        )?;
    }

    progress::set(0.54, "Removing unreadable files");
    core::purge_unreadable(&payload, Some(log));
    progress::set(0.58, "Capturing registry settings");

    // Registry capture. A backup can ask for files only, in which case even the
    // class registrations below are skipped.
    let keys = if capture_registry {
        reg_keys.unwrap_or_else(|| candidate_registry_keys(app_info))
    } else {
        Vec::new()
    };
    let mut exported: Vec<RegKeyData> = Vec::new();
    let mut seen_keys: HashSet<String> = HashSet::new();
    if !keys.is_empty() {
        log("Capturing registry:");
    }
    let mut add_registry = |full: &str, exported: &mut Vec<RegKeyData>| {
        let data = export_reg_key(full, log);
        for key in data {
            if seen_keys.insert(format!("{:?}\\{}", key.root, key.path.to_lowercase())) {
                exported.push(key);
            }
        }
    };
    for full in &keys {
        progress::check()?;
        add_registry(full, &mut exported);
    }

    // Class registrations that point at the install folder (bounded scan).
    if capture_registry && !is_store && !loc.is_empty() && Path::new(&loc).is_dir() {
        let extra = find_class_registry_refs(&loc, log);
        let mut known: HashSet<String> = keys.iter().map(|k| k.to_uppercase()).collect();
        for full in extra {
            progress::check()?;
            if !known.insert(full.to_uppercase()) {
                continue;
            }
            add_registry(&full, &mut exported);
        }
    }

    if !keys.is_empty() || !exported.is_empty() {
        log(&format!("Registry captured: {} key(s)", exported.len()));
    }
    progress::check()?;
    progress::set(0.68, "Detecting executable and OS integration");

    let total_payload = core::file_count(&payload);
    if !is_store && total_payload == 0 && exported.is_empty() {
        return Err(
            "Nothing captured. The app did not expose an install folder or registry keys \
             (installer may keep files under Program Files only in the running service). \
             Try another application."
                .to_string(),
        );
    }

    let services = if is_store || loc.is_empty() {
        Vec::new()
    } else {
        find_services_for_folder(&loc)
    };
    if !services.is_empty() {
        log(&format!(
            "Captured {} Windows service(s): {}",
            services.len(),
            services
                .iter()
                .map(|s| s.name.as_str())
                .collect::<Vec<_>>()
                .join(", ")
        ));
        if scope != "admin" {
            log("Service apps need administrator rights - installer will ask for them.");
            scope = "admin".to_string();
        }
    }

    let mut drivers: Vec<DriverInfo> = Vec::new();
    let mut tasks: Vec<TaskInfo> = Vec::new();
    let mut firewall: Vec<FirewallRule> = Vec::new();
    let mut env_vars: Vec<EnvVar> = Vec::new();
    if !is_store && !loc.is_empty() && Path::new(&loc).is_dir() {
        drivers = find_drivers_for_app(&app, &app_info.publisher, &loc, log);
        if !drivers.is_empty() {
            let drv_dir = payload.join("_pusa").join("drivers");
            core::ensure_dir(&drv_dir);
            let mut staged = Vec::new();
            for d in drivers {
                match fs::copy(&d.sys, drv_dir.join(&d.file)) {
                    Ok(_) => staged.push(d),
                    Err(e) => log(&format!(
                        "WARNING: could not copy driver {} ({})",
                        d.file, e
                    )),
                }
            }
            drivers = staged;
        }
        if include_tasks {
            let tasks_dir = payload.join("_pusa").join("tasks");
            core::ensure_dir(&tasks_dir);
            let candidates =
                inspect_scheduled_tasks(app_info, &app, &loc, main_exe.as_deref(), log);
            tasks = stage_scheduled_tasks(&candidates, &tasks_dir, &app, confirm_task, log);
        }
        firewall = find_firewall_rules(&loc, log);
        env_vars = find_env_vars(&loc, log);
        if !drivers.is_empty() || !tasks.is_empty() || !firewall.is_empty() || !env_vars.is_empty()
        {
            if scope != "admin" {
                scope = "admin".to_string();
            }
        }
    }

    let mut shortcuts = Vec::new();
    if is_store && create_shortcuts {
        log("Microsoft Store apps keep their own Start Menu entry - no shortcut needed.");
    }
    if !is_store && create_shortcuts && main_rel.is_some() {
        shortcuts.push(setup::Shortcut {
            kind: "startmenu".to_string(),
            name: app.clone(),
            target_rel: String::new(),
            args: String::new(),
        });
        shortcuts.push(setup::Shortcut {
            kind: "desktop".to_string(),
            name: app.clone(),
            target_rel: String::new(),
            args: String::new(),
        });
    }
    if !is_store && create_shortcuts && main_rel.is_none() {
        log("Shortcuts requested but no main executable was detected - skipped.");
    }
    log(&format!(
        "Main executable: {}",
        main_rel.as_deref().unwrap_or("not detected")
    ));
    let publisher = if app_info.publisher.is_empty() {
        app_info.name.clone()
    } else {
        app_info.publisher.clone()
    };
    let version = if app_info.version.is_empty() {
        "1.0.0.0".to_string()
    } else {
        app_info.version.clone()
    };
    let store_data = if is_store {
        let product_id = crate::store::resolve_product_id(app_info, log);
        Some(pusa_shared::StoreData {
            package_family_name: app_info.package_family_name.clone(),
            package_name: app_info.package_name.clone(),
            package_full_name: app_info.package_full_name.clone(),
            product_id,
            display_name: app.clone(),
            publisher: publisher.clone(),
            version: version.clone(),
        })
    } else {
        None
    };
    progress::set(0.84, "Preparing the installer");

    let opts = setup::SetupOptions {
        app_name: app,
        publisher,
        version,
        scope,
        payload_dir: Some(payload),
        reg_keys: exported,
        main_exe_rel: main_rel,
        icon_rel: None,
        icon_source: None,
        uninstall_key: None,
        shortcuts,
        out_exe: out_exe.to_path_buf(),
        services,
        install_folder: if is_store || loc.is_empty() {
            None
        } else {
            Some(loc)
        },
        drivers,
        tasks,
        firewall,
        env: env_vars,
        msi: None,
        store: store_data,
        app_identity,
    };
    progress::check()?;
    progress::scope("Packing files into the setup", 0.88, 0.11, || {
        progress::check()?;
        setup::build_setup(opts, log)
    })?;
    progress::set(0.99, "Finishing the setup");
    Ok(out_exe.to_string_lossy().to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn packed_guid_roundtrip() {
        let guid = "{D0C64307-D24A-4826-8827-F4C339E4063A}";
        let packed = pack_guid(guid).unwrap();
        assert_eq!(packed.len(), 32);
        assert_eq!(unpack_guid(&packed).unwrap(), guid);
    }

    #[test]
    fn splits_service_image() {
        let (exe, args) = split_image_path(r#""C:\Program Files\X\svc.exe" -k run"#);
        assert_eq!(exe, r"C:\Program Files\X\svc.exe");
        assert_eq!(args, "-k run");
    }

    #[test]
    fn appdata_identity_ignores_versions_and_installer_words() {
        assert_eq!(appdata_identity("ElectronMail 5.3.11"), "electronmail");
        assert_eq!(appdata_identity("7-Zip 26.03 (x64 edition)"), "7zip");
        assert_eq!(appdata_identity("My Tool Setup"), "mytool");
    }

    #[test]
    fn matches_appdata_folder_names_but_not_vendor_prefixes() {
        let info = AppInfo::default();
        let electron = appdata_candidates("ElectronMail 5.3.11", &info, None);
        assert!(appdata_folder_matches("electron-mail", &electron));
        assert!(appdata_folder_matches("ElectronMail", &electron));
        assert!(!appdata_folder_matches("electron", &electron));

        let drive = appdata_candidates("Google Drive", &info, None);
        assert!(!appdata_folder_matches("Google", &drive));

        let telegram = appdata_candidates("Telegram Desktop", &info, None);
        assert!(appdata_folder_matches("TelegramDesktop", &telegram));
        assert!(appdata_folder_matches("Telegram Desktop", &telegram));
    }

    #[test]
    fn discovers_appdata_folders_across_roaming_local_and_locallow() {
        let root = std::env::temp_dir().join(format!("pusa_appdata_test_{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let roaming = root.join("Roaming");
        let local = root.join("Local");
        let locallow = root.join("LocalLow");
        fs::create_dir_all(roaming.join("electron-mail")).unwrap();
        fs::create_dir_all(roaming.join("Microsoft")).unwrap();
        fs::create_dir_all(local.join("electron-mail")).unwrap();
        fs::create_dir_all(locallow.join("electron-mail")).unwrap();

        let info = AppInfo {
            name: "ElectronMail 5.3.11".to_string(),
            install_location: r"C:\Program Files\ElectronMail 5.3.11".to_string(),
            ..Default::default()
        };
        let roots = vec![
            ("Roaming", roaming),
            ("Local", local),
            ("LocalLow", locallow),
        ];
        let found = discover_appdata_folders(
            "ElectronMail 5.3.11",
            &info,
            Some(r"C:\Program Files\ElectronMail 5.3.11\electron-mail.exe"),
            &roots,
        );
        let mut kinds: Vec<&str> = found.iter().map(|(kind, _)| kind.as_str()).collect();
        kinds.sort();
        assert_eq!(kinds, vec!["Local", "LocalLow", "Roaming"]);
        assert!(found
            .iter()
            .all(|(_, path)| path.ends_with("electron-mail")));
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn favours_the_real_program_over_a_registered_crash_reporter() {
        let dir = std::env::temp_dir().join(format!("pusa_main_exe_{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let crash = dir.join("crashreporter.exe");
        let fdm = dir.join("fdm.exe");
        let wizard = dir.join("importwizard.exe");
        fs::write(&crash, b"MZ").unwrap();
        fs::write(&fdm, b"MZ").unwrap();
        fs::write(&wizard, b"MZ").unwrap();

        let app = AppInfo {
            name: "Free Download Manager".to_string(),
            install_location: dir.to_string_lossy().to_string(),
            display_icon: crash.to_string_lossy().to_string(),
            ..Default::default()
        };
        assert!(exe_rank(&app.name, &fdm, &dir) > exe_rank(&app.name, &crash, &dir));
        assert_eq!(
            best_exe(&app, &dir.to_string_lossy()),
            Some(fdm.to_string_lossy().to_string())
        );
        // The registered icon is a helper, so the folder scan wins.
        assert_eq!(
            detect_main_exe(&app, None),
            Some(fdm.to_string_lossy().to_string())
        );
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn dedupe_prefers_visible_entry_over_system_component_duplicate() {
        let dir =
            std::env::temp_dir().join(format!("pusa_dedupe_component_{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("PowerToys.exe"), b"MZ").unwrap();
        let location = dir.to_string_lossy().to_string();
        let system = AppInfo {
            name: "PowerToys (Preview)".to_string(),
            version: "0.102.0.0".to_string(),
            install_location: location.clone(),
            system_component: true,
            hive: "HKLM".to_string(),
            ..Default::default()
        };
        let user = AppInfo {
            name: "PowerToys (Preview) x64".to_string(),
            version: "0.102.0.0".to_string(),
            install_location: location,
            system_component: false,
            hive: "HKCU".to_string(),
            ..Default::default()
        };

        for ordered in [
            vec![system.clone(), user.clone()],
            vec![user.clone(), system.clone()],
        ] {
            let deduped = dedupe_apps(ordered);
            assert_eq!(deduped.len(), 1);
            assert!(!deduped[0].system_component);
            assert_eq!(deduped[0].hive, "HKCU");
            assert_eq!(deduped[0].name, "PowerToys (Preview) x64");
        }
        let _ = fs::remove_dir_all(&dir);
    }

    fn task_candidate(
        name: &str,
        task_path: &str,
        xml: &str,
        relation: TaskRelation,
    ) -> TaskCandidate {
        let file = safe_task_file(task_path, name);
        TaskCandidate {
            info: TaskInfo {
                name: name.to_string(),
                path: task_path.to_string(),
                file,
            },
            full_path: format!("{}{}", task_path, name),
            xml: xml.to_string(),
            relation,
        }
    }

    #[test]
    fn task_relation_distinguishes_folder_matches_from_name_guesses() {
        let folder = r"C:\Apps\Example";
        let xml_in_folder = r#"<Task><Actions><Exec><Command>C:\Apps\Example\example.exe</Command>
            <Arguments>--background</Arguments></Exec></Actions></Task>"#;
        let xml_elsewhere = r#"<Task><Actions><Exec><Command>C:\Program Files\Common Files\updater.exe</Command>
            </Exec></Actions></Task>"#;
        assert_eq!(
            task_relation(
                &["Example Browser"],
                Some(r"C:\Apps\Example\example.exe"),
                folder,
                "Example Browser Updater",
                r"\ExampleBrowser",
                xml_in_folder,
            ),
            Some(TaskRelation::Related)
        );
        assert_eq!(
            task_relation(
                &["Example Browser"],
                Some(r"C:\Apps\Example\example.exe"),
                folder,
                "Example Browser Updater",
                r"\ExampleBrowser",
                xml_elsewhere,
            ),
            Some(TaskRelation::Uncertain)
        );
        assert_eq!(
            task_relation(
                &["Example Browser"],
                Some(r"C:\Apps\Example\example.exe"),
                folder,
                "Windows Update",
                r"\Microsoft\Windows\Update",
                xml_elsewhere,
            ),
            None
        );
        // A sibling folder sharing the prefix must not count as a match.
        let sibling = r#"<Task><Actions><Exec><Command>C:\Apps\ExampleOther\tool.exe</Command>
            </Exec></Actions></Task>"#;
        assert_eq!(
            task_relation(
                &["Different App"],
                None,
                folder,
                "Other tool",
                r"\Other",
                sibling,
            ),
            None
        );
        // Very broad install folders (for example a drive root) never mark a
        // task as related on their own.
        assert_eq!(
            task_relation(
                &["Different App"],
                None,
                r"C:\",
                "Other tool",
                r"\Other",
                sibling,
            ),
            None
        );
        // Unicode names with short tokens are handled without splitting a
        // character boundary.
        let unicode_xml = r#"<Task><Actions><Exec><Command>C:\Tools\cay.exe</Command>
            </Exec></Actions></Task>"#;
        assert_eq!(
            task_relation(
                &["Çay Evi"],
                None,
                r"C:\Apps\Example",
                "Çayxana Çay",
                r"\Ayarlar",
                unicode_xml,
            ),
            Some(TaskRelation::Uncertain)
        );
    }

    #[test]
    fn task_command_is_extracted_from_xml() {
        let candidate = task_candidate(
            "Example Updater",
            r"\ExampleBrowser",
            r#"<Task><Actions><Exec><Command>"C:\Apps\Example\update.exe"</Command>
                <Arguments>--silent &amp; --quiet</Arguments></Exec></Actions></Task>"#,
            TaskRelation::Uncertain,
        );
        assert_eq!(
            candidate.command(),
            r#""C:\Apps\Example\update.exe" --silent & --quiet"#
        );
    }

    #[test]
    fn staging_tasks_asks_before_including_uncertain_ones() {
        let root = std::env::temp_dir().join(format!("pusa_tasks_stage_{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).unwrap();
        let related = task_candidate(
            "Example Sync",
            r"\ExampleBrowser",
            r#"<Task><Actions><Exec><Command>C:\Apps\Example\example.exe</Command>
                </Exec></Actions></Task>"#,
            TaskRelation::Related,
        );
        let uncertain = task_candidate(
            "Example Update",
            r"\ExampleBrowser",
            r#"<Task><Actions><Exec><Command>C:\Program Files\Common Files\upd.exe</Command>
                </Exec></Actions></Task>"#,
            TaskRelation::Uncertain,
        );
        let candidates = vec![related.clone(), uncertain.clone()];
        let log: Log = std::sync::Arc::new(|_| {});

        // Without a confirmation callback uncertain tasks default to No.
        let skipped = stage_scheduled_tasks(&candidates, &root, "Example Browser", None, &log);
        assert_eq!(skipped.len(), 1);
        assert_eq!(skipped[0].name, "Example Sync");
        assert!(root.join(&related.info.file).is_file());
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).unwrap();

        let seen = std::cell::RefCell::new(Vec::<String>::new());
        let refuse = |_app: &str, candidate: &TaskCandidate| {
            seen.borrow_mut().push(candidate.info.name.clone());
            false
        };
        let declined =
            stage_scheduled_tasks(&candidates, &root, "Example Browser", Some(&refuse), &log);
        assert_eq!(declined.len(), 1);
        assert_eq!(seen.borrow().as_slice(), ["Example Update"]);
        assert!(!root.join(&uncertain.info.file).exists());

        let accept = |_app: &str, _candidate: &TaskCandidate| true;
        let included =
            stage_scheduled_tasks(&candidates, &root, "Example Browser", Some(&accept), &log);
        assert_eq!(included.len(), 2);
        assert!(root.join(&uncertain.info.file).is_file());
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn captures_original_uninstall_and_app_paths_identity() {
        let pid = std::process::id();
        let base = format!(r"Software\PusaCaptureIdentityTest{pid}");
        let uninstall_path = format!(r"{}\Uninstall\TestApp", base);
        let exe_name = format!("PusaIdentityTest{pid}.exe");
        let app_paths_path = format!(
            r"Software\Microsoft\Windows\CurrentVersion\App Paths\{}",
            exe_name
        );
        let hkcu = RegKey::predef(HKEY_CURRENT_USER);
        let (uninstall_key, _) = hkcu.create_subkey(&uninstall_path).unwrap();
        uninstall_key
            .set_value("DisplayName", &"Pusa Identity Test")
            .unwrap();
        uninstall_key
            .set_value("DisplayVersion", &"7.8.9.0")
            .unwrap();
        uninstall_key
            .set_value("URLInfoAbout", &"https://identity.example/about")
            .unwrap();
        drop(uninstall_key);
        let (app_paths_key, _) = hkcu.create_subkey(&app_paths_path).unwrap();
        let main_exe = format!(r"C:\Test Apps\{}", exe_name);
        app_paths_key.set_value("", &main_exe).unwrap();
        app_paths_key.set_value("Path", &r"C:\Test Apps").unwrap();
        drop(app_paths_key);

        let info = AppInfo {
            name: "Pusa Identity Test".to_string(),
            hive: "HKCU".to_string(),
            uninstall_key: "Fake".to_string(),
            reg_path: format!("HKCU\\{}", uninstall_path),
            ..Default::default()
        };
        let log: Log = std::sync::Arc::new(|_| {});
        let identity = capture_app_identity(&info, Some(&main_exe), &log)
            .expect("original identity was not captured");
        assert_eq!(identity.hive, "HKCU");
        assert_eq!(identity.uninstall_path, uninstall_path);
        let version = identity
            .uninstall_values
            .iter()
            .find(|value| value.name == "DisplayVersion")
            .expect("DisplayVersion missing from identity");
        assert!(matches!(&version.value, RegValueKind::Sz(v) if v == "7.8.9.0"));
        let about = identity
            .uninstall_values
            .iter()
            .find(|value| value.name == "URLInfoAbout")
            .expect("URLInfoAbout missing from identity");
        assert!(
            matches!(&about.value, RegValueKind::Sz(v) if v == "https://identity.example/about")
        );

        assert_eq!(identity.app_paths_hive, "HKCU");
        assert!(
            identity
                .app_paths_path
                .eq_ignore_ascii_case(&app_paths_path),
            "captured App Paths path {} did not match {}",
            identity.app_paths_path,
            app_paths_path
        );
        assert_eq!(identity.app_paths_exe, exe_name);
        let path_value = identity
            .app_paths_values
            .iter()
            .find(|value| value.name == "Path")
            .expect("App Paths Path value missing");
        assert!(matches!(&path_value.value, RegValueKind::Sz(v) if v == r"C:\Test Apps"));
        assert!(identity
            .app_paths_values
            .iter()
            .any(|value| value.name.is_empty()
                && matches!(&value.value, RegValueKind::Sz(v) if v == &main_exe)));

        let _ = hkcu.delete_subkey_all(&app_paths_path);
        let _ = hkcu.delete_subkey_all(&base);
    }
}
