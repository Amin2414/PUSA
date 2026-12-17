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

#[derive(Clone, Debug)]
pub struct AutorunEntry {
    pub name: String,
    /// Run key, Startup folder, Scheduled task, Service or Driver.
    pub kind: String,
    pub command: String,
    pub location: String,
    pub enabled: bool,
    /// Executable or file the entry starts, resolved to a path on disk.
    pub target: Option<String>,
    /// True when the target is a file that ships with Windows.
    pub windows_system: bool,
}

impl AutorunEntry {
    fn matches(&self, query: &str) -> bool {
        if query.is_empty() {
            return true;
        }
        self.name.to_lowercase().contains(query)
            || self.command.to_lowercase().contains(query)
            || self.location.to_lowercase().contains(query)
            || self.kind.to_lowercase().contains(query)
            || (self.windows_system && "windows system".contains(query))
    }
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

fn display_name(raw: Option<String>, fallback: &str) -> String {
    let Some(text) = raw.map(|s| s.trim().to_string()).filter(|s| !s.is_empty()) else {
        return fallback.to_string();
    };
    if !text.starts_with('@') {
        return text;
    }
    if let Some(resolved) = resolve_indirect(&text) {
        return resolved;
    }
    // Fallback for entries Windows cannot resolve: the resource file's name.
    let path = text.trim_start_matches('@').split(',').next().unwrap_or("");
    Path::new(path)
        .file_stem()
        .map(|s| s.to_string_lossy().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| fallback.to_string())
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
    dirs
}

/// Whether `path` lives in the Windows folder (or another folder that ships
/// with Windows), which means the entry is a Windows system feature.
pub fn is_windows_system_path(path: &Path) -> bool {
    let text = path.to_string_lossy();
    let text = text.trim();
    if text.is_empty() {
        return false;
    }
    windows_system_dirs().iter().any(|dir| {
        let dir = dir.to_string_lossy();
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
    let mut fallback: Option<PathBuf> = None;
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
        } else if fallback.is_none()
            && !candidate.chars().any(char::is_whitespace)
            && candidate.as_bytes().get(1) == Some(&b':')
        {
            fallback = Some(path.to_path_buf());
        }
    }
    fallback
}

fn target_fields(command: &str) -> (Option<String>, bool) {
    let target = resolve_command(command);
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
                out.push(AutorunEntry {
                    name,
                    kind: kind.to_string(),
                    command,
                    location: format!("{}\\{}", hive_name, path),
                    enabled: true,
                    target,
                    windows_system,
                });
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
            let name = path
                .file_stem()
                .map(|s| s.to_string_lossy().to_string())
                .unwrap_or_else(|| file_name.clone());
            let windows_system = is_windows_system_path(&path);
            out.push(AutorunEntry {
                name,
                kind: kind.to_string(),
                command: path.to_string_lossy().to_string(),
                location: folder.to_string_lossy().to_string(),
                enabled: true,
                target: Some(path.to_string_lossy().to_string()),
                windows_system,
            });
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
        out.push(AutorunEntry {
            name: name.clone(),
            kind: "Scheduled task".to_string(),
            command,
            location: format!("\\{}", name),
            enabled,
            target: target.map(|p| p.to_string_lossy().to_string()),
            windows_system,
        });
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
        let display = display_name(value_string(&key, "DisplayName"), &name);
        let image = value_string(&key, "ImagePath").unwrap_or_default();
        if image.trim().is_empty() && !driver {
            continue;
        }
        let (target, windows_system) = target_fields(&image);
        out.push(AutorunEntry {
            name: display,
            kind: if driver { "Driver" } else { "Service" }.to_string(),
            command: image,
            location: format!(r"HKLM\SYSTEM\CurrentControlSet\Services\{}", name),
            enabled: true,
            target,
            windows_system,
        });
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
            entry.name.to_lowercase(),
            entry.command.to_lowercase(),
        ))
    });
    entries.sort_by(|a, b| {
        a.kind
            .to_lowercase()
            .cmp(&b.kind.to_lowercase())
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
                kind: "Run (HKCU)".to_string(),
                command: "OneDrive.exe /background".to_string(),
                location: "HKCU\\Run".to_string(),
                enabled: true,
                target: None,
                windows_system: false,
            },
            AutorunEntry {
                name: "Driver".to_string(),
                kind: "Service".to_string(),
                command: "system32\\driver.sys".to_string(),
                location: "HKLM\\Services\\driver".to_string(),
                enabled: true,
                target: None,
                windows_system: true,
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
}
