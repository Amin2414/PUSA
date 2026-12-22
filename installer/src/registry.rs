//! Registry import and uninstall-entry handling.

use std::borrow::Cow;
use std::path::Path;

use pusa_shared::{Manifest, RegKeyData, RegRoot, RegValueKind};
use winreg::enums::*;
use winreg::{RegKey, RegValue};

use crate::util;

fn hive(root: RegRoot) -> RegKey {
    RegKey::predef(match root {
        RegRoot::Hklm => HKEY_LOCAL_MACHINE,
        RegRoot::Hkcu => HKEY_CURRENT_USER,
    })
}

/// Rewrite captured absolute paths when the setup installs somewhere other
/// than the folder the app was captured from.
fn retarget(value: &RegValueKind, from: &str, to: &str) -> RegValueKind {
    if from.eq_ignore_ascii_case(to) {
        return value.clone();
    }
    match value {
        RegValueKind::Sz(s) => RegValueKind::Sz(util::replace_path_ci(s, from, to)),
        RegValueKind::ExpandSz(s) => RegValueKind::ExpandSz(util::replace_path_ci(s, from, to)),
        RegValueKind::MultiSz(items) => RegValueKind::MultiSz(
            items
                .iter()
                .map(|item| util::replace_path_ci(item, from, to))
                .collect(),
        ),
        other => other.clone(),
    }
}

fn encode(value: &RegValueKind) -> (Vec<u8>, RegType) {
    match value {
        RegValueKind::Sz(s) => (utf16z(s), REG_SZ),
        RegValueKind::ExpandSz(s) => (utf16z(s), REG_EXPAND_SZ),
        RegValueKind::MultiSz(items) => {
            let mut bytes = Vec::new();
            for item in items {
                for u in item.encode_utf16() {
                    bytes.extend_from_slice(&u.to_le_bytes());
                }
                bytes.extend_from_slice(&0u16.to_le_bytes());
            }
            bytes.extend_from_slice(&0u16.to_le_bytes());
            (bytes, REG_MULTI_SZ)
        }
        RegValueKind::Dword(v) => (v.to_le_bytes().to_vec(), REG_DWORD),
        RegValueKind::Qword(v) => (v.to_le_bytes().to_vec(), REG_QWORD),
        RegValueKind::Binary(bytes) => (bytes.clone(), REG_BINARY),
    }
}

fn utf16z(text: &str) -> Vec<u8> {
    let mut bytes = Vec::with_capacity(text.len() * 2 + 2);
    for u in text.encode_utf16() {
        bytes.extend_from_slice(&u.to_le_bytes());
    }
    bytes.extend_from_slice(&0u16.to_le_bytes());
    bytes
}

/// Best-effort import of the captured keys. The original tool used `reg.exe
/// import`, which also skips values it cannot write, so we keep going and only
/// report the keys that could not be created.
///
/// String values that mention the captured install directory are rewritten to
/// point at `dir`, because an interactive setup may install into a new
/// application subfolder.
pub fn apply(keys: &[RegKeyData], dir: &Path, original: &Path) -> Result<(), String> {
    let from = original.to_string_lossy();
    let to = dir.to_string_lossy();
    let mut errors = 0usize;
    for key in keys {
        let root = hive(key.root);
        let created = root.create_subkey_with_flags(&key.path, KEY_WRITE | KEY_WOW64_64KEY);
        let Ok((sub, _)) = created else {
            errors += 1;
            continue;
        };
        for value in &key.values {
            let retargeted = retarget(&value.value, &from, &to);
            let (bytes, vtype) = encode(&retargeted);
            let raw = RegValue {
                bytes: Cow::Owned(bytes),
                vtype,
            };
            if sub.set_raw_value(&value.name, &raw).is_err() {
                errors += 1;
            }
        }
    }
    if errors > 0 && errors == keys.len() {
        return Err("The captured registry entries could not be written.".to_string());
    }
    Ok(())
}

pub fn write_uninstall_entry(manifest: &Manifest, dir: &Path) -> Result<(), String> {
    let root = if manifest.admin {
        RegKey::predef(HKEY_LOCAL_MACHINE)
    } else {
        RegKey::predef(HKEY_CURRENT_USER)
    };
    let uninstall_path = format!(
        r"Software\Microsoft\Windows\CurrentVersion\Uninstall\{}",
        manifest.sanitized_uninstall_key()
    );
    let (key, _) = root
        .create_subkey(&uninstall_path)
        .map_err(|e| format!("Cannot write uninstall entry: {}", e))?;
    let version = if manifest.version.trim().is_empty() {
        "1.0.0.0"
    } else {
        &manifest.version
    };
    let uninstaller = dir.join("Uninstall.exe").to_string_lossy().to_string();
    let display_name = if manifest.store.is_some() {
        format!("{} (PUSA)", manifest.app_name)
    } else {
        manifest.app_name.clone()
    };
    let _ = key.set_value("DisplayName", &display_name);
    let _ = key.set_value("DisplayVersion", &version);
    let _ = key.set_value("Publisher", &manifest.publisher);
    let _ = key.set_value("InstallLocation", &dir.to_string_lossy().to_string());
    let _ = key.set_value("UninstallString", &format!("\"{}\"", uninstaller));
    let _ = key.set_value("QuietUninstallString", &format!("\"{}\" /S", uninstaller));
    let _ = key.set_value("NoModify", &1u32);
    let _ = key.set_value("NoRepair", &1u32);
    if let Some(icon) = manifest.display_icon_path(dir) {
        let _ = key.set_value("DisplayIcon", &icon.to_string_lossy().to_string());
    }

    if !manifest.exe_rel.is_empty() {
        let exe = dir.join(&manifest.exe_rel);
        let exe_name = exe
            .file_name()
            .map(|s| s.to_string_lossy().to_string())
            .unwrap_or_default();
        if !exe_name.is_empty() {
            let app_path = format!(
                r"Software\Microsoft\Windows\CurrentVersion\App Paths\{}",
                exe_name
            );
            if let Ok((ap, _)) = root.create_subkey(&app_path) {
                let _ = ap.set_value("", &exe.to_string_lossy().to_string());
                let _ = ap.set_value("Path", &dir.to_string_lossy().to_string());
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::retarget;
    use pusa_shared::RegValueKind;

    #[test]
    fn captured_paths_follow_the_install_folder() {
        let value = RegValueKind::Sz(r"C:\Program Files\Old App\app.exe".to_string());
        let retargeted = retarget(&value, r"C:\Program Files\Old App", r"D:\Apps\New App");
        match retargeted {
            RegValueKind::Sz(s) => assert_eq!(s, r"D:\Apps\New App\app.exe"),
            other => panic!("expected Sz, got {:?}", other),
        }
    }

    #[test]
    fn non_path_values_are_kept() {
        let value = RegValueKind::Dword(7);
        match retarget(&value, r"C:\Old", r"C:\New") {
            RegValueKind::Dword(v) => assert_eq!(v, 7),
            other => panic!("expected Dword, got {:?}", other),
        }
    }
}

/// Remove per-user registry keys restored by a Store setup. Machine-wide keys
/// and keys not recorded in the manifest are left untouched.
pub fn remove_captured_keys(keys: &[RegKeyData]) {
    for key in keys {
        if key.root != RegRoot::Hkcu {
            continue;
        }
        let _ = RegKey::predef(HKEY_CURRENT_USER).delete_subkey_all(&key.path);
    }
}

pub fn remove_uninstall_entry(manifest: &Manifest) {
    let root = if manifest.admin {
        RegKey::predef(HKEY_LOCAL_MACHINE)
    } else {
        RegKey::predef(HKEY_CURRENT_USER)
    };
    let uninstall_path = format!(
        r"Software\Microsoft\Windows\CurrentVersion\Uninstall\{}",
        manifest.sanitized_uninstall_key()
    );
    let _ = root.delete_subkey_all(&uninstall_path);
    if !manifest.exe_rel.is_empty() {
        if let Some(name) = Path::new(&manifest.exe_rel).file_name() {
            let app_path = format!(
                r"Software\Microsoft\Windows\CurrentVersion\App Paths\{}",
                name.to_string_lossy()
            );
            let _ = root.delete_subkey_all(&app_path);
        }
    }
}
