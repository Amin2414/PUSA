//! Desktop and Start-Menu shortcut creation via IShellLink.

use std::fs;
use std::path::{Path, PathBuf};

use pusa_shared::{Manifest, ShortcutData};
use windows::core::{Interface, HSTRING};
use windows::Win32::System::Com::{CoCreateInstance, IPersistFile, CLSCTX_INPROC_SERVER};
use windows::Win32::UI::Shell::{IShellLinkW, ShellLink};

pub(crate) fn sanitize(name: &str) -> String {
    let cleaned: String = name
        .chars()
        .filter(|c| !matches!(c, '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*'))
        .collect();
    let cleaned = cleaned.trim().trim_matches('.').trim().to_string();
    if cleaned.is_empty() {
        "Application".to_string()
    } else {
        cleaned
    }
}

fn desktop(admin: bool) -> PathBuf {
    if admin {
        std::env::var("PUBLIC")
            .map(|p| PathBuf::from(p).join("Desktop"))
            .unwrap_or_else(|_| PathBuf::from(r"C:\Users\Public\Desktop"))
    } else {
        std::env::var("USERPROFILE")
            .map(|p| PathBuf::from(p).join("Desktop"))
            .unwrap_or_else(|_| PathBuf::from(r"C:\Users\Public\Desktop"))
    }
}

fn start_menu(manifest: &Manifest, admin: bool) -> PathBuf {
    let base = if admin {
        std::env::var("ProgramData")
            .map(PathBuf::from)
            .unwrap_or_else(|_| PathBuf::from(r"C:\ProgramData"))
    } else {
        std::env::var("APPDATA")
            .map(PathBuf::from)
            .unwrap_or_else(|_| PathBuf::from(r"C:\ProgramData"))
    };
    base.join(r"Microsoft\Windows\Start Menu\Programs")
        .join(sanitize(&manifest.app_name))
}

fn target(manifest: &Manifest, dir: &Path, shortcut: &ShortcutData) -> PathBuf {
    let rel = if !shortcut.target_rel.trim().is_empty() {
        shortcut.target_rel.trim()
    } else {
        manifest.exe_rel.trim()
    };
    if rel.is_empty() {
        dir.to_path_buf()
    } else {
        dir.join(rel.replace('/', "\\"))
    }
}

fn make_link(
    lnk: &Path,
    target: &Path,
    args: &str,
    working_dir: &Path,
    icon: Option<&Path>,
) -> Result<(), String> {
    unsafe {
        let link: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER)
            .map_err(|e| format!("Cannot create shortcut: {}", e))?;
        link.SetPath(&HSTRING::from(target.to_string_lossy().to_string()))
            .map_err(|e| e.to_string())?;
        if !args.trim().is_empty() {
            let _ = link.SetArguments(&HSTRING::from(args));
        }
        let _ = link.SetWorkingDirectory(&HSTRING::from(working_dir.to_string_lossy().to_string()));
        if let Some(icon) = icon {
            let _ = link.SetIconLocation(&HSTRING::from(icon.to_string_lossy().to_string()), 0);
        }
        let file: IPersistFile = link.cast().map_err(|e| e.to_string())?;
        file.Save(&HSTRING::from(lnk.to_string_lossy().to_string()), true)
            .map_err(|e| e.to_string())?;
    }
    Ok(())
}

pub fn create(manifest: &Manifest, dir: &Path) -> Result<(), String> {
    if manifest.shortcuts.is_empty() {
        return Ok(());
    }
    let sm = start_menu(manifest, manifest.admin);
    let _ = fs::create_dir_all(&sm);
    let icon = manifest.display_icon_path(dir);
    for shortcut in &manifest.shortcuts {
        let name = sanitize(&shortcut.name);
        let lnk = if shortcut.kind.eq_ignore_ascii_case("desktop") {
            desktop(manifest.admin).join(format!("{}.lnk", name))
        } else {
            sm.join(format!("{}.lnk", name))
        };
        if let Some(parent) = lnk.parent() {
            let _ = fs::create_dir_all(parent);
        }
        make_link(
            &lnk,
            &target(manifest, dir, shortcut),
            &shortcut.args,
            dir,
            icon.as_deref(),
        )?;
    }
    Ok(())
}

pub fn remove(manifest: &Manifest, dir: &Path) {
    if manifest.shortcuts.is_empty() {
        return;
    }
    let sm = start_menu(manifest, manifest.admin);
    for shortcut in &manifest.shortcuts {
        let name = sanitize(&shortcut.name);
        let lnk = if shortcut.kind.eq_ignore_ascii_case("desktop") {
            desktop(manifest.admin).join(format!("{}.lnk", name))
        } else {
            sm.join(format!("{}.lnk", name))
        };
        let _ = fs::remove_file(lnk);
    }
    let _ = fs::remove_dir_all(&sm);
    let _ = dir;
}
