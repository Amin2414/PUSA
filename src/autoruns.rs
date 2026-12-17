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
                out.push(AutorunEntry {
                    name,
                    kind: kind.to_string(),
                    command,
                    location: format!("{}\\{}", hive_name, path),
                    enabled: true,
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
            out.push(AutorunEntry {
                name,
                kind: kind.to_string(),
                command: path.to_string_lossy().to_string(),
                location: folder.to_string_lossy().to_string(),
                enabled: true,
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
        out.push(AutorunEntry {
            name: name.clone(),
            kind: "Scheduled task".to_string(),
            command,
            location: format!("\\{}", name),
            enabled,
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
        out.push(AutorunEntry {
            name: display,
            kind: if driver { "Driver" } else { "Service" }.to_string(),
            command: image,
            location: format!(r"HKLM\SYSTEM\CurrentControlSet\Services\{}", name),
            enabled: true,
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
            },
            AutorunEntry {
                name: "Driver".to_string(),
                kind: "Service".to_string(),
                command: "system32\\driver.sys".to_string(),
                location: "HKLM\\Services\\driver".to_string(),
                enabled: true,
            },
        ];
        assert_eq!(filtered(&entries, "onedrive"), vec![0]);
        assert_eq!(filtered(&entries, "service"), vec![1]);
        assert_eq!(filtered(&entries, ""), vec![0, 1]);
    }
}
