//! Filesystem, elevation and cleanup helpers for the installer runtime.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

use windows::core::{HSTRING, PCWSTR, PWSTR};
use windows::Win32::Foundation::{CloseHandle, HANDLE, HWND};
use windows::Win32::Security::{GetTokenInformation, TokenElevation, TOKEN_ELEVATION, TOKEN_QUERY};
use windows::Win32::Storage::FileSystem::{MoveFileExW, MOVEFILE_DELAY_UNTIL_REBOOT};
use windows::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};
use windows::Win32::UI::Shell::ShellExecuteW;
use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;

pub fn create_dir_all(path: &Path) -> Result<(), String> {
    fs::create_dir_all(path).map_err(|e| format!("Cannot create {}: {}", path.display(), e))
}

pub fn is_elevated() -> bool {
    unsafe {
        let mut token = HANDLE::default();
        if OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token).is_err() {
            return false;
        }
        let mut elevation = TOKEN_ELEVATION::default();
        let mut len = 0u32;
        let ok = GetTokenInformation(
            token,
            TokenElevation,
            Some(&mut elevation as *mut _ as *mut core::ffi::c_void),
            std::mem::size_of::<TOKEN_ELEVATION>() as u32,
            &mut len,
        )
        .is_ok();
        let _ = CloseHandle(token);
        ok && elevation.TokenIsElevated != 0
    }
}

/// True when writing to, or deleting, `dir` requires administrator rights.
/// Interactive setups install into Program Files by default even for packages
/// captured from a per-user folder, so the generated uninstaller must request
/// elevation as well instead of silently failing to delete its own files.
pub fn needs_admin(dir: &Path) -> bool {
    let target = normalised_path(dir);
    if target.is_empty() {
        return false;
    }
    let inside = |base: &str| -> bool {
        !base.is_empty() && (target == base || target.starts_with(&(base.to_string() + "\\")))
    };
    for name in [
        "ProgramW6432",
        "ProgramFiles",
        "ProgramFiles(x86)",
        "ProgramData",
    ] {
        if let Ok(value) = std::env::var(name) {
            if inside(&normalised_path(Path::new(&value))) {
                return true;
            }
        }
    }
    if let Ok(windir) = std::env::var("SystemRoot") {
        if inside(&normalised_path(Path::new(&windir))) {
            return true;
        }
    }
    false
}

fn quote(arg: &str) -> String {
    if arg.contains(' ') || arg.contains('\t') {
        format!("\"{}\"", arg)
    } else {
        arg.to_string()
    }
}

pub fn relaunch_elevated(args: &[String]) -> Result<(), String> {
    let exe = std::env::current_exe().unwrap_or_default();
    // Windows has no way to escape a double quote inside a command line
    // argument, so anything containing one is dropped rather than passed to an
    // elevated instance: a crafted `/D=` value must not be able to append extra
    // switches to the administrator's command line.
    let dropped: Vec<&String> = args
        .iter()
        .skip(1)
        .filter(|a| a.as_str() != "--elevated" && a.contains('"'))
        .collect();
    if !dropped.is_empty() {
        crate::trace::log(&format!(
            "ignored {} argument(s) containing a quote before elevation",
            dropped.len()
        ));
    }
    // Keep the launching user's profile folders when UAC hands the setup to
    // another administrator account, so captured AppData still lands in the
    // profile that started the setup.
    let mut profile_args: Vec<String> = Vec::new();
    for (flag, var) in [
        ("--pusa-appdata=", "APPDATA"),
        ("--pusa-localappdata=", "LOCALAPPDATA"),
        ("--pusa-userprofile=", "USERPROFILE"),
    ] {
        if let Ok(value) = std::env::var(var) {
            if !value.trim().is_empty() && !value.contains('"') {
                profile_args.push(format!("{flag}{value}"));
            }
        }
    }
    let mut params: Vec<String> = args
        .iter()
        .skip(1)
        .filter(|a| a.as_str() != "--elevated")
        .filter(|a| !a.contains('"'))
        .filter(|a| {
            !a.starts_with("--pusa-appdata=")
                && !a.starts_with("--pusa-localappdata=")
                && !a.starts_with("--pusa-userprofile=")
        })
        .map(|a| quote(a))
        .collect();
    params.extend(profile_args.iter().map(|a| quote(a)));
    params.push("--elevated".to_string());
    let params = params.join(" ");
    let result = unsafe {
        ShellExecuteW(
            HWND::default(),
            &HSTRING::from("runas"),
            &HSTRING::from(exe.to_string_lossy().to_string()),
            &HSTRING::from(params),
            PCWSTR::null(),
            SW_SHOWNORMAL,
        )
    };
    let code = result.0 as isize;
    if code <= 32 {
        Err(format!(
            "The setup could not request administrator rights (ShellExecuteW returned {}).",
            code
        ))
    } else {
        Ok(())
    }
}

pub fn delete_self_later(path: &Path) {
    use windows::Win32::Storage::FileSystem::{
        CreateFileW, DELETE, FILE_FLAG_DELETE_ON_CLOSE, FILE_SHARE_DELETE, FILE_SHARE_READ,
        FILE_SHARE_WRITE, OPEN_EXISTING,
    };

    let text = HSTRING::from(path.to_string_lossy().to_string());
    unsafe {
        // Opening with DELETE + FILE_FLAG_DELETE_ON_CLOSE lets Windows remove the
        // file when this process exits, without needing a helper or a reboot.
        if let Ok(handle) = CreateFileW(
            &text,
            DELETE.0,
            FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
            None,
            OPEN_EXISTING,
            FILE_FLAG_DELETE_ON_CLOSE,
            None,
        ) {
            let _ = handle;
            return;
        }
        let _ = MoveFileExW(&text, PCWSTR::null(), MOVEFILE_DELAY_UNTIL_REBOOT);
    }
}

/// Normalise a path for comparison: absolute, lowercase, without a trailing
/// separator or the `\\?\` verbatim prefix.
pub fn normalised_path(path: &Path) -> String {
    let canonical = fs::canonicalize(path).unwrap_or_else(|_| {
        let parent = path
            .parent()
            .filter(|parent| !parent.as_os_str().is_empty())
            .and_then(|parent| fs::canonicalize(parent).ok());
        match (parent, path.file_name()) {
            (Some(parent), Some(name)) => parent.join(name),
            _ => path.to_path_buf(),
        }
    });
    let text = canonical.to_string_lossy();
    let text = text.strip_prefix("\\\\?\\").unwrap_or(&text);
    text.trim_end_matches(['\\', '/']).to_lowercase()
}

pub fn same_dir(left: &Path, right: &Path) -> bool {
    let a = normalised_path(left);
    !a.is_empty() && a == normalised_path(right)
}

/// True when `dir` is one of the places Windows owns (a drive root, a user
/// profile, Desktop/Documents/Downloads, Windows, Program Files, ProgramData,
/// temp). A setup must never install into, or an uninstaller delete, one of
/// these: a bad install location would otherwise wipe the folder on uninstall.
pub fn is_protected_dir(dir: &Path) -> bool {
    // `C:` is the "current directory on C", not the drive root; canonicalising
    // it would resolve to the working directory. Treat it as a drive root.
    let raw = dir.to_string_lossy();
    let trimmed = raw.trim_end_matches(['\\', '/']);
    if trimmed.len() == 2 && trimmed.ends_with(':') {
        return true;
    }

    let target = normalised_path(dir);
    if target.is_empty() {
        return true;
    }
    // Drive root (C:) or anything without a real folder name below it.
    if Path::new(&target).components().count() < 2 {
        return true;
    }

    let same_or_parent = |candidate: &str| -> bool {
        !candidate.is_empty()
            && (target == candidate || candidate.starts_with(&(target.clone() + "\\")))
    };

    // Folders that are never install targets, and their parents (so
    // `C:\Users` and `C:\Users\Amin` are rejected too).
    let vars = [
        "USERPROFILE",
        "PUBLIC",
        "APPDATA",
        "LOCALAPPDATA",
        "ProgramData",
        "ProgramFiles",
        "ProgramFiles(x86)",
        "ProgramW6432",
        "TEMP",
        "TMP",
    ];
    for name in vars {
        if let Ok(value) = std::env::var(name) {
            if same_or_parent(&normalised_path(Path::new(&value))) {
                return true;
            }
        }
    }

    let mut known: Vec<PathBuf> = Vec::new();
    if let Ok(profile) = std::env::var("USERPROFILE") {
        let profile = PathBuf::from(profile);
        for sub in [
            "Desktop",
            "Documents",
            "Downloads",
            "Pictures",
            "Music",
            "Videos",
            "OneDrive",
        ] {
            known.push(profile.join(sub));
        }
    }
    if let Ok(public) = std::env::var("PUBLIC") {
        let public = PathBuf::from(public);
        for sub in ["Desktop", "Documents", "Downloads"] {
            known.push(public.join(sub));
        }
    }
    for path in known {
        if same_or_parent(&normalised_path(&path)) {
            return true;
        }
    }

    // Anything inside the Windows directory is off-limits too.
    if let Ok(windir) = std::env::var("SystemRoot") {
        let windir = normalised_path(Path::new(&windir));
        if !windir.is_empty() && (target == windir || target.starts_with(&(windir.clone() + "\\")))
        {
            return true;
        }
    }

    false
}

/// Terminate every process whose executable lives inside `dir`.
///
/// Captured desktop apps often keep a launcher, crash handler or updater
/// running. Windows then refuses to delete their files, which used to leave the
/// install folder behind during uninstall. The uninstaller now closes those
/// processes itself, the same way mainstream installers do.
pub fn terminate_processes_in(dir: &Path) {
    use windows::Win32::System::Diagnostics::ToolHelp::{
        CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W,
        TH32CS_SNAPPROCESS,
    };
    use windows::Win32::System::Threading::{
        OpenProcess, QueryFullProcessImageNameW, TerminateProcess, PROCESS_NAME_WIN32,
        PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_TERMINATE,
    };

    let target = normalised_path(dir);
    if target.is_empty() {
        return;
    }

    let snapshot = match unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) } {
        Ok(handle) => handle,
        Err(_) => return,
    };

    let mut entry = PROCESSENTRY32W {
        dwSize: std::mem::size_of::<PROCESSENTRY32W>() as u32,
        ..Default::default()
    };
    let self_pid = std::process::id();
    let mut has_entry = unsafe { Process32FirstW(snapshot, &mut entry) }.is_ok();
    while has_entry {
        let pid = entry.th32ProcessID;
        if pid != 0 && pid != self_pid {
            if let Ok(process) = unsafe {
                OpenProcess(
                    PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_TERMINATE,
                    false,
                    pid,
                )
            } {
                let mut buffer = [0u16; 32768];
                let mut length = buffer.len() as u32;
                if unsafe {
                    QueryFullProcessImageNameW(
                        process,
                        PROCESS_NAME_WIN32,
                        PWSTR(buffer.as_mut_ptr()),
                        &mut length,
                    )
                }
                .is_ok()
                {
                    let exe = normalised_path(Path::new(&String::from_utf16_lossy(
                        &buffer[..length as usize],
                    )));
                    if !exe.is_empty()
                        && (exe == target || exe.starts_with(&(target.clone() + "\\")))
                    {
                        let _ = unsafe { TerminateProcess(process, 1) };
                    }
                }
                let _ = unsafe { CloseHandle(process) };
            }
        }
        has_entry = unsafe { Process32NextW(snapshot, &mut entry) }.is_ok();
    }
    let _ = unsafe { CloseHandle(snapshot) };
}

/// Delete the install directory. Returns `false` when the folder could not be
/// removed completely (for example because the application is still running),
/// so the caller can restore the Add/Remove Programs entry and let the user
/// retry instead of leaving an orphaned folder behind.
pub fn purge_dir(dir: &Path) -> bool {
    if is_protected_dir(dir) {
        eprintln!(
            "PUSA setup: refusing to delete protected folder {}",
            dir.display()
        );
        return false;
    }
    // Only delete a folder this project installed into: the uninstaller we
    // wrote must still be there. This stops a bad manifest from wiping an
    // unrelated directory that happens to contain our file listing.
    if !dir.join("Uninstall.exe").is_file() {
        eprintln!(
            "PUSA setup: refusing to delete {} (no uninstaller marker found)",
            dir.display()
        );
        return false;
    }
    // Close the application (and its helpers) before touching its files.
    terminate_processes_in(dir);
    for attempt in 0..80 {
        if !dir.exists() {
            return true;
        }
        if fs::remove_dir_all(dir).is_ok() {
            return true;
        }
        // A helper may have respawned while we were deleting; close it again
        // once per second instead of giving up on the first locked file.
        if attempt % 4 == 3 {
            terminate_processes_in(dir);
        }
        std::thread::sleep(Duration::from_millis(250));
    }
    let _ = fs::remove_dir_all(dir);
    !dir.exists()
}

/// Copy the running uninstaller to `%TEMP%` and let that copy delete the
/// install directory, including the original `Uninstall.exe`.
pub fn spawn_purge(dir: &Path, silent: bool) -> Result<(), String> {
    if is_protected_dir(dir) {
        return Err(format!(
            "Refusing to remove protected folder {}",
            dir.display()
        ));
    }
    let exe = std::env::current_exe().map_err(|e| format!("Cannot locate uninstaller: {}", e))?;
    let temp = std::env::temp_dir().join(format!(
        "pusa-uninstall-{}-{}.exe",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_millis())
            .unwrap_or(0)
    ));
    fs::copy(&exe, &temp).map_err(|e| format!("Cannot stage uninstaller: {}", e))?;
    let mut cmd = Command::new(&temp);
    cmd.arg("--purge").arg(dir).arg("--purge-self").arg(&temp);
    if silent {
        cmd.arg("/S");
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000);
    }
    cmd.spawn()
        .map_err(|e| format!("Cannot start cleanup process: {}", e))?;
    Ok(())
}

/// Case-insensitive literal replacement. Captured manifests store absolute
/// paths from the machine the app was captured on, so installs into a different
/// folder retarget those strings with this helper.
pub fn replace_path_ci(haystack: &str, needle: &str, replacement: &str) -> String {
    if needle.is_empty() {
        return haystack.to_string();
    }
    let hay = haystack.to_lowercase();
    let pat = needle.to_lowercase();
    let mut out = String::with_capacity(haystack.len());
    let mut start = 0usize;
    let mut changed = false;
    while let Some(pos) = hay[start..].find(&pat) {
        out.push_str(&haystack[start..start + pos]);
        out.push_str(replacement);
        start += pos + pat.len();
        changed = true;
    }
    if !changed {
        return haystack.to_string();
    }
    out.push_str(&haystack[start..]);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn protected_folders_are_rejected() {
        let profile = std::env::var("USERPROFILE").unwrap();
        let desktop = PathBuf::from(&profile).join("Desktop");
        let program_files = std::env::var("ProgramFiles").unwrap();

        assert!(is_protected_dir(Path::new(
            std::env::var("SystemDrive").unwrap().as_str()
        )));
        assert!(is_protected_dir(Path::new(&profile)));
        assert!(is_protected_dir(&desktop));
        assert!(is_protected_dir(Path::new(&program_files)));
    }

    #[test]
    fn normal_install_folders_are_allowed() {
        let program_files = std::env::var("ProgramFiles").unwrap();
        let app = PathBuf::from(program_files).join("Pusa Test App");
        assert!(!is_protected_dir(&app));

        let local = PathBuf::from(std::env::var("LOCALAPPDATA").unwrap())
            .join("Programs")
            .join("Pusa Test App");
        assert!(!is_protected_dir(&local));
    }

    #[test]
    fn needs_admin_for_program_files_and_program_data() {
        let program_files = std::env::var("ProgramFiles").unwrap();
        assert!(needs_admin(
            &PathBuf::from(&program_files).join("Pusa Test App")
        ));
        let program_data = std::env::var("ProgramData").unwrap();
        assert!(needs_admin(
            &PathBuf::from(&program_data).join("Pusa Test App")
        ));
        let local = PathBuf::from(std::env::var("LOCALAPPDATA").unwrap())
            .join("Programs")
            .join("Pusa Test App");
        assert!(!needs_admin(&local));
    }

    #[test]
    fn purge_refuses_protected_folder() {
        let profile = std::env::var("USERPROFILE").unwrap();
        purge_dir(Path::new(&profile));
        assert!(Path::new(&profile).is_dir(), "profile must not be touched");
    }

    #[test]
    fn purge_requires_uninstaller_marker() {
        let dir = std::env::temp_dir().join(format!("pusa_purge_test_{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("keep.txt"), b"keep").unwrap();
        purge_dir(&dir);
        assert!(
            dir.join("keep.txt").exists(),
            "folder without Uninstall.exe must survive"
        );
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn purge_removes_marked_folder() {
        let dir = std::env::temp_dir().join(format!("pusa_purge_ok_{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("Uninstall.exe"), b"marker").unwrap();
        fs::write(dir.join("app.exe"), b"payload").unwrap();
        assert!(purge_dir(&dir), "a marked folder should be removed");
        assert!(!dir.exists());
    }

    #[test]
    fn retargets_captured_paths_case_insensitively() {
        let from = r"C:\Program Files\Old App";
        let to = r"C:\Program Files\New App";
        assert_eq!(
            replace_path_ci(r"C:\Program Files\Old App\app.exe", from, to),
            r"C:\Program Files\New App\app.exe"
        );
        assert_eq!(
            replace_path_ci(r"c:\program files\old app\data", from, to),
            r"C:\Program Files\New App\data"
        );
        assert_eq!(
            replace_path_ci(r"C:\Windows\System32", from, to),
            r"C:\Windows\System32"
        );
        assert_eq!(
            replace_path_ci(r"C:\Program Files\Old App", "", to),
            r"C:\Program Files\Old App"
        );
    }
}
