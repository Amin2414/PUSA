//! Open a folder, file or registry key in the matching Windows tool.
//!
//! Explorer is used for files and folders (the file is selected inside its
//! folder); Registry Editor is used for registry keys. Both are spawned
//! detached so the GUI keeps responding while the window opens.

use std::path::{Path, PathBuf};
use std::process::Command;

use winreg::enums::*;
use winreg::RegKey;

fn spawn(command: &mut Command) -> Result<(), String> {
    let program = command.get_program().to_string_lossy().to_string();
    command
        .spawn()
        .map(|_| ())
        .map_err(|e| format!("could not start {}: {}", program, e))
}

/// We handle paths copied from the registry and service commands, which can
/// use `\??\` prefixes or environment variables instead of a normal path.
fn clean_path(path: &Path) -> PathBuf {
    let text = path.to_string_lossy();
    let expanded = crate::core::expand_env_vars(text.trim());
    let expanded = expanded.trim();
    let stripped = expanded.strip_prefix(r"\??\").unwrap_or(expanded);
    PathBuf::from(stripped)
}

/// Show `path` in File Explorer. Files are selected inside their folder;
/// folders open directly. A missing path opens its closest existing parent.
pub fn open_explorer(path: &Path) -> Result<(), String> {
    let path = clean_path(path);
    if path.is_file() {
        return spawn(Command::new("explorer.exe").arg("/select,").arg(&path));
    }
    if path.is_dir() {
        return spawn(Command::new("explorer.exe").arg(&path));
    }
    let parent = path.parent().map(clean_path).filter(|p| p.is_dir());
    if let Some(parent) = parent {
        return spawn(Command::new("explorer.exe").arg(parent));
    }
    Err(format!("{} no longer exists", path.display()))
}

/// Convert a short or long registry path (`HKCU\Software\Foo`) to the form
/// Registry Editor understands.
pub fn registry_editor_path(location: &str) -> Option<String> {
    let (hive, rest) = location.trim().split_once('\\')?;
    let full_hive = match hive.to_uppercase().as_str() {
        "HKCU" | "HKEY_CURRENT_USER" => "HKEY_CURRENT_USER",
        "HKLM" | "HKEY_LOCAL_MACHINE" => "HKEY_LOCAL_MACHINE",
        "HKCR" | "HKEY_CLASSES_ROOT" => "HKEY_CLASSES_ROOT",
        "HKU" | "HKEY_USERS" => "HKEY_USERS",
        "HKCC" | "HKEY_CURRENT_CONFIG" => "HKEY_CURRENT_CONFIG",
        _ => return None,
    };
    let rest = rest.trim_start_matches('\\');
    if rest.is_empty() {
        Some(full_hive.to_string())
    } else {
        Some(format!("{}\\{}", full_hive, rest))
    }
}

/// Registry Editor is a `requireAdministrator` program, so a plain
/// `CreateProcess` fails with "requires elevation" (os error 740).
/// `ShellExecuteW` with the `runas` verb shows the standard UAC prompt.
fn shell_execute_runas(program: &str) -> Result<(), String> {
    use std::os::windows::ffi::OsStrExt;
    use winapi::um::shellapi::ShellExecuteW;
    use winapi::um::winuser::SW_SHOWNORMAL;

    let verb: Vec<u16> = "runas\0".encode_utf16().collect();
    let file: Vec<u16> = std::ffi::OsStr::new(program)
        .encode_wide()
        .chain(Some(0))
        .collect();
    let result = unsafe {
        ShellExecuteW(
            std::ptr::null_mut(),
            verb.as_ptr(),
            file.as_ptr(),
            std::ptr::null(),
            std::ptr::null(),
            SW_SHOWNORMAL,
        )
    };
    let code = result as isize;
    if code > 32 {
        Ok(())
    } else if code == 5 {
        Err(format!("{} needs administrator approval to start", program))
    } else {
        Err(format!(
            "could not start {} (ShellExecute error {})",
            program, code
        ))
    }
}

/// Open Registry Editor with `location` selected. Registry Editor keeps its
/// starting key in `LastKey`; passing the key on the command line makes recent
/// Windows versions show an "add information to the registry?" warning, which
/// looks like a write prompt, so the key is written to `LastKey` first instead.
pub fn open_registry_key(location: &str) -> Result<(), String> {
    let full = registry_editor_path(location)
        .ok_or_else(|| format!("unsupported registry path: {}", location))?;
    if let Ok((key, _)) = RegKey::predef(HKEY_CURRENT_USER)
        .create_subkey(r"Software\Microsoft\Windows\CurrentVersion\Applets\Regedit")
    {
        let _ = key.set_value("LastKey", &format!("Computer\\{}", full));
    }
    shell_execute_runas("regedit.exe")
}

pub fn open_url(url: &str) -> Result<(), String> {
    use std::os::windows::ffi::OsStrExt;
    use winapi::um::shellapi::ShellExecuteW;
    use winapi::um::winuser::SW_SHOWNORMAL;

    if !url.starts_with("https://") && !url.starts_with("http://") {
        return Err(format!("unsupported link: {}", url));
    }
    let verb: Vec<u16> = "open\0".encode_utf16().collect();
    let target: Vec<u16> = std::ffi::OsStr::new(url)
        .encode_wide()
        .chain(Some(0))
        .collect();
    let result = unsafe {
        ShellExecuteW(
            std::ptr::null_mut(),
            verb.as_ptr(),
            target.as_ptr(),
            std::ptr::null(),
            std::ptr::null(),
            SW_SHOWNORMAL,
        )
    };
    if result as isize > 32 {
        Ok(())
    } else {
        Err(format!(
            "could not open {} (ShellExecute error {})",
            url, result as isize
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_non_http_links() {
        assert!(open_url("file:///C:/Windows/System32/calc.exe").is_err());
        assert!(open_url("javascript:alert(1)").is_err());
    }

    #[test]
    fn converts_registry_locations_for_regedit() {
        assert_eq!(
            registry_editor_path(r"HKCU\Software\Google\Chrome").as_deref(),
            Some(r"HKEY_CURRENT_USER\Software\Google\Chrome")
        );
        assert_eq!(
            registry_editor_path(r"HKLM\SOFTWARE\WOW6432Node\Foo").as_deref(),
            Some(r"HKEY_LOCAL_MACHINE\SOFTWARE\WOW6432Node\Foo")
        );
        assert_eq!(registry_editor_path("not a path"), None);
    }

    #[test]
    fn cleans_registry_and_expanded_paths() {
        let path = clean_path(Path::new(r"\??\C:\Windows\System32\drivers\foo.sys"));
        assert_eq!(path, PathBuf::from(r"C:\Windows\System32\drivers\foo.sys"));
        let expanded = clean_path(Path::new(r"%SystemRoot%\System32\notepad.exe"));
        if let Ok(root) = std::env::var("SystemRoot") {
            assert_eq!(expanded, PathBuf::from(root).join(r"System32\notepad.exe"));
        }
    }
}
