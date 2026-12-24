//! Registry import and uninstall-entry handling.

use std::borrow::Cow;
use std::path::Path;

use pusa_shared::{Manifest, RegKeyData, RegRoot, RegValueData, RegValueKind};
use winreg::enums::*;
use winreg::{RegKey, RegValue, HKEY};

use crate::util;

fn hive(root: RegRoot) -> RegKey {
    RegKey::predef(match root {
        RegRoot::Hklm => HKEY_LOCAL_MACHINE,
        RegRoot::Hkcu => HKEY_CURRENT_USER,
    })
}

fn hive_from_name(name: &str) -> Option<HKEY> {
    if name.trim().eq_ignore_ascii_case("HKLM") {
        Some(HKEY_LOCAL_MACHINE)
    } else if name.trim().eq_ignore_ascii_case("HKCU") {
        Some(HKEY_CURRENT_USER)
    } else {
        None
    }
}

fn default_root(manifest: &Manifest) -> RegKey {
    RegKey::predef(if manifest.admin {
        HKEY_LOCAL_MACHINE
    } else {
        HKEY_CURRENT_USER
    })
}

fn is_uninstall_path(path: &str) -> bool {
    let low = path
        .trim()
        .trim_start_matches('\\')
        .replace('/', "\\")
        .to_lowercase();
    low.starts_with(r"software\microsoft\windows\currentversion\uninstall\")
        || low.starts_with(r"software\wow6432node\microsoft\windows\currentversion\uninstall\")
}

fn is_managed_uninstall_value(name: &str) -> bool {
    matches!(
        name.trim().to_ascii_lowercase().as_str(),
        "displayname"
            | "displayversion"
            | "publisher"
            | "installlocation"
            | "uninstallstring"
            | "quietuninstallstring"
            | "nomodify"
            | "norepair"
            | "displayicon"
            | "systemcomponent"
            | "pusauninstaller"
    )
}

/// Primary Apps & features entry for a PUSA-installed application. When the
/// capture recorded the original app's uninstall key, that key is reused so
/// the application's own updater and installer still recognise it. An explicit
/// manifest key (used by PUSA's own setup) keeps precedence.
fn target_uninstall(manifest: &Manifest) -> (RegKey, String) {
    if !manifest.uninstall_key.trim().is_empty() {
        return (
            default_root(manifest),
            format!(
                r"Software\Microsoft\Windows\CurrentVersion\Uninstall\{}",
                manifest.sanitized_uninstall_key()
            ),
        );
    }
    if let Some(identity) = &manifest.app_identity {
        let path = identity.uninstall_path.trim().trim_start_matches('\\');
        if is_uninstall_path(path) {
            if let Some(hk) = hive_from_name(&identity.hive) {
                return (RegKey::predef(hk), path.to_string());
            }
        }
    }
    (
        default_root(manifest),
        format!(
            r"Software\Microsoft\Windows\CurrentVersion\Uninstall\{}",
            manifest.sanitized_uninstall_key()
        ),
    )
}

fn app_paths_exe_name(manifest: &Manifest) -> String {
    if !manifest.exe_rel.trim().is_empty() {
        if let Some(name) = Path::new(manifest.exe_rel.trim()).file_name() {
            return name.to_string_lossy().to_string();
        }
    }
    manifest
        .app_identity
        .as_ref()
        .map(|identity| identity.app_paths_exe.trim().to_string())
        .unwrap_or_default()
}

fn target_app_paths(manifest: &Manifest, exe_name: &str) -> Option<(RegKey, String)> {
    let exe_name = exe_name.trim();
    if exe_name.is_empty() {
        return None;
    }
    if let Some(identity) = &manifest.app_identity {
        let path = identity.app_paths_path.trim().trim_start_matches('\\');
        let low = path.replace('/', "\\").to_lowercase();
        if low.starts_with(r"software\microsoft\windows\currentversion\app paths\")
            || low.starts_with(r"software\wow6432node\microsoft\windows\currentversion\app paths\")
        {
            if let Some(hk) = hive_from_name(&identity.app_paths_hive) {
                return Some((RegKey::predef(hk), path.to_string()));
            }
        }
    }
    Some((
        default_root(manifest),
        format!(
            r"Software\Microsoft\Windows\CurrentVersion\App Paths\{}",
            exe_name
        ),
    ))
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

fn set_kind(key: &RegKey, name: &str, value: &RegValueKind) -> Result<(), String> {
    let (bytes, vtype) = encode(value);
    let raw = RegValue {
        bytes: Cow::Owned(bytes),
        vtype,
    };
    key.set_raw_value(name, &raw)
        .map_err(|e| format!("Cannot write registry value {}: {}", name, e))
}

fn identity_string(values: &[RegValueData], name: &str) -> String {
    values
        .iter()
        .find(|value| value.name.eq_ignore_ascii_case(name))
        .and_then(|value| match &value.value {
            RegValueKind::Sz(text) | RegValueKind::ExpandSz(text) => Some(text.clone()),
            _ => None,
        })
        .unwrap_or_default()
}

/// Best-effort import of the captured keys. The original tool used `reg.exe
/// import`, which also skips values it cannot write, so we keep going and only
/// report the keys that could not be created.
///
/// String values that mention the captured install directory are rewritten to
/// point at `dir`, because an interactive setup may install into a new
/// application subfolder.
fn apply_keys(keys: &[RegKeyData], dir: &Path, original: &Path) -> Result<usize, String> {
    let from = original.to_string_lossy();
    let to = dir.to_string_lossy();
    let mut errors = 0usize;
    let mut written = 0usize;
    for key in keys {
        let root = hive(key.root);
        let created = root.create_subkey_with_flags(&key.path, KEY_WRITE | KEY_WOW64_64KEY);
        let Ok((sub, _)) = created else {
            errors += 1;
            continue;
        };
        for value in &key.values {
            let retargeted = retarget(&value.value, &from, &to);
            if set_kind(&sub, &value.name, &retargeted).is_err() {
                errors += 1;
            }
        }
        written += 1;
    }
    if errors > 0 && errors == keys.len() {
        return Err("The captured registry entries could not be written.".to_string());
    }
    Ok(written)
}

pub fn apply(keys: &[RegKeyData], dir: &Path, original: &Path) -> Result<(), String> {
    apply_keys(keys, dir, original).map(|_| ())
}

/// True when a captured HKCU key is an application setting safe to restore
/// over an existing installation. File associations, App Paths, Uninstall
/// entries and Explorer registrations are OS integration, not app data.
fn is_data_only_settings_path(path: &str) -> bool {
    let low = path
        .trim()
        .trim_start_matches('\\')
        .replace('/', "\\")
        .to_lowercase();
    if is_uninstall_path(&low) {
        return false;
    }
    for blocked in [
        r"software\classes",
        r"software\microsoft\windows\currentversion\app paths",
        r"software\microsoft\windows\currentversion\explorer",
    ] {
        if low == blocked || low.starts_with(&(blocked.to_string() + "\\")) {
            return false;
        }
    }
    true
}

/// Apply only captured per-user registry settings for a data-only restore.
/// Machine-wide keys, OS integration and Uninstall entries are skipped so an
/// existing official installation keeps its identity and integration intact.
pub fn apply_per_user(keys: &[RegKeyData], dir: &Path, original: &Path) -> Result<usize, String> {
    let selected: Vec<RegKeyData> = keys
        .iter()
        .filter(|key| key.root == RegRoot::Hkcu && is_data_only_settings_path(&key.path))
        .cloned()
        .collect();
    apply_keys(&selected, dir, original)
}

pub fn write_uninstall_entry(manifest: &Manifest, dir: &Path) -> Result<(), String> {
    let original_dir = manifest.default_install_dir();
    let original_text = original_dir.to_string_lossy();
    let dir_text = dir.to_string_lossy();
    let (root, uninstall_path) = target_uninstall(manifest);
    let (key, _) = root
        .create_subkey(&uninstall_path)
        .map_err(|e| format!("Cannot write uninstall entry: {}", e))?;

    // Merge compatible metadata captured from the app's original Uninstall
    // entry (help/update URLs and similar). Existing values in an official key
    // are kept; PUSA-managed values are written below.
    if let Some(identity) = &manifest.app_identity {
        for value in &identity.uninstall_values {
            if value.name.trim().is_empty() || is_managed_uninstall_value(&value.name) {
                continue;
            }
            if key.get_raw_value(&value.name).is_ok() {
                continue;
            }
            let retargeted = retarget(&value.value, &original_text, &dir_text);
            let _ = set_kind(&key, &value.name, &retargeted);
        }
    }

    let version = if !manifest.version.trim().is_empty() {
        manifest.version.trim().to_string()
    } else if let Some(identity) = &manifest.app_identity {
        let captured = identity_string(&identity.uninstall_values, "DisplayVersion");
        if captured.trim().is_empty() {
            "1.0.0.0".to_string()
        } else {
            captured
        }
    } else {
        "1.0.0.0".to_string()
    };
    let publisher = if !manifest.publisher.trim().is_empty() {
        manifest.publisher.clone()
    } else if let Some(identity) = &manifest.app_identity {
        let captured = identity_string(&identity.uninstall_values, "Publisher");
        if captured.trim().is_empty() {
            manifest.app_name.clone()
        } else {
            captured
        }
    } else {
        manifest.publisher.clone()
    };
    let display_name = if manifest.store.is_some() {
        format!("{} (PUSA)", manifest.app_name)
    } else if !manifest.app_name.trim().is_empty() {
        manifest.app_name.clone()
    } else if let Some(identity) = &manifest.app_identity {
        identity_string(&identity.uninstall_values, "DisplayName")
    } else {
        manifest.app_name.clone()
    };

    let uninstaller = dir.join("Uninstall.exe").to_string_lossy().to_string();
    let _ = key.set_value("DisplayName", &display_name);
    let _ = key.set_value("DisplayVersion", &version);
    let _ = key.set_value("Publisher", &publisher);
    let _ = key.set_value("InstallLocation", &dir.to_string_lossy().to_string());
    let _ = key.set_value("UninstallString", &format!("\"{}\"", uninstaller));
    let _ = key.set_value("QuietUninstallString", &format!("\"{}\" /S", uninstaller));
    let _ = key.set_value("NoModify", &1u32);
    let _ = key.set_value("NoRepair", &1u32);
    // Lets PUSA maintenance recognise entries that live under an original app
    // key instead of a `PUSA ...` name.
    let _ = key.set_value("PUSAUninstaller", &1u32);
    if let Some(icon) = manifest.display_icon_path(dir) {
        let _ = key.set_value("DisplayIcon", &icon.to_string_lossy().to_string());
    }

    let exe_name = app_paths_exe_name(manifest);
    if let Some((ap_root, app_path)) = target_app_paths(manifest, &exe_name) {
        if let Ok((ap, _)) = ap_root.create_subkey(&app_path) {
            if let Some(identity) = &manifest.app_identity {
                for value in &identity.app_paths_values {
                    if value.name.trim().is_empty()
                        || value.name.eq_ignore_ascii_case("Path")
                        || is_managed_uninstall_value(&value.name)
                    {
                        continue;
                    }
                    if ap.get_raw_value(&value.name).is_ok() {
                        continue;
                    }
                    let retargeted = retarget(&value.value, &original_text, &dir_text);
                    let _ = set_kind(&ap, &value.name, &retargeted);
                }
            }
            let exe = if !manifest.exe_rel.trim().is_empty() {
                dir.join(manifest.exe_rel.trim().replace('/', "\\"))
            } else {
                dir.join(&exe_name)
            };
            let _ = ap.set_value("", &exe.to_string_lossy().to_string());
            let _ = ap.set_value("Path", &dir.to_string_lossy().to_string());
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::{is_data_only_settings_path, retarget};
    use pusa_shared::RegValueKind;

    #[test]
    fn data_only_registry_keeps_settings_and_skips_os_integration() {
        assert!(is_data_only_settings_path(r"Software\Vendor\App\Settings"));
        assert!(is_data_only_settings_path(r"Software\MyApp"));
        assert!(!is_data_only_settings_path(
            r"Software\Microsoft\Windows\CurrentVersion\Uninstall\App"
        ));
        assert!(!is_data_only_settings_path(
            r"Software\WOW6432Node\Microsoft\Windows\CurrentVersion\Uninstall\App"
        ));
        assert!(!is_data_only_settings_path(
            r"Software\Classes\MyApp.Document"
        ));
        assert!(!is_data_only_settings_path(
            r"Software\Microsoft\Windows\CurrentVersion\App Paths\app.exe"
        ));
        assert!(!is_data_only_settings_path(
            r"Software\Microsoft\Windows\CurrentVersion\Explorer\FileExts"
        ));
    }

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
    let (root, uninstall_path) = target_uninstall(manifest);
    let _ = root.delete_subkey_all(&uninstall_path);
    let exe_name = app_paths_exe_name(manifest);
    if let Some((ap_root, app_path)) = target_app_paths(manifest, &exe_name) {
        let _ = ap_root.delete_subkey_all(&app_path);
    }
}
