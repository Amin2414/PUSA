//! Detect existing classic installations before a setup changes any files.
//!
//! Windows' Uninstall entries and App Paths registrations are inspected so a
//! second copy is not silently installed into a different folder and a newer
//! official installation is not downgraded without an explicit override.

use std::cmp::Ordering;
use std::path::{Path, PathBuf};

use pusa_shared::{Manifest, RegValueKind};
use winreg::enums::*;
use winreg::{RegKey, HKEY};

use crate::util;

#[derive(Clone, Debug)]
pub struct ExistingInstall {
    pub display_name: String,
    pub version: String,
    pub install_dir: Option<PathBuf>,
}

const UNINSTALL_ROOTS: [(&str, HKEY, &str); 3] = [
    (
        "HKLM",
        HKEY_LOCAL_MACHINE,
        r"Software\Microsoft\Windows\CurrentVersion\Uninstall",
    ),
    (
        "HKLM",
        HKEY_LOCAL_MACHINE,
        r"Software\WOW6432Node\Microsoft\Windows\CurrentVersion\Uninstall",
    ),
    (
        "HKCU",
        HKEY_CURRENT_USER,
        r"Software\Microsoft\Windows\CurrentVersion\Uninstall",
    ),
];

fn decode_utf16(bytes: &[u8]) -> String {
    let units: Vec<u16> = bytes
        .chunks_exact(2)
        .map(|pair| u16::from_le_bytes([pair[0], pair[1]]))
        .take_while(|unit| *unit != 0)
        .collect();
    String::from_utf16_lossy(&units)
}

fn reg_string(key: &RegKey, name: &str) -> String {
    let Ok(value) = key.get_raw_value(name) else {
        return String::new();
    };
    match value.vtype {
        REG_SZ | REG_EXPAND_SZ => decode_utf16(&value.bytes),
        REG_MULTI_SZ => decode_utf16(&value.bytes),
        _ => String::new(),
    }
}

fn reg_dword(key: &RegKey, name: &str) -> Option<u32> {
    key.get_value::<u32, _>(name).ok()
}

fn clean_folder_text(text: &str) -> String {
    text.trim()
        .trim_matches('"')
        .trim_end_matches(['\\', '/'])
        .to_string()
}

fn folder_from_uninstall_string(command: &str) -> Option<PathBuf> {
    let text = command.trim();
    if text.is_empty() {
        return None;
    }
    let executable = if let Some(rest) = text.strip_prefix('"') {
        rest.split('"').next()?
    } else {
        text.split_whitespace().next()?
    };
    let path = Path::new(executable);
    let name = path.file_name()?.to_string_lossy().to_lowercase();
    if name.contains("uninstall") || name.starts_with("unins") {
        let parent = path.parent()?;
        if !parent.as_os_str().is_empty() {
            return Some(parent.to_path_buf());
        }
    }
    None
}

fn folder_from_display_icon(icon: &str) -> Option<PathBuf> {
    let text = icon.trim();
    if text.is_empty() {
        return None;
    }
    let path_text = if let Some(rest) = text.strip_prefix('"') {
        rest.split('"').next().unwrap_or("")
    } else {
        text.split(',').next().unwrap_or("").trim()
    };
    let path = Path::new(path_text);
    let parent = path.parent()?;
    if parent.as_os_str().is_empty() || path.is_dir() {
        return None;
    }
    Some(parent.to_path_buf())
}

/// Reduced application name used for matching display names that include a
/// version number, architecture or edition suffix. Hyphens stay inside tokens
/// so `7-Zip 26.03` becomes `7zip` instead of dropping the `7` as a version.
fn base_name_key(text: &str) -> String {
    let lower = text.to_lowercase();
    let mut parts = Vec::new();
    for raw in lower.split(|c: char| !(c.is_alphanumeric() || c == '-')) {
        let token = raw.trim_matches('-');
        if token.is_empty() {
            continue;
        }
        let version_like = token
            .chars()
            .all(|c| c.is_ascii_digit() || c == '.' || c == '-')
            || (token.starts_with('v')
                && token.len() > 1
                && token[1..]
                    .chars()
                    .all(|c| c.is_ascii_digit() || c == '.' || c == '-'));
        if version_like {
            continue;
        }
        if matches!(
            token,
            "x64" | "x86" | "x32" | "32bit" | "64bit" | "bit" | "edition" | "version"
        ) {
            continue;
        }
        let cleaned: String = token.chars().filter(|c| c.is_alphanumeric()).collect();
        if !cleaned.is_empty() {
            parts.push(cleaned);
        }
    }
    parts.join("")
}

fn names_similar(left: &str, right: &str) -> bool {
    let a = base_name_key(left);
    let b = base_name_key(right);
    if a.is_empty() || b.is_empty() {
        return false;
    }
    if a == b {
        return true;
    }
    // Vendor/short names such as `Pusa` must not swallow every longer product
    // that starts with them. Allow containment only once both names are long
    // enough to be distinctive (e.g. `telegram` / `telegramdesktop`).
    let shorter = a.len().min(b.len());
    shorter >= 6 && (a.contains(&b) || b.contains(&a))
}

fn identity_value(manifest: &Manifest, name: &str) -> String {
    manifest
        .app_identity
        .as_ref()
        .and_then(|identity| {
            identity
                .uninstall_values
                .iter()
                .find(|value| value.name.eq_ignore_ascii_case(name))
                .and_then(|value| match &value.value {
                    RegValueKind::Sz(text) | RegValueKind::ExpandSz(text) => Some(text.clone()),
                    _ => None,
                })
        })
        .unwrap_or_default()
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

fn find_in_app_paths(manifest: &Manifest) -> Option<ExistingInstall> {
    let exe_name = app_paths_exe_name(manifest);
    if exe_name.is_empty() {
        return None;
    }
    let target_norm = util::normalised_path(&manifest.default_install_dir());
    let identity_location = identity_value(manifest, "InstallLocation");
    let identity_location_norm = if identity_location.trim().is_empty() {
        String::new()
    } else {
        util::normalised_path(Path::new(identity_location.trim().trim_matches('"')))
    };
    let identity_exe = manifest
        .app_identity
        .as_ref()
        .map(|identity| identity.app_paths_exe.trim().to_string())
        .unwrap_or_default();

    let mut candidates: Vec<(HKEY, String)> = Vec::new();
    if let Some(identity) = &manifest.app_identity {
        let path = identity.app_paths_path.trim().trim_start_matches('\\');
        if !path.is_empty() {
            if identity.app_paths_hive.eq_ignore_ascii_case("HKLM") {
                candidates.push((HKEY_LOCAL_MACHINE, path.to_string()));
            } else if identity.app_paths_hive.eq_ignore_ascii_case("HKCU") {
                candidates.push((HKEY_CURRENT_USER, path.to_string()));
            }
        }
    }
    for (hk, base) in [
        (
            HKEY_LOCAL_MACHINE,
            r"Software\Microsoft\Windows\CurrentVersion\App Paths",
        ),
        (
            HKEY_LOCAL_MACHINE,
            r"Software\WOW6432Node\Microsoft\Windows\CurrentVersion\App Paths",
        ),
        (
            HKEY_CURRENT_USER,
            r"Software\Microsoft\Windows\CurrentVersion\App Paths",
        ),
    ] {
        let path = format!(r"{}\{}", base, exe_name);
        if !candidates.iter().any(|(existing_hk, existing_path)| {
            *existing_hk == hk && existing_path.eq_ignore_ascii_case(&path)
        }) {
            candidates.push((hk, path));
        }
    }

    for (hk, path) in candidates {
        let Ok(key) = RegKey::predef(hk).open_subkey_with_flags(&path, KEY_READ | KEY_WOW64_64KEY)
        else {
            continue;
        };
        let default_exe = reg_string(&key, "").trim().trim_matches('"').to_string();
        let path_value = reg_string(&key, "Path")
            .trim()
            .trim_matches('"')
            .to_string();
        let mut folder = if !default_exe.is_empty() {
            Path::new(&default_exe)
                .parent()
                .filter(|parent| !parent.as_os_str().is_empty())
                .map(Path::to_path_buf)
        } else {
            None
        };
        if folder
            .as_ref()
            .map_or(true, |candidate| !candidate.is_dir())
            && !path_value.is_empty()
        {
            let candidate = PathBuf::from(&path_value);
            if candidate.is_dir() {
                folder = Some(candidate);
            }
        }
        let Some(folder) = folder else {
            continue;
        };
        if !folder.is_dir() {
            continue;
        }
        let exe_exists = (!default_exe.is_empty() && Path::new(&default_exe).is_file())
            || folder.join(&exe_name).is_file();
        if !exe_exists {
            continue;
        }
        let folder_norm = util::normalised_path(&folder);
        let folder_name = folder
            .file_name()
            .map(|name| name.to_string_lossy().to_string())
            .unwrap_or_default();
        let matches_target = !target_norm.is_empty() && folder_norm == target_norm;
        let matches_identity =
            !identity_location_norm.is_empty() && folder_norm == identity_location_norm;
        let matches_name = names_similar(&folder_name, &manifest.app_name)
            || names_similar(&exe_name, &manifest.app_name)
            || (!identity_exe.is_empty() && exe_name.eq_ignore_ascii_case(&identity_exe));
        if matches_target || matches_identity || matches_name {
            return Some(ExistingInstall {
                display_name: manifest.app_name.clone(),
                version: String::new(),
                install_dir: Some(folder),
            });
        }
    }
    None
}

/// Locate an existing installation of the application described by `manifest`.
pub fn find_existing_install(manifest: &Manifest) -> Option<ExistingInstall> {
    if manifest.store.is_some() || manifest.msi.is_some() {
        return None;
    }
    let target_norm = util::normalised_path(&manifest.default_install_dir());
    let identity_display = identity_value(manifest, "DisplayName");
    let identity_publisher = identity_value(manifest, "Publisher");
    let identity_location = identity_value(manifest, "InstallLocation");
    let identity_location_norm = if identity_location.trim().is_empty() {
        String::new()
    } else {
        util::normalised_path(Path::new(identity_location.trim().trim_matches('"')))
    };

    let mut best: Option<(i32, ExistingInstall)> = None;
    for (hive, hk, base) in UNINSTALL_ROOTS {
        let Ok(root) = RegKey::predef(hk).open_subkey_with_flags(base, KEY_READ | KEY_WOW64_64KEY)
        else {
            continue;
        };
        for key_name in root.enum_keys().flatten() {
            let Ok(key) = root.open_subkey_with_flags(&key_name, KEY_READ | KEY_WOW64_64KEY) else {
                continue;
            };
            if reg_dword(&key, "SystemComponent") == Some(1) {
                continue;
            }
            let display = reg_string(&key, "DisplayName").trim().to_string();
            if display.is_empty() {
                continue;
            }
            let key_path = format!(r"{}\{}", base, key_name);
            let identity_path_match = manifest.app_identity.as_ref().map_or(false, |identity| {
                identity.hive.eq_ignore_ascii_case(hive)
                    && identity
                        .uninstall_path
                        .trim()
                        .trim_start_matches('\\')
                        .eq_ignore_ascii_case(&key_path)
            });

            let display_matches = display.eq_ignore_ascii_case(manifest.app_name.trim())
                || names_similar(&display, &manifest.app_name)
                || (!identity_display.trim().is_empty()
                    && (display.eq_ignore_ascii_case(identity_display.trim())
                        || names_similar(&display, &identity_display)));

            let install_location = reg_string(&key, "InstallLocation");
            let publisher = reg_string(&key, "Publisher");
            let location_norm = if install_location.trim().is_empty() {
                String::new()
            } else {
                util::normalised_path(Path::new(&clean_folder_text(&install_location)))
            };
            let location_matches = !location_norm.is_empty() && location_norm == target_norm;
            let identity_location_matches =
                !location_norm.is_empty() && location_norm == identity_location_norm;
            let publisher_matches = !identity_publisher.trim().is_empty()
                && !publisher.trim().is_empty()
                && publisher
                    .trim()
                    .eq_ignore_ascii_case(identity_publisher.trim());
            let matches = identity_path_match
                || display_matches
                || ((location_matches || identity_location_matches) && publisher_matches);
            if !matches {
                continue;
            }

            let mut install_dir = if !install_location.trim().is_empty() {
                Some(PathBuf::from(clean_folder_text(&install_location)))
            } else {
                None
            };
            if install_dir.is_none() {
                let uninstall_string = reg_string(&key, "UninstallString");
                install_dir = folder_from_uninstall_string(&uninstall_string);
            }
            if install_dir.is_none() {
                let display_icon = reg_string(&key, "DisplayIcon");
                install_dir = folder_from_display_icon(&display_icon);
            }

            let mut score = 0i32;
            if identity_path_match {
                score += 200;
            }
            if display.eq_ignore_ascii_case(manifest.app_name.trim())
                || (!identity_display.trim().is_empty()
                    && display.eq_ignore_ascii_case(identity_display.trim()))
            {
                score += 100;
            } else if display_matches {
                score += 70;
            }
            if location_matches {
                score += 20;
            }
            if identity_location_matches {
                score += 15;
            }
            if publisher_matches {
                score += 5;
            }
            if let Some(dir) = &install_dir {
                if dir.is_dir() {
                    score += 5;
                }
            }
            let is_pusa = key_name.to_lowercase().starts_with("pusa ")
                || reg_dword(&key, "PUSAUninstaller") == Some(1);
            if is_pusa {
                score += 1;
            }
            let existing = ExistingInstall {
                display_name: display,
                version: reg_string(&key, "DisplayVersion").trim().to_string(),
                install_dir,
            };
            if best
                .as_ref()
                .map_or(true, |(best_score, _)| score > *best_score)
            {
                best = Some((score, existing));
            }
        }
    }
    if let Some((_, existing)) = best {
        return Some(existing);
    }
    find_in_app_paths(manifest)
}

fn version_parts(text: &str) -> Option<Vec<u64>> {
    let bytes = text.as_bytes();
    let mut index = 0usize;
    while index < bytes.len() {
        if !bytes[index].is_ascii_digit() {
            index += 1;
            continue;
        }
        let start = index;
        while index < bytes.len() && (bytes[index].is_ascii_digit() || bytes[index] == b'.') {
            index += 1;
        }
        let token = text[start..index].trim_matches('.');
        let parts: Option<Vec<u64>> = token
            .split('.')
            .filter(|part| !part.is_empty())
            .map(|part| part.parse::<u64>().ok())
            .collect();
        if let Some(parts) = parts {
            if !parts.is_empty() {
                return Some(parts);
            }
        }
    }
    None
}

/// Compare numeric version components. Returns `None` when either value has no
/// numeric version part, so unparseable versions are not treated as downgrades.
pub fn compare_versions(captured: &str, installed: &str) -> Option<Ordering> {
    let a = version_parts(captured)?;
    let b = version_parts(installed)?;
    let len = a.len().max(b.len());
    for index in 0..len {
        let left = a.get(index).copied().unwrap_or(0);
        let right = b.get(index).copied().unwrap_or(0);
        match left.cmp(&right) {
            Ordering::Equal => continue,
            other => return Some(other),
        }
    }
    Some(Ordering::Equal)
}

#[cfg(test)]
mod tests {
    use super::{base_name_key, compare_versions, find_existing_install, names_similar};
    use pusa_shared::Manifest;
    use std::cmp::Ordering;
    use std::fs;
    use winreg::enums::HKEY_CURRENT_USER;
    use winreg::RegKey;

    #[test]
    fn finds_existing_install_through_app_paths_registration() {
        let pid = std::process::id();
        let root = std::env::temp_dir().join(format!("pusa_existing_app_paths_{pid}"));
        let _ = fs::remove_dir_all(&root);
        let existing = root.join("AppFolder");
        fs::create_dir_all(&existing).unwrap();
        let exe_name = format!("PusaExistingAppPaths{pid}.exe");
        fs::write(existing.join(&exe_name), b"MZ").unwrap();
        let app_paths = format!(
            r"Software\Microsoft\Windows\CurrentVersion\App Paths\{}",
            exe_name
        );
        let hkcu = RegKey::predef(HKEY_CURRENT_USER);
        let (key, _) = hkcu.create_subkey(&app_paths).unwrap();
        key.set_value("", &existing.join(&exe_name).to_string_lossy().to_string())
            .unwrap();
        key.set_value("Path", &existing.to_string_lossy().to_string())
            .unwrap();
        drop(key);

        let manifest = Manifest {
            app_name: format!("Pusa Existing AppPaths {pid}"),
            exe_rel: exe_name.clone(),
            ..Default::default()
        };
        let found = find_existing_install(&manifest).expect("App Paths install not found");
        assert_eq!(
            found
                .install_dir
                .as_deref()
                .and_then(|p| p.canonicalize().ok()),
            Some(existing.canonicalize().unwrap())
        );

        let _ = hkcu.delete_subkey_all(&app_paths);
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn version_comparison_handles_padding_and_prefixes() {
        assert_eq!(
            compare_versions("1.2.3.4", "1.2.3.4"),
            Some(Ordering::Equal)
        );
        assert_eq!(compare_versions("1.2.3", "1.2.3.0"), Some(Ordering::Equal));
        assert_eq!(compare_versions("1.0.0.0", "2.0.0.0"), Some(Ordering::Less));
        assert_eq!(compare_versions("v2.1.0", "1.9.9"), Some(Ordering::Greater));
        assert_eq!(compare_versions("", "1.0"), None);
    }

    #[test]
    fn app_names_match_across_version_suffixes() {
        assert_eq!(base_name_key("FileZilla 3.71.1"), "filezilla");
        assert_eq!(base_name_key("7-Zip 26.03 (x64 edition)"), "7zip");
        assert!(names_similar("FileZilla 3.71.1", "FileZilla 3.72.0"));
        assert!(names_similar("7-Zip 26.03", "7-Zip 25.01"));
        assert!(names_similar("Telegram Desktop", "Telegram"));
        assert!(!names_similar("Pusa Smoke Test", "Pusa Tiny Icon Test"));
        assert!(!names_similar("PUSA", "Pusa Something Longer"));
    }
}
