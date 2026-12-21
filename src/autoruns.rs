//! Read-only list of Windows autostart entries.
//!
//! Mirrors the useful part of Sysinternals Autoruns: Run/RunOnce registry
//! values, Startup folders, scheduled tasks and auto-start services/drivers.
//! Nothing in this module changes or disables an entry; the GUI only displays
//! the list.

use std::collections::HashSet;
use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use regex::Regex;
use winreg::enums::*;
use winreg::RegKey;
use winreg::HKEY;

/// How risky an autostart entry looks based on local, explainable checks.
/// This is not an antivirus verdict: `High` means "suspicious indicators were
/// found", not "Windows Defender confirms malware".
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum AutorunRisk {
    /// A file inside a Windows system folder.
    Trusted,
    /// Nothing suspicious was found.
    Low,
    /// Worth checking: missing file, script/interpreter, user-writable path.
    Review,
    /// Strong malware-like indicators (encoded PowerShell, Temp/Downloads
    /// executable, double extension, remote payload, and similar).
    High,
}

impl AutorunRisk {
    pub fn label(self) -> &'static str {
        match self {
            AutorunRisk::Trusted => "Windows component",
            AutorunRisk::Low => "Likely safe",
            AutorunRisk::Review => "Possibly malicious",
            AutorunRisk::High => "Malicious indicators",
        }
    }

    pub fn recommendation(self) -> &'static str {
        match self {
            AutorunRisk::Trusted => {
                "This file ships with Windows. Leave the entry alone unless Windows itself is \
                 malfunctioning."
            }
            AutorunRisk::Low => {
                "No suspicious pattern was found. Keep it if you recognise the application; \
                 disabling a working entry is usually unnecessary."
            }
            AutorunRisk::Review => {
                "Check the publisher, the file location and the command. If you do not recognise \
                 it, disable the entry from its own settings, Task Scheduler or Services. Do not \
                 delete the file first."
            }
            AutorunRisk::High => {
                "Treat this entry as suspicious. Do not run the file. Scan it with Microsoft \
                 Defender and check its digital signature and publisher before doing anything else."
            }
        }
    }
}

#[derive(Clone, Debug)]
pub struct AutorunEntry {
    /// Friendly display name resolved from file version information, the
    /// service display name, a task description or the file name. Falls back
    /// to `raw_name` when no friendlier name is available.
    pub name: String,
    /// Original technical identifier: Run value name, service key, task path
    /// or startup file name. Shown in the detail dialog and kept searchable.
    pub raw_name: String,
    /// Run key, Startup folder, Scheduled task, Service or Driver.
    pub kind: String,
    pub command: String,
    pub location: String,
    pub enabled: bool,
    /// Executable or file the entry starts, resolved to a path on disk.
    pub target: Option<String>,
    /// True when the target is a file that ships with Windows.
    pub windows_system: bool,
    /// Local heuristic assessment shown in the GUI.
    pub risk: AutorunRisk,
    /// Short, human-readable reasons behind `risk`.
    pub risk_reasons: Vec<String>,
}

impl AutorunEntry {
    fn matches(&self, query: &str) -> bool {
        if query.is_empty() {
            return true;
        }
        self.name.to_lowercase().contains(query)
            || self.raw_name.to_lowercase().contains(query)
            || self.command.to_lowercase().contains(query)
            || self.location.to_lowercase().contains(query)
            || self.kind.to_lowercase().contains(query)
            || self.risk.label().to_lowercase().contains(query)
            || (self.windows_system && "windows system".contains(query))
    }

    /// Plain-language explanation of what this class of autostart entry does.
    pub fn purpose(&self) -> &'static str {
        if self.kind.starts_with("RunOnce") {
            "Windows runs this command once when the user signs in, then removes the RunOnce \
             value. It is normally used to finish an installation."
        } else if self.kind.starts_with("Run") {
            "Windows runs this command every time the user signs in. It stays in the registry \
             until an application or the user removes it."
        } else if self.kind.starts_with("Startup folder") {
            "Windows opens every program, shortcut or script in this Startup folder when the user \
             signs in. Anything placed here runs without a separate confirmation prompt."
        } else if self.kind == "Scheduled task" {
            "Task Scheduler runs this command when the task's trigger fires: at sign-in, on a \
             schedule, after a system event, or when the machine is idle."
        } else if self.kind == "Service" {
            "The Windows Service Control Manager starts this background service automatically at \
             boot. Services usually have no window and can run with SYSTEM privileges."
        } else if self.kind == "Driver" {
            "Windows loads this kernel driver at boot. Drivers run with high privileges and can \
             affect every process on the machine."
        } else {
            "Windows or an application starts this item automatically."
        }
    }
}

fn escalate(risk: AutorunRisk, minimum: AutorunRisk) -> AutorunRisk {
    risk.max(minimum)
}

fn contains_any(text: &str, needles: &[&str]) -> bool {
    needles.iter().any(|needle| text.contains(needle))
}

fn is_user_writable_path(text: &str) -> bool {
    let text = text.replace('/', "\\").to_ascii_lowercase();
    // Microsoft-managed locations under ProgramData (Defender, Windows
    // Update, Edge updates) are protected by ACLs and must not be treated as
    // user-writable just because the parent folder is ProgramData.
    if text.contains("\\programdata\\microsoft\\") {
        return false;
    }
    contains_any(
        &text,
        &[
            "\\appdata\\",
            "\\temp\\",
            "\\tmp\\",
            "\\downloads\\",
            "\\users\\public\\",
            "\\programdata\\",
            "\\startup\\",
            "\\desktop\\",
            "\\documents\\",
        ],
    )
}

fn is_high_risk_folder(text: &str) -> bool {
    let text = text.replace('/', "\\").to_ascii_lowercase();
    contains_any(
        &text,
        &[
            "\\temp\\",
            "\\tmp\\",
            "\\downloads\\",
            "\\users\\public\\",
            "\\$recycle.bin\\",
        ],
    )
}

fn is_script_path(text: &str) -> bool {
    let text = text.trim().trim_matches('"').to_ascii_lowercase();
    contains_any(
        &text,
        &[
            ".ps1", ".vbs", ".vbe", ".js", ".jse", ".wsf", ".wsh", ".bat", ".cmd", ".hta", ".scr",
            ".msi", ".jar",
        ],
    )
}

fn has_double_extension(text: &str) -> bool {
    let text = text.to_ascii_lowercase();
    [
        ".pdf.exe",
        ".doc.exe",
        ".docx.exe",
        ".xls.exe",
        ".xlsx.exe",
        ".jpg.exe",
        ".jpeg.exe",
        ".png.exe",
        ".txt.exe",
        ".zip.exe",
        ".rar.exe",
        ".mp3.exe",
        ".mp4.exe",
    ]
    .iter()
    .any(|extension| text.contains(extension))
}

/// Assess one entry with explainable local checks. The GUI shows both the
/// resulting label and the reasons, so a user can decide for themselves.
pub fn assess_entry(entry: &AutorunEntry) -> (AutorunRisk, Vec<String>) {
    let mut risk = AutorunRisk::Low;
    let mut reasons = Vec::new();
    let command = entry.command.to_ascii_lowercase();
    let name = entry.name.to_ascii_lowercase();
    let target_text = entry
        .target
        .as_deref()
        .unwrap_or("")
        .replace('/', "\\")
        .to_ascii_lowercase();
    let target_exists = entry
        .target
        .as_deref()
        .is_some_and(|path| Path::new(path).exists());
    let target_missing = entry.target.is_none() || !target_exists;
    let user_writable = is_user_writable_path(&target_text) || is_user_writable_path(&command);
    let high_risk_folder = is_high_risk_folder(&target_text) || is_high_risk_folder(&command);
    let script = is_script_path(&target_text) || is_script_path(&command);

    if entry.windows_system {
        reasons.push("The target file is inside a Windows system folder.".to_string());
        return (AutorunRisk::Trusted, reasons);
    }

    // Built-in kernel drivers such as Beep, Null and CimFS have no ImagePath;
    // Windows loads them directly and there is no file to inspect.
    if entry.kind == "Driver" && entry.command.trim().is_empty() {
        reasons.push(
            "This is a built-in Windows driver with no separate executable path.".to_string(),
        );
        return (AutorunRisk::Trusted, reasons);
    }

    if contains_any(&command, &["powershell", "pwsh"]) {
        risk = escalate(risk, AutorunRisk::Review);
        reasons.push("The entry launches PowerShell.".to_string());
        if contains_any(
            &command,
            &[
                "-enc",
                "-encodedcommand",
                "frombase64string",
                "downloadstring",
                "invoke-webrequest",
                "start-bitstransfer",
                "iwr ",
                "curl ",
                "wget ",
            ],
        ) {
            risk = AutorunRisk::High;
            reasons.push(
                "PowerShell is used to decode or download hidden content. Legitimate startup \
                 entries almost never do this."
                    .to_string(),
            );
        }
        if contains_any(
            &command,
            &[
                "-windowstyle hidden",
                "-w hidden",
                "-nop",
                "-noprofile",
                "bypass",
            ],
        ) {
            risk = escalate(risk, AutorunRisk::Review);
            reasons.push(
                "PowerShell is started with hidden-window or execution-policy bypass flags."
                    .to_string(),
            );
        }
    }

    if contains_any(&command, &["mshta", "regsvr32", "rundll32"]) {
        risk = escalate(risk, AutorunRisk::Review);
        reasons.push(
            "The command uses a Windows host process that malware often abuses to run scripts or \
             remote content."
                .to_string(),
        );
        if contains_any(
            &command,
            &["http://", "https://", "javascript:", "vbscript:"],
        ) {
            risk = AutorunRisk::High;
            reasons.push("The host process is pointed at a remote or script URL.".to_string());
        }
    }

    if contains_any(&command, &["wscript", "cscript"]) {
        risk = escalate(risk, AutorunRisk::Review);
        reasons.push("The entry runs a Windows script host.".to_string());
    }

    if contains_any(&command, &["certutil", "bitsadmin"]) {
        risk = AutorunRisk::High;
        reasons.push(
            "certutil/bitsadmin are being used from an autostart entry; these tools are commonly \
             abused to download payloads."
                .to_string(),
        );
    }

    if contains_any(&command, &["cmd.exe /c", "cmd /c", "cmd.exe /k", "cmd /k"]) {
        risk = escalate(risk, AutorunRisk::Review);
        reasons.push("The entry starts a command shell.".to_string());
    }

    if contains_any(&command, &["http://", "https://", "ftp://"]) {
        risk = escalate(risk, AutorunRisk::Review);
        reasons.push("The command contains a network address.".to_string());
        if user_writable || script {
            risk = AutorunRisk::High;
            reasons.push(
                "A network address is combined with a user-writable file or script, which is a \
                 common malware pattern."
                    .to_string(),
            );
        }
    }

    if has_double_extension(&target_text) || has_double_extension(&command) {
        risk = AutorunRisk::High;
        reasons.push(
            "The file name uses a double extension (for example .pdf.exe) to disguise an \
             executable."
                .to_string(),
        );
    }

    if high_risk_folder && (script || target_text.ends_with(".exe")) {
        risk = AutorunRisk::High;
        reasons.push(
            "The program is stored in Temp, Downloads, Public or the Recycle Bin. Normal \
             applications install under Program Files or a vendor folder."
                .to_string(),
        );
    } else if user_writable {
        if script || target_missing {
            risk = escalate(risk, AutorunRisk::Review);
            reasons.push(
                "The target is in a user-writable folder and is a script or is missing. Such \
                 entries are easy for other programs to replace."
                    .to_string(),
            );
        } else {
            reasons.push(
                "The target is in a user profile folder. This is normal for per-user apps, but \
                 the file is writable by the user."
                    .to_string(),
            );
        }
    }

    if script {
        risk = escalate(risk, AutorunRisk::Review);
        reasons
            .push("The entry runs a script rather than a normal installed executable.".to_string());
    }

    if target_missing {
        reasons.push(
            "The target file could not be found. The entry may be stale, or the command may be \
             hidden behind another interpreter."
                .to_string(),
        );
    }

    if matches!(entry.kind.as_str(), "Service" | "Driver" | "Scheduled task")
        && user_writable
        && !high_risk_folder
    {
        risk = escalate(risk, AutorunRisk::Review);
        reasons.push(
            "A privileged service, driver or scheduled task points into a user-writable folder."
                .to_string(),
        );
    }

    let impersonates_system = contains_any(
        &name,
        &[
            "svchost",
            "lsass",
            "csrss",
            "winlogon",
            "explorer",
            "windows update",
            "security center",
            "defender",
        ],
    );
    if impersonates_system {
        risk = escalate(risk, AutorunRisk::Review);
        reasons.push(
            "The entry name imitates a Windows component, but its file is not in a Windows \
             system folder."
                .to_string(),
        );
    }

    if risk == AutorunRisk::Low {
        reasons.push(
            "No suspicious command pattern was found. The file is in a normal program folder or \
             could not be assessed further."
                .to_string(),
        );
    }

    (risk, reasons)
}

fn finalize_entry(mut entry: AutorunEntry) -> AutorunEntry {
    let (risk, reasons) = assess_entry(&entry);
    entry.risk = risk;
    entry.risk_reasons = reasons;
    entry
}

pub fn filtered(entries: &[AutorunEntry], query: &str) -> Vec<usize> {
    let query = query.trim().to_lowercase();
    entries
        .iter()
        .enumerate()
        .filter(|(_, entry)| entry.matches(&query))
        .map(|(idx, _)| idx)
        .collect()
}

fn utf16_z(bytes: &[u8]) -> String {
    let units: Vec<u16> = bytes
        .as_chunks::<2>()
        .0
        .iter()
        .map(|pair| u16::from_le_bytes(*pair))
        .collect();
    let end = units.iter().position(|&u| u == 0).unwrap_or(units.len());
    String::from_utf16_lossy(&units[..end])
}

fn raw_string(value: &winreg::RegValue) -> Option<String> {
    use winreg::enums::{REG_EXPAND_SZ, REG_MULTI_SZ, REG_SZ};
    match value.vtype {
        REG_SZ | REG_EXPAND_SZ => Some(utf16_z(&value.bytes)),
        REG_MULTI_SZ => {
            let units: Vec<u16> = value
                .bytes
                .as_chunks::<2>()
                .0
                .iter()
                .map(|pair| u16::from_le_bytes(*pair))
                .collect();
            let mut parts: Vec<String> = Vec::new();
            for part in units.split(|&u| u == 0) {
                if part.is_empty() {
                    continue;
                }
                parts.push(String::from_utf16_lossy(part));
            }
            Some(parts.join(" | "))
        }
        _ => None,
    }
}

/// Resolve localized resource strings such as `@%SystemRoot%\System32\drivers\foo.sys,-100`
/// through Windows; the raw string is not useful in the list.
fn resolve_indirect(text: &str) -> Option<String> {
    use windows::core::PCWSTR;
    use windows::Win32::UI::Shell::SHLoadIndirectString;
    let wide: Vec<u16> = text.encode_utf16().chain(std::iter::once(0)).collect();
    let mut buffer = [0u16; 512];
    let ok = unsafe { SHLoadIndirectString(PCWSTR(wide.as_ptr()), &mut buffer, None) };
    if ok.is_err() {
        return None;
    }
    let end = buffer.iter().position(|&c| c == 0).unwrap_or(buffer.len());
    let resolved = String::from_utf16_lossy(&buffer[..end]).trim().to_string();
    (!resolved.is_empty() && !resolved.starts_with('@')).then_some(resolved)
}

/// Resolve a service's `DisplayName` to human-readable text. Returns `None`
/// when it is missing, equals the technical service key, or is an unresolved
/// indirect string such as `@oem13.inf,%ServiceDisplayName%...` (the target
/// executable's version resource is a better fallback in that case).
fn resolved_display_name(raw: Option<String>, fallback: &str) -> Option<String> {
    let text = raw?.trim().to_string();
    if text.is_empty() {
        return None;
    }
    let resolved = if text.starts_with('@') {
        resolve_indirect(&text)?
    } else {
        text
    };
    let resolved = resolved.trim();
    if resolved.is_empty() || resolved.starts_with('@') || resolved.eq_ignore_ascii_case(fallback) {
        return None;
    }
    Some(resolved.to_string())
}

/// Read the FileDescription (or ProductName) from a target executable's
/// version resource so the list can show a name people recognise instead of a
/// process file name or registry value name.
fn friendly_target_name(target: Option<&str>) -> Option<String> {
    let target = target?.trim();
    if target.is_empty() {
        return None;
    }
    let path = Path::new(target);
    if !path.is_file() {
        return None;
    }
    let info = crate::core::file_version_info(path);
    let name = info.friendly_name()?.trim();
    if name.is_empty() || name.starts_with('@') {
        return None;
    }
    // Generic descriptions such as "Application" or "Setup" are less useful
    // than the original registry value or service name.
    if matches!(
        name.to_ascii_lowercase().as_str(),
        "application" | "setup" | "installer" | "program" | "launcher"
    ) {
        return None;
    }
    Some(name.to_string())
}

/// Resolve a `.lnk` shortcut to its target so Startup folder entries show the
/// real program name and path. Returns `None` when COM cannot read the link.
#[cfg(windows)]
fn resolve_shortcut(path: &Path) -> Option<PathBuf> {
    use std::os::windows::ffi::OsStrExt;
    use windows::core::{Interface, PCWSTR};
    use windows::Win32::System::Com::{
        CoCreateInstance, CoInitializeEx, CoUninitialize, IPersistFile, CLSCTX_INPROC_SERVER,
        COINIT_APARTMENTTHREADED, STGM_READ,
    };
    use windows::Win32::UI::Shell::{IShellLinkW, ShellLink};
    unsafe {
        let init = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        let result = (|| -> Option<PathBuf> {
            let link: IShellLinkW =
                CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER).ok()?;
            let persist: IPersistFile = link.cast().ok()?;
            let wide: Vec<u16> = path
                .as_os_str()
                .encode_wide()
                .chain(std::iter::once(0))
                .collect();
            persist.Load(PCWSTR(wide.as_ptr()), STGM_READ).ok()?;
            let mut buffer = [0u16; 32768];
            link.GetPath(&mut buffer, std::ptr::null_mut(), 0).ok()?;
            let end = buffer.iter().position(|&c| c == 0).unwrap_or(buffer.len());
            let text = String::from_utf16_lossy(&buffer[..end]);
            let trimmed = text.trim();
            if trimmed.is_empty() {
                return None;
            }
            let target = PathBuf::from(trimmed);
            target.exists().then_some(target)
        })();
        if init.is_ok() {
            CoUninitialize();
        }
        result
    }
}

#[cfg(not(windows))]
fn resolve_shortcut(_path: &Path) -> Option<PathBuf> {
    None
}

fn task_description_regex() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"(?is)<Description>\s*(.*?)\s*</Description>").unwrap())
}

/// Extract the human-readable Description element from a task XML file.
fn task_description(text: &str) -> Option<String> {
    let caps = task_description_regex().captures(text)?;
    let raw = xml_unescape(caps.get(1)?.as_str().trim());
    let cleaned = raw.split_whitespace().collect::<Vec<_>>().join(" ");
    if cleaned.is_empty() || cleaned.starts_with('@') {
        return None;
    }
    Some(cleaned)
}

fn value_string(key: &RegKey, name: &str) -> Option<String> {
    if let Ok(text) = key.get_value::<String, _>(name) {
        return Some(text);
    }
    key.get_raw_value(name)
        .ok()
        .and_then(|value| raw_string(&value))
}

fn system_root() -> Option<PathBuf> {
    env::var("SystemRoot")
        .ok()
        .filter(|s| !s.trim().is_empty())
        .map(PathBuf::from)
}

/// Folders whose files ship with Windows. `SystemRoot` is the main one;
/// Defender and the legacy Windows accessories live under Program Files.
fn windows_system_dirs() -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    if let Some(root) = system_root() {
        dirs.push(root);
    }
    for var in ["ProgramFiles", "ProgramFiles(x86)"] {
        if let Ok(base) = env::var(var) {
            if base.trim().is_empty() {
                continue;
            }
            for sub in [
                "Windows Defender",
                "Windows NT",
                "Internet Explorer",
                "Windows Media Player",
                "Windows Mail",
                "Windows Sidebar",
            ] {
                dirs.push(Path::new(&base).join(sub));
            }
        }
    }
    // Defender's platform binaries live under ProgramData, not Program Files.
    if let Ok(base) = env::var("ProgramData") {
        if !base.trim().is_empty() {
            dirs.push(Path::new(&base).join("Microsoft").join("Windows Defender"));
        }
    }
    dirs
}

/// Whether `path` lives in the Windows folder (or another folder that ships
/// with Windows), which means the entry is a Windows system feature.
pub fn is_windows_system_path(path: &Path) -> bool {
    let text = path.to_string_lossy().replace('/', "\\");
    let text = text.trim();
    if text.is_empty() {
        return false;
    }
    windows_system_dirs().iter().any(|dir| {
        let dir = dir.to_string_lossy().replace('/', "\\");
        let dir = dir.trim_end_matches(['\\', '/']);
        crate::core::strip_prefix_ci(text, dir).is_some()
    })
}

/// Normalise a Run/Service/Task command to a plain path: expand `%VAR%`,
/// remove `\??\`, and resolve `\SystemRoot\...` / `System32\...` prefixes.
fn command_text(command: &str) -> String {
    let mut text = crate::core::expand_env_vars(command.trim());
    if let Some(rest) = text.strip_prefix(r"\??\") {
        text = rest.to_string();
    }
    let mut text = text.trim().to_string();
    if let Some(root) = system_root() {
        let root_text = root
            .to_string_lossy()
            .trim_end_matches(['\\', '/'])
            .to_string();
        if let Some(rest) = crate::core::strip_prefix_ci(&text, r"\SystemRoot") {
            if rest != "." {
                text = format!("{}\\{}", root_text, rest);
            }
        } else if crate::core::strip_prefix_ci(&text, "System32").is_some()
            || crate::core::strip_prefix_ci(&text, "SysWOW64").is_some()
        {
            text = format!("{}\\{}", root_text, text);
        }
        text
    } else if let Some(rest) = crate::core::strip_prefix_ci(&text, r"\SystemRoot") {
        if rest != "." {
            rest.trim_start_matches('\\').to_string()
        } else {
            text
        }
    } else {
        text
    }
}

/// Candidate executable paths from a command line. Quoted paths are used as
/// they are; unquoted commands are split at whitespace and longer prefixes are
/// tried first, so `C:\Program Files\App\app.exe -arg` still resolves.
fn command_candidates(text: &str) -> Vec<String> {
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return Vec::new();
    }
    if let Some(rest) = trimmed.strip_prefix('"') {
        if let Some(end) = rest.find('"') {
            return vec![rest[..end].to_string()];
        }
    }
    let mut candidates = Vec::new();
    let mut in_quotes = false;
    for (index, ch) in trimmed.char_indices() {
        if ch == '"' {
            in_quotes = !in_quotes;
        } else if ch.is_whitespace() && !in_quotes {
            let candidate = trimmed[..index].trim().trim_matches('"');
            if !candidate.is_empty() {
                candidates.push(candidate.to_string());
            }
        }
    }
    let last = trimmed.trim().trim_matches('"');
    if !last.is_empty() {
        candidates.push(last.to_string());
    }
    candidates.reverse();
    candidates
}

fn bare_exe_candidates(name: &str) -> Vec<PathBuf> {
    let mut out = Vec::new();
    if let Some(root) = system_root() {
        for sub in ["System32", "SysWOW64", ""] {
            let mut path = root.clone();
            if !sub.is_empty() {
                path.push(sub);
            }
            path.push(name);
            out.push(path);
        }
        out.push(root.join("System32").join("drivers").join(name));
    }
    out
}

fn resolve_command(command: &str) -> Option<PathBuf> {
    let text = command_text(command);
    let candidates = command_candidates(&text);
    for candidate in &candidates {
        let candidate = candidate.trim().trim_end_matches(',');
        if candidate.is_empty() {
            continue;
        }
        let path = Path::new(candidate);
        if path.is_file() || path.is_dir() {
            return Some(path.to_path_buf());
        }
        if !candidate.contains('\\') && !candidate.contains('/') && !candidate.contains(':') {
            if let Some(found) = bare_exe_candidates(candidate)
                .into_iter()
                .find(|p| p.is_file())
            {
                return Some(found);
            }
        }
    }
    // Nothing exists on disk (stale entry, or the service is stopped). Still
    // report the most plausible executable path instead of a truncated token
    // such as `C:\Program` from an unquoted `C:\Program Files\...` command.
    candidates
        .iter()
        .map(|candidate| candidate.trim().trim_end_matches(',').trim_matches('"'))
        .filter(|candidate| !candidate.is_empty())
        .find(|candidate| {
            let lower = candidate.replace('/', "\\").to_ascii_lowercase();
            [".exe", ".com", ".bat", ".cmd", ".sys", ".dll", ".msi"]
                .iter()
                .any(|extension| lower.ends_with(extension))
        })
        .or_else(|| {
            candidates
                .iter()
                .map(|candidate| candidate.trim().trim_end_matches(','))
                .find(|candidate| {
                    candidate.as_bytes().get(1) == Some(&b':')
                        && !candidate.chars().any(char::is_whitespace)
                })
        })
        .map(PathBuf::from)
}

/// Resolve a Run/Service/Task command to the executable on disk. Used by the
/// protection monitor when a new autostart entry appears while it is running.
pub fn resolve_target(command: &str) -> Option<PathBuf> {
    resolve_command(command)
}

fn target_fields(command: &str) -> (Option<String>, bool) {
    let target = resolve_command(command).map(|path| {
        let is_lnk = path
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("lnk"));
        if is_lnk {
            resolve_shortcut(&path).unwrap_or(path)
        } else {
            path
        }
    });
    let windows_system = target.as_deref().is_some_and(is_windows_system_path);
    (
        target.map(|p| p.to_string_lossy().to_string()),
        windows_system,
    )
}

fn run_keys() -> Vec<AutorunEntry> {
    let mut out = Vec::new();
    let roots: [(HKEY, &str, &str); 6] = [
        (
            HKEY_CURRENT_USER,
            r"Software\Microsoft\Windows\CurrentVersion\Run",
            "Run (HKCU)",
        ),
        (
            HKEY_CURRENT_USER,
            r"Software\Microsoft\Windows\CurrentVersion\RunOnce",
            "RunOnce (HKCU)",
        ),
        (
            HKEY_LOCAL_MACHINE,
            r"SOFTWARE\Microsoft\Windows\CurrentVersion\Run",
            "Run (HKLM)",
        ),
        (
            HKEY_LOCAL_MACHINE,
            r"SOFTWARE\Microsoft\Windows\CurrentVersion\RunOnce",
            "RunOnce (HKLM)",
        ),
        (
            HKEY_LOCAL_MACHINE,
            r"SOFTWARE\WOW6432Node\Microsoft\Windows\CurrentVersion\Run",
            "Run (HKLM 32-bit)",
        ),
        (
            HKEY_LOCAL_MACHINE,
            r"SOFTWARE\WOW6432Node\Microsoft\Windows\CurrentVersion\RunOnce",
            "RunOnce (HKLM 32-bit)",
        ),
    ];
    for (hive, path, kind) in roots {
        let Ok(key) = RegKey::predef(hive).open_subkey_with_flags(path, KEY_READ | KEY_WOW64_64KEY)
        else {
            continue;
        };
        let hive_name = if hive == HKEY_CURRENT_USER {
            "HKCU"
        } else {
            "HKLM"
        };
        for name in key.enum_values().flatten().map(|(name, _)| name) {
            if let Some(command) = value_string(&key, &name) {
                if command.trim().is_empty() {
                    continue;
                }
                let (target, windows_system) = target_fields(&command);
                let friendly = friendly_target_name(target.as_deref());
                out.push(finalize_entry(AutorunEntry {
                    name: friendly.unwrap_or_else(|| name.clone()),
                    raw_name: name,
                    kind: kind.to_string(),
                    command,
                    location: format!("{}\\{}", hive_name, path),
                    enabled: true,
                    target,
                    windows_system,
                    risk: AutorunRisk::Low,
                    risk_reasons: Vec::new(),
                }));
            }
        }
    }
    out
}

fn startup_folders() -> Vec<AutorunEntry> {
    let mut out = Vec::new();
    let mut roots: Vec<(PathBuf, &str)> = Vec::new();
    if let Ok(appdata) = env::var("APPDATA") {
        if !appdata.trim().is_empty() {
            roots.push((
                Path::new(&appdata).join(r"Microsoft\Windows\Start Menu\Programs\Startup"),
                "Startup folder (user)",
            ));
        }
    }
    if let Ok(programdata) = env::var("PROGRAMDATA") {
        if !programdata.trim().is_empty() {
            roots.push((
                Path::new(&programdata).join(r"Microsoft\Windows\Start Menu\Programs\Startup"),
                "Startup folder (all users)",
            ));
        }
    }
    for (folder, kind) in roots {
        let Ok(entries) = fs::read_dir(&folder) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if !path.is_file() {
                continue;
            }
            let file_name = entry.file_name().to_string_lossy().to_string();
            if file_name.eq_ignore_ascii_case("desktop.ini") {
                continue;
            }
            let stem = path
                .file_stem()
                .map(|s| s.to_string_lossy().to_string())
                .unwrap_or_else(|| file_name.clone());
            let resolved_target = path
                .extension()
                .is_some_and(|ext| ext.eq_ignore_ascii_case("lnk"))
                .then(|| resolve_shortcut(&path))
                .flatten();
            let target_path = resolved_target.unwrap_or_else(|| path.clone());
            let windows_system = is_windows_system_path(&target_path);
            let target_text = target_path.to_string_lossy().to_string();
            let friendly = friendly_target_name(Some(&target_text));
            out.push(finalize_entry(AutorunEntry {
                name: friendly.unwrap_or(stem),
                raw_name: file_name,
                kind: kind.to_string(),
                command: path.to_string_lossy().to_string(),
                location: folder.to_string_lossy().to_string(),
                enabled: true,
                target: Some(target_path.to_string_lossy().to_string()),
                windows_system,
                risk: AutorunRisk::Low,
                risk_reasons: Vec::new(),
            }));
        }
    }
    out
}

fn task_regex() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r"(?is)<Command>(.*?)</Command>|<Arguments>(.*?)</Arguments>").unwrap()
    })
}

/// Extract the executable and arguments from a Task Scheduler XML file.
pub fn parse_task_xml(text: &str) -> Option<(String, bool)> {
    let mut command: Option<String> = None;
    let mut arguments: Option<String> = None;
    for caps in task_regex().captures_iter(text) {
        if let Some(value) = caps.get(1) {
            if command.is_none() {
                command = Some(xml_unescape(value.as_str().trim()));
            }
        } else if let Some(value) = caps.get(2) {
            if arguments.is_none() {
                arguments = Some(xml_unescape(value.as_str().trim()));
            }
        }
    }
    let mut command = command?;
    if let Some(arguments) = arguments.filter(|a| !a.is_empty()) {
        command.push(' ');
        command.push_str(&arguments);
    }
    let disabled = text.to_lowercase().contains("<enabled>false</enabled>");
    Some((command, !disabled))
}

fn xml_unescape(text: &str) -> String {
    text.replace("&quot;", "\"")
        .replace("&apos;", "'")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&amp;", "&")
}

fn scheduled_tasks() -> Vec<AutorunEntry> {
    let Some(system_root) = env::var("SystemRoot").ok().filter(|s| !s.trim().is_empty()) else {
        return Vec::new();
    };
    let root = Path::new(&system_root).join("System32").join("Tasks");
    if !root.is_dir() {
        return Vec::new();
    }
    let mut out = Vec::new();
    for entry in walkdir::WalkDir::new(&root)
        .max_depth(8)
        .into_iter()
        .flatten()
    {
        if !entry.file_type().is_file() {
            continue;
        }
        let path = entry.path();
        let Ok(text) = fs::read_to_string(path) else {
            continue;
        };
        let Some((command, enabled)) = parse_task_xml(&text) else {
            continue;
        };
        let relative = path.strip_prefix(&root).unwrap_or(path);
        let name = relative
            .components()
            .map(|c| c.as_os_str().to_string_lossy().to_string())
            .collect::<Vec<_>>()
            .join("\\");
        let command_target = resolve_command(&command);
        let windows_system = command_target
            .as_deref()
            .is_some_and(is_windows_system_path);
        // If the task command no longer resolves, opening the task XML file
        // itself is still useful.
        let target = command_target.or_else(|| Some(path.to_path_buf()));
        let target_text = target.as_ref().map(|p| p.to_string_lossy().to_string());
        let friendly = task_description(&text)
            .or_else(|| friendly_target_name(target_text.as_deref()))
            .unwrap_or_else(|| name.clone());
        out.push(finalize_entry(AutorunEntry {
            name: friendly,
            raw_name: name.clone(),
            kind: "Scheduled task".to_string(),
            command,
            location: format!("\\{}", name),
            enabled,
            target: target_text,
            windows_system,
            risk: AutorunRisk::Low,
            risk_reasons: Vec::new(),
        }));
    }
    out
}

fn services() -> Vec<AutorunEntry> {
    let mut out = Vec::new();
    let Ok(root) = RegKey::predef(HKEY_LOCAL_MACHINE)
        .open_subkey_with_flags(r"SYSTEM\CurrentControlSet\Services", KEY_READ)
    else {
        return out;
    };
    for name in root.enum_keys().flatten() {
        let Ok(key) = root.open_subkey_with_flags(&name, KEY_READ) else {
            continue;
        };
        let Ok(start) = key.get_value::<u32, _>("Start") else {
            continue;
        };
        // 0 = boot, 1 = system, 2 = automatic. Demand-start services are not
        // autoruns in the everyday sense.
        if start > 2 {
            continue;
        }
        let service_type = key.get_value::<u32, _>("Type").unwrap_or(0x10);
        let driver = service_type & 0x1 != 0 || service_type & 0x2 != 0;
        let image = value_string(&key, "ImagePath").unwrap_or_default();
        if image.trim().is_empty() && !driver {
            continue;
        }
        let (target, windows_system) = target_fields(&image);
        let raw_display = value_string(&key, "DisplayName");
        let friendly = resolved_display_name(raw_display, &name)
            .or_else(|| friendly_target_name(target.as_deref()))
            .unwrap_or_else(|| name.clone());
        out.push(finalize_entry(AutorunEntry {
            name: friendly,
            raw_name: name.clone(),
            kind: if driver { "Driver" } else { "Service" }.to_string(),
            command: image,
            location: format!(r"HKLM\SYSTEM\CurrentControlSet\Services\{}", name),
            enabled: true,
            target,
            windows_system,
            risk: AutorunRisk::Low,
            risk_reasons: Vec::new(),
        }));
    }
    out
}

/// Collect every autostart entry. Individual inaccessible locations are
/// skipped instead of failing the whole scan.
pub fn scan() -> Result<Vec<AutorunEntry>, String> {
    let mut entries = Vec::new();
    entries.extend(run_keys());
    entries.extend(startup_folders());
    entries.extend(scheduled_tasks());
    entries.extend(services());

    let mut seen = HashSet::new();
    entries.retain(|entry| {
        seen.insert((
            entry.kind.to_lowercase(),
            entry.raw_name.to_lowercase(),
            entry.command.to_lowercase(),
        ))
    });
    entries.sort_by(|a, b| {
        // Suspicious and malicious entries come first, ordinary entries in
        // the middle and Windows system components at the bottom.
        b.risk
            .cmp(&a.risk)
            .then_with(|| a.kind.to_lowercase().cmp(&b.kind.to_lowercase()))
            .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
    });
    Ok(entries)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_a_task_command_and_enabled_state() {
        let xml = r#"
            <Task>
              <Settings><Enabled>false</Enabled></Settings>
              <Actions>
                <Exec>
                  <Command>&quot;C:\Program Files\App\app.exe&quot;</Command>
                  <Arguments>--startup</Arguments>
                </Exec>
              </Actions>
            </Task>"#;
        let (command, enabled) = parse_task_xml(xml).unwrap();
        assert_eq!(command, r#""C:\Program Files\App\app.exe" --startup"#);
        assert!(!enabled);
    }

    #[test]
    fn ignores_task_xml_without_a_command() {
        assert!(parse_task_xml("<Task></Task>").is_none());
    }

    #[test]
    fn filters_by_name_command_and_kind() {
        let entries = vec![
            AutorunEntry {
                name: "OneDrive".to_string(),
                raw_name: "OneDrive".to_string(),
                kind: "Run (HKCU)".to_string(),
                command: "OneDrive.exe /background".to_string(),
                location: "HKCU\\Run".to_string(),
                enabled: true,
                target: None,
                windows_system: false,
                risk: AutorunRisk::Low,
                risk_reasons: Vec::new(),
            },
            AutorunEntry {
                name: "Driver".to_string(),
                raw_name: "Driver".to_string(),
                kind: "Service".to_string(),
                command: "system32\\driver.sys".to_string(),
                location: "HKLM\\Services\\driver".to_string(),
                enabled: true,
                target: None,
                windows_system: true,
                risk: AutorunRisk::Low,
                risk_reasons: Vec::new(),
            },
        ];
        assert_eq!(filtered(&entries, "onedrive"), vec![0]);
        assert_eq!(filtered(&entries, "service"), vec![1]);
        assert_eq!(filtered(&entries, "windows"), vec![1]);
        assert_eq!(filtered(&entries, ""), vec![0, 1]);
    }

    #[test]
    fn resolves_system_files_from_commands() {
        if let Ok(root) = env::var("SystemRoot") {
            let notepad = Path::new(&root).join(r"System32\notepad.exe");
            if notepad.is_file() {
                assert!(is_windows_system_path(&notepad));
                let resolved = resolve_command("notepad.exe /something").unwrap();
                assert!(resolved
                    .to_string_lossy()
                    .to_lowercase()
                    .ends_with(r"system32\notepad.exe"));
                let (target, system) = target_fields(&format!("\"{}\" /x", notepad.display()));
                assert!(system);
                assert_eq!(target.as_deref(), Some(notepad.to_string_lossy().as_ref()));
                assert!(resolve_command(r"\SystemRoot\System32\notepad.exe").is_some());
            }
        }
        assert!(!is_windows_system_path(Path::new(
            r"C:\Program Files\SomeApp\app.exe"
        )));
    }

    fn entry(name: &str, kind: &str, command: &str, target: Option<&str>) -> AutorunEntry {
        AutorunEntry {
            name: name.to_string(),
            raw_name: name.to_string(),
            kind: kind.to_string(),
            command: command.to_string(),
            location: "HKCU\\Run".to_string(),
            enabled: true,
            target: target.map(str::to_string),
            windows_system: false,
            risk: AutorunRisk::Low,
            risk_reasons: Vec::new(),
        }
    }

    #[test]
    fn windows_components_are_trusted() {
        let mut item = entry(
            "Security Health",
            "Run (HKLM)",
            r"C:\Windows\System32\SecurityHealthSystray.exe",
            Some(r"C:\Windows\System32\SecurityHealthSystray.exe"),
        );
        item.windows_system = true;
        let (risk, reasons) = assess_entry(&item);
        assert_eq!(risk, AutorunRisk::Trusted);
        assert!(reasons
            .iter()
            .any(|reason| reason.contains("Windows system")));
    }

    #[test]
    fn flags_encoded_powershell_from_temp_as_malicious() {
        let item = entry(
            "Windows Update",
            "Run (HKCU)",
            r#"powershell -nop -w hidden -enc SQBFAFgAIAAoAE4AZQB3AC0ATwBiAGoAZQBjAHQAIABOAGUAdAAuAFcAZQBiAEMAbABpAGUAbgB0ACkA"#,
            Some(r"C:\Users\Amin\AppData\Local\Temp\update.exe"),
        );
        let (risk, reasons) = assess_entry(&item);
        assert_eq!(risk, AutorunRisk::High);
        assert!(reasons.iter().any(|reason| reason.contains("PowerShell")));
        assert!(reasons.iter().any(|reason| reason.contains("imitate")));
    }

    #[test]
    fn a_stale_program_files_entry_stays_low_but_explains_itself() {
        let item = entry(
            "Old Startup Helper",
            "Run (HKCU)",
            r"C:\Program Files\OldApp\helper.exe",
            Some(r"C:\Program Files\OldApp\helper.exe"),
        );
        let (risk, reasons) = assess_entry(&item);
        assert_eq!(risk, AutorunRisk::Low);
        assert!(reasons
            .iter()
            .any(|reason| reason.contains("could not be found")));
    }

    #[test]
    fn a_missing_target_in_a_user_writable_folder_needs_review() {
        let item = entry(
            "Updater",
            "Run (HKCU)",
            r"C:\Users\Amin\AppData\Roaming\Updater\run.exe",
            Some(r"C:\Users\Amin\AppData\Roaming\Updater\run.exe"),
        );
        let (risk, reasons) = assess_entry(&item);
        assert_eq!(risk, AutorunRisk::Review);
        assert!(reasons
            .iter()
            .any(|reason| reason.contains("user-writable")));
    }

    #[test]
    fn unquoted_missing_path_with_spaces_is_not_truncated() {
        let resolved = resolve_command(r"C:\Program Files\Old App\helper.exe --startup");
        assert_eq!(
            resolved.as_deref(),
            Some(Path::new(r"C:\Program Files\Old App\helper.exe"))
        );
    }

    #[test]
    fn builtin_drivers_without_image_are_trusted() {
        let item = entry("Beep", "Driver", "", None);
        let (risk, reasons) = assess_entry(&item);
        assert_eq!(risk, AutorunRisk::Trusted);
        assert!(reasons.iter().any(|reason| reason.contains("built-in")));
    }

    #[test]
    fn extracts_friendly_task_description() {
        let xml = r#"<Task><RegistrationInfo><Description>Keeps &amp; updates apps</Description></RegistrationInfo></Task>"#;
        assert_eq!(
            task_description(xml).as_deref(),
            Some("Keeps & updates apps")
        );
        assert!(task_description(
            "<Task><Description>@%SystemRoot%\\System32\\shell32.dll,-1</Description></Task>"
        )
        .is_none());
        assert!(task_description("<Task></Task>").is_none());
    }

    #[test]
    fn friendly_names_use_version_resources_when_available() {
        assert_eq!(
            friendly_target_name(Some(r"C:\does\not\exist\missing.exe")),
            None
        );
        if let Ok(root) = env::var("SystemRoot") {
            let notepad = Path::new(&root).join(r"System32\notepad.exe");
            if notepad.is_file() {
                let text = notepad.to_string_lossy().to_string();
                let name = friendly_target_name(Some(&text))
                    .expect("notepad should have a version description");
                assert!(!name.trim().is_empty());
                assert!(!name.contains('\\'));
            }
        }
    }
}
