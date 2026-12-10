//! Environment variable capture restore/remove.

use std::path::Path;

use pusa_shared::EnvData;
use winreg::enums::*;
use winreg::{RegKey, RegValue};

use std::borrow::Cow;

use crate::util;

use windows::Win32::Foundation::{LPARAM, WPARAM};
use windows::Win32::UI::WindowsAndMessaging::{
    SendMessageTimeoutW, HWND_BROADCAST, SMTO_ABORTIFHUNG, WM_SETTINGCHANGE,
};

fn env_root(scope: &str) -> Option<(RegKey, &'static str)> {
    if scope.eq_ignore_ascii_case("user") {
        Some((RegKey::predef(HKEY_CURRENT_USER), "Environment"))
    } else {
        Some((
            RegKey::predef(HKEY_LOCAL_MACHINE),
            r"SYSTEM\CurrentControlSet\Control\Session Manager\Environment",
        ))
    }
}

fn broadcast() {
    let mut text: Vec<u16> = "Environment\0".encode_utf16().collect();
    unsafe {
        SendMessageTimeoutW(
            HWND_BROADCAST,
            WM_SETTINGCHANGE,
            WPARAM(0),
            LPARAM(text.as_mut_ptr() as isize),
            SMTO_ABORTIFHUNG,
            1000,
            None,
        );
    }
}

fn set_expand_string(key: &RegKey, name: &str, value: &str) {
    let mut bytes = Vec::with_capacity(value.len() * 2 + 2);
    for u in value.encode_utf16() {
        bytes.extend_from_slice(&u.to_le_bytes());
    }
    bytes.extend_from_slice(&0u16.to_le_bytes());
    let raw = RegValue {
        bytes: Cow::Owned(bytes),
        vtype: REG_EXPAND_SZ,
    };
    let _ = key.set_raw_value(name, &raw);
}

pub fn apply(entries: &[EnvData], dir: &Path) {
    let dir_text = dir.to_string_lossy().to_string();
    for entry in entries {
        let Some((root, path)) = env_root(&entry.scope) else {
            continue;
        };
        let Ok((key, _)) = root.create_subkey_with_flags(path, KEY_READ | KEY_WRITE) else {
            continue;
        };
        if entry.kind == "path" {
            let current = key.get_value::<String, _>("Path").unwrap_or_default();
            let mut parts: Vec<String> = current
                .split(';')
                .filter(|p| !p.trim().is_empty())
                .map(str::to_string)
                .collect();
            for rel in entry.entries.clone().unwrap_or_default() {
                let full = if rel.is_empty() || rel == "." {
                    dir_text.clone()
                } else {
                    dir.join(rel.replace('/', "\\"))
                        .to_string_lossy()
                        .to_string()
                };
                if !parts.iter().any(|p| p.eq_ignore_ascii_case(&full)) {
                    parts.push(full);
                }
            }
            set_expand_string(&key, "Path", &parts.join(";"));
        } else if let Some(value) = &entry.value {
            let value = if let Some(original) = &entry.original {
                util::replace_path_ci(value, original, &dir_text)
            } else {
                value.clone()
            };
            let _ = key.set_value(&entry.name, &value);
        }
    }
    broadcast();
}

pub fn remove(entries: &[EnvData], dir: &Path) {
    let dir_text = dir.to_string_lossy().to_string();
    for entry in entries {
        let Some((root, path)) = env_root(&entry.scope) else {
            continue;
        };
        let Ok((key, _)) = root.create_subkey_with_flags(path, KEY_READ | KEY_WRITE) else {
            continue;
        };
        if entry.kind == "path" {
            let current = key.get_value::<String, _>("Path").unwrap_or_default();
            let remove: Vec<String> = entry
                .entries
                .clone()
                .unwrap_or_default()
                .into_iter()
                .map(|rel| {
                    if rel.is_empty() || rel == "." {
                        dir_text.clone()
                    } else {
                        dir.join(rel.replace('/', "\\"))
                            .to_string_lossy()
                            .to_string()
                    }
                })
                .collect();
            let parts: Vec<String> = current
                .split(';')
                .filter(|p| !p.trim().is_empty())
                .filter(|p| !remove.iter().any(|r| p.eq_ignore_ascii_case(r)))
                .map(str::to_string)
                .collect();
            set_expand_string(&key, "Path", &parts.join(";"));
        } else {
            let _ = key.delete_value(&entry.name);
        }
    }
    broadcast();
}
