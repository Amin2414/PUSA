//! Microsoft Store package installation for Store setups.
//!
//! The setup never touches `C:\Program Files\WindowsApps`; it asks `winget`
//! (Microsoft Store source) to install the package by product id, or opens the
//! Store page by package family name as a fallback and waits for Windows to
//! register the package.

use std::env;
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use pusa_shared::{Manifest, StoreData};
use windows::core::{HSTRING, PCWSTR, PWSTR};
use windows::Management::Deployment::PackageManager;
use windows::Win32::Foundation::{CloseHandle, LocalFree, HANDLE, HLOCAL};
use windows::Win32::Security::Authorization::ConvertSidToStringSidW;
use windows::Win32::Security::{GetTokenInformation, TokenUser, PSID, TOKEN_QUERY, TOKEN_USER};
use windows::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};
use windows::Win32::UI::Shell::ShellExecuteW;
use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;
use winreg::enums::*;
use winreg::RegKey;

use crate::trace;
use crate::ui;

const REPOSITORY_PACKAGES: &str = r"Software\Classes\Local Settings\Software\Microsoft\Windows\CurrentVersion\AppModel\Repository\Packages";

fn current_user_sid() -> Option<String> {
    unsafe {
        let mut token = HANDLE::default();
        OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token).ok()?;
        let mut needed = 0u32;
        let first = GetTokenInformation(token, TokenUser, None, 0, &mut needed);
        if first.is_ok() || needed == 0 {
            let _ = CloseHandle(token);
            return None;
        }
        let mut buffer = vec![0u64; (needed as usize + 7) / 8];
        let ok = GetTokenInformation(
            token,
            TokenUser,
            Some(buffer.as_mut_ptr() as *mut core::ffi::c_void),
            needed,
            &mut needed,
        );
        let _ = CloseHandle(token);
        ok.ok()?;
        let user = &*(buffer.as_ptr() as *const TOKEN_USER);
        let mut raw = PWSTR::null();
        ConvertSidToStringSidW(PSID(user.User.Sid.0), &mut raw).ok()?;
        let text = raw.to_string().ok();
        let _ = LocalFree(HLOCAL(raw.0 as *mut core::ffi::c_void));
        text
    }
}

fn package_registered_in_registry(package_family_name: &str) -> bool {
    let pfn = package_family_name.trim().to_lowercase();
    if pfn.is_empty() {
        return false;
    }
    let Some(root) = RegKey::predef(HKEY_CURRENT_USER)
        .open_subkey_with_flags(REPOSITORY_PACKAGES, KEY_READ | KEY_WOW64_64KEY)
        .ok()
    else {
        return false;
    };
    for name in root.enum_keys().flatten() {
        let low = name.to_lowercase();
        if low == pfn || low.starts_with(&(pfn.clone() + "_")) {
            return true;
        }
    }
    false
}

/// Check whether the package is already registered for the current user.
pub fn is_package_installed(manifest: &Manifest, store: &StoreData) -> bool {
    let pfn = store.package_family_name.trim();
    if pfn.is_empty() {
        return false;
    }
    if let Some(sid) = current_user_sid() {
        if let Ok(manager) = PackageManager::new() {
            if let Ok(packages) = manager.FindPackagesByUserSecurityIdPackageFamilyName(
                &HSTRING::from(sid),
                &HSTRING::from(pfn),
            ) {
                if let Ok(iter) = packages.First() {
                    if iter.HasCurrent().unwrap_or(false) {
                        return true;
                    }
                }
            }
        }
    }
    let _ = manifest;
    package_registered_in_registry(pfn)
}

fn is_product_id(token: &str) -> bool {
    token.len() == 12 && token.chars().all(|c| c.is_ascii_alphanumeric())
}

fn normalise_name(text: &str) -> String {
    text.split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_lowercase()
}

/// Parse a `winget search --source msstore --name <name>` table.
pub fn parse_winget_search(output: &str, wanted_name: &str) -> Option<String> {
    let wanted = normalise_name(wanted_name);
    for line in output.lines() {
        let line = line.trim_end_matches('\r');
        let tokens: Vec<&str> = line.split_whitespace().collect();
        if tokens.len() < 3 {
            continue;
        }
        let Some(id_index) = tokens.iter().position(|t| is_product_id(t)) else {
            continue;
        };
        if id_index == 0 {
            continue;
        }
        let name = tokens[..id_index].join(" ");
        if normalise_name(&name) == wanted {
            return Some(tokens[id_index].to_string());
        }
    }
    None
}

fn run_with_timeout(program: &str, args: &[&str], timeout: Duration) -> Option<(i32, String)> {
    let mut command = Command::new(program);
    command
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(0x0800_0000);
    }
    let mut child = command.spawn().ok()?;
    let mut stdout = child.stdout.take()?;
    let reader = std::thread::spawn(move || {
        use std::io::Read;
        let mut bytes = Vec::new();
        let _ = stdout.read_to_end(&mut bytes);
        String::from_utf8_lossy(&bytes).to_string()
    });
    let started = Instant::now();
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break Some(status.code().unwrap_or(-1)),
            Ok(None) => {
                if started.elapsed() >= timeout {
                    let _ = child.kill();
                    let _ = child.wait();
                    break None;
                }
                std::thread::sleep(Duration::from_millis(100));
            }
            Err(_) => break None,
        }
    };
    let text = reader.join().unwrap_or_default();
    status.map(|code| (code, text))
}

/// Resolve the Store product id with `winget search` at install time.
pub fn resolve_product_id(name: &str) -> Option<String> {
    let name = name.trim();
    if name.is_empty() {
        return None;
    }
    let args = [
        "search",
        "--source",
        "msstore",
        "--name",
        name,
        "--exact",
        "--accept-source-agreements",
        "--disable-interactivity",
    ];
    let (code, output) = run_with_timeout("winget", &args, Duration::from_secs(25))?;
    if code != 0 {
        return None;
    }
    parse_winget_search(&output, name)
}

fn clean_winget_line(text: &str) -> String {
    let mut out = String::new();
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\u{1b}' {
            if chars.peek() == Some(&'[') {
                chars.next();
                for next in chars.by_ref() {
                    if ('@'..='~').contains(&next) {
                        break;
                    }
                }
            }
            continue;
        }
        if c.is_control() {
            out.push(' ');
        } else {
            out.push(c);
        }
    }
    let cleaned = out.split_whitespace().collect::<Vec<_>>().join(" ");
    if cleaned.chars().count() > 300 {
        let mut clipped: String = cleaned.chars().take(300).collect();
        clipped.push_str("...");
        clipped
    } else {
        cleaned
    }
}

/// Drain one `winget` pipe on a background thread, writing each line to the
/// setup log and keeping the last few lines for error messages. Reading
/// incrementally means the setup never blocks on a full pipe and diagnostics
/// are available even if winget is stopped as soon as the package registers.
fn read_winget_stream<R: Read + Send + 'static>(
    mut reader: R,
    label: &'static str,
    tail: Arc<Mutex<Vec<String>>>,
) {
    std::thread::spawn(move || {
        let mut pending = Vec::new();
        let mut buffer = [0u8; 4096];
        loop {
            match reader.read(&mut buffer) {
                Ok(0) | Err(_) => break,
                Ok(n) => {
                    pending.extend_from_slice(&buffer[..n]);
                    loop {
                        let Some(pos) = pending.iter().position(|b| *b == b'\r' || *b == b'\n')
                        else {
                            break;
                        };
                        let raw: Vec<u8> = pending.drain(..=pos).collect();
                        let line =
                            clean_winget_line(&String::from_utf8_lossy(&raw[..raw.len() - 1]));
                        if line.is_empty() {
                            continue;
                        }
                        trace::log(&format!("winget [{}]: {}", label, line));
                        if let Ok(mut lines) = tail.lock() {
                            lines.push(line);
                            if lines.len() > 8 {
                                lines.remove(0);
                            }
                        }
                    }
                }
            }
        }
        if !pending.is_empty() {
            let line = clean_winget_line(&String::from_utf8_lossy(&pending));
            if !line.is_empty() {
                trace::log(&format!("winget [{}]: {}", label, line));
                if let Ok(mut lines) = tail.lock() {
                    lines.push(line);
                    if lines.len() > 8 {
                        lines.remove(0);
                    }
                }
            }
        }
    });
}

fn winget_tail(tail: &Arc<Mutex<Vec<String>>>) -> String {
    let lines = tail.lock().map(|v| v.clone()).unwrap_or_default();
    if lines.is_empty() {
        return String::new();
    }
    let start = lines.len().saturating_sub(3);
    format!("\n\nwinget: {}", lines[start..].join("\nwinget: "))
}

/// Run `winget install` with captured output and stop as soon as Windows
/// reports the package as registered. Returns a human-readable error when
/// winget is missing, fails or times out.
fn winget_install(
    manifest: &Manifest,
    store: &StoreData,
    product_id: Option<&str>,
    name: &str,
    timeout: Duration,
    progress: &ui::Progress,
) -> Result<(), String> {
    let mut args: Vec<String> = vec!["install".to_string()];
    args.extend(["--source".to_string(), "msstore".to_string()]);
    if let Some(id) = product_id {
        args.extend(["--id".to_string(), id.to_string(), "--exact".to_string()]);
    } else {
        args.extend([
            "--name".to_string(),
            name.to_string(),
            "--exact".to_string(),
        ]);
    }
    args.extend([
        "--accept-package-agreements".to_string(),
        "--accept-source-agreements".to_string(),
        "--disable-interactivity".to_string(),
    ]);
    let mut command = Command::new("winget");
    command
        .args(&args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(0x0800_0000);
    }
    let mut child = command
        .spawn()
        .map_err(|e| format!("winget could not be started ({})", e))?;
    let tail = Arc::new(Mutex::new(Vec::new()));
    if let Some(stdout) = child.stdout.take() {
        read_winget_stream(stdout, "out", tail.clone());
    }
    if let Some(stderr) = child.stderr.take() {
        read_winget_stream(stderr, "err", tail.clone());
    }
    let started = Instant::now();
    let mut last_note = Instant::now();
    let mut last_poll = Instant::now();
    let mut last_status = Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(status)) => {
                let code = status.code().unwrap_or(-1);
                trace::log(&format!("winget install finished with exit code {code}"));
                if is_package_installed(manifest, store) {
                    return Ok(());
                }
                if code == 0 {
                    return Ok(());
                }
                return Err(format!(
                    "winget could not install {} from Microsoft Store (exit code {}).{}",
                    name,
                    code,
                    winget_tail(&tail)
                ));
            }
            Ok(None) => {
                let now = Instant::now();
                if now.duration_since(last_poll) >= Duration::from_secs(1) {
                    last_poll = now;
                    if is_package_installed(manifest, store) {
                        trace::log(&format!(
                            "Microsoft Store package {} is registered; stopping winget",
                            store.package_family_name
                        ));
                        // Give winget a moment to exit on its own, then stop it so
                        // a lingering winget process cannot hold the setup open.
                        let grace = Instant::now() + Duration::from_secs(3);
                        let mut exited = false;
                        while Instant::now() < grace {
                            match child.try_wait() {
                                Ok(Some(_)) => {
                                    exited = true;
                                    break;
                                }
                                Ok(None) => std::thread::sleep(Duration::from_millis(100)),
                                Err(_) => {
                                    exited = true;
                                    break;
                                }
                            }
                        }
                        if !exited {
                            let _ = child.kill();
                        }
                        let _ = child.wait();
                        trace::log("winget install finished after package registration");
                        return Ok(());
                    }
                }
                let elapsed = started.elapsed();
                if elapsed >= timeout {
                    let _ = child.kill();
                    let _ = child.wait();
                    trace::log(&format!(
                        "winget install timed out after {} s",
                        timeout.as_secs()
                    ));
                    return Err(format!(
                        "Installing {} from Microsoft Store timed out after {} seconds.{}",
                        name,
                        timeout.as_secs(),
                        winget_tail(&tail)
                    ));
                }
                if now.duration_since(last_status) >= Duration::from_secs(1) {
                    last_status = now;
                    progress.set_line(&format!(
                        "Installing {} from Microsoft Store... ({} s)",
                        name,
                        elapsed.as_secs()
                    ));
                }
                if last_note.elapsed() >= Duration::from_secs(30) {
                    last_note = Instant::now();
                    trace::log(&format!(
                        "still waiting for Microsoft Store to install {} ({} s)",
                        name,
                        elapsed.as_secs()
                    ));
                }
                std::thread::sleep(Duration::from_millis(150));
            }
            Err(e) => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(format!("Cannot wait for winget: {}", e));
            }
        }
    }
}

fn wait_for_package(
    manifest: &Manifest,
    store: &StoreData,
    name: &str,
    timeout: Duration,
    progress: &ui::Progress,
) -> bool {
    let started = Instant::now();
    let mut last_status = Instant::now();
    loop {
        if is_package_installed(manifest, store) {
            return true;
        }
        let elapsed = started.elapsed();
        if elapsed >= timeout {
            return false;
        }
        if last_status.elapsed() >= Duration::from_secs(1) {
            last_status = Instant::now();
            progress.set_line(&format!(
                "Waiting for Microsoft Store to install {}... ({} s)",
                name,
                elapsed.as_secs()
            ));
        }
        std::thread::sleep(Duration::from_millis(500));
    }
}

fn open_store_page(store: &StoreData) -> Result<(), String> {
    let uri = if !store.product_id.trim().is_empty() {
        format!(
            "ms-windows-store://pdp/?ProductId={}",
            store.product_id.trim()
        )
    } else if !store.package_family_name.trim().is_empty() {
        format!(
            "ms-windows-store://pdp/?PFN={}",
            store.package_family_name.trim()
        )
    } else {
        return Err(
            "No Microsoft Store product id or package family name was captured.".to_string(),
        );
    };
    trace::log(&format!("opening Microsoft Store page: {uri}"));
    let result = unsafe {
        ShellExecuteW(
            None,
            &HSTRING::from("open"),
            &HSTRING::from(uri),
            PCWSTR::null(),
            PCWSTR::null(),
            SW_SHOWNORMAL,
        )
    };
    if result.0 as isize > 32 {
        Ok(())
    } else {
        Err(format!(
            "Microsoft Store page could not be opened (ShellExecuteW returned {}).",
            result.0 as isize
        ))
    }
}

/// Install the Store package when it is not already registered, then wait
/// until Windows reports it as installed.
pub fn install_store(
    manifest: &Manifest,
    store: &StoreData,
    silent: bool,
    progress: &ui::Progress,
) -> Result<(), String> {
    if store.package_family_name.trim().is_empty() {
        return Err("The setup manifest has no Microsoft Store package identity.".to_string());
    }
    if is_package_installed(manifest, store) {
        trace::log(&format!(
            "Microsoft Store package {} is already installed; restoring captured data only",
            store.package_family_name
        ));
        return Ok(());
    }
    let name = if store.display_name.trim().is_empty() {
        manifest.app_name.as_str()
    } else {
        store.display_name.as_str()
    };
    let mut product_id = store.product_id.trim().to_string();
    if product_id.is_empty() {
        progress.set_line("Looking up the app in Microsoft Store...");
        trace::log("resolving Microsoft Store product id with winget search");
        if let Some(found) = resolve_product_id(name) {
            trace::log(&format!("resolved Microsoft Store product id {found}"));
            product_id = found;
        }
    }
    let id_opt = if product_id.is_empty() {
        None
    } else {
        Some(product_id.as_str())
    };

    progress.set_line("Installing from Microsoft Store...");
    trace::log(&format!(
        "installing {} from Microsoft Store ({})",
        name,
        id_opt
            .map(|id| format!("product id {id}"))
            .unwrap_or_else(|| format!("package family {}", store.package_family_name))
    ));
    let winget_result = winget_install(
        manifest,
        store,
        id_opt,
        name,
        Duration::from_secs(10 * 60),
        progress,
    );
    let winget_error = match winget_result {
        Ok(()) => {
            if wait_for_package(manifest, store, name, Duration::from_secs(90), progress) {
                trace::log("Microsoft Store package registered successfully");
                return Ok(());
            }
            let error = format!(
                "winget finished but Windows did not register package {}.",
                store.package_family_name
            );
            trace::log(&format!("WARNING: {}", error));
            error
        }
        Err(e) => {
            trace::log(&format!("WARNING: {}", e));
            e
        }
    };

    if silent {
        return Err(format!(
            "{}\n\nInstall {} from Microsoft Store manually and run this setup again to restore the captured data.",
            winget_error, name
        ));
    }

    progress.set_line("Waiting for Microsoft Store installation...");
    ui::info(&format!(
        "{} is not installed yet.\n\nMicrosoft Store will open now. Install {} there, then return here; the setup continues automatically when the package is registered.",
        name, name
    ));
    if let Err(e) = open_store_page(store) {
        trace::log(&format!("WARNING: {}", e));
        return Err(format!("{}\n\n{}", winget_error, e));
    }
    if wait_for_package(
        manifest,
        store,
        name,
        Duration::from_secs(15 * 60),
        progress,
    ) {
        trace::log("Microsoft Store package registered after Store page install");
        return Ok(());
    }
    Err(format!(
        "{} was not installed from Microsoft Store in time.\n\n{}\n\nInstall it from Microsoft Store and run the setup again.",
        name, winget_error
    ))
}

const STANDARD_PACKAGE_DIRS: &[&str] = &[
    "AC",
    "AppData",
    "LocalCache",
    "LocalState",
    "RoamingState",
    "Settings",
    "SystemAppData",
    "TempState",
];

fn make_writable(path: &Path) {
    if let Ok(meta) = fs::symlink_metadata(path) {
        let mut perms = meta.permissions();
        if perms.readonly() {
            perms.set_readonly(false);
            let _ = fs::set_permissions(path, perms);
        }
    }
}

fn remove_entry(path: &Path) -> Result<(), String> {
    let meta = match fs::symlink_metadata(path) {
        Ok(meta) => meta,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(e) => return Err(format!("Cannot inspect {}: {}", path.display(), e)),
    };
    if meta.is_dir() {
        for entry in
            fs::read_dir(path).map_err(|e| format!("Cannot list {}: {}", path.display(), e))?
        {
            let entry = entry.map_err(|e| format!("Cannot list {}: {}", path.display(), e))?;
            remove_entry(&entry.path())?;
        }
        fs::remove_dir(path).map_err(|e| format!("Cannot remove {}: {}", path.display(), e))
    } else {
        make_writable(path);
        fs::remove_file(path).map_err(|e| format!("Cannot remove {}: {}", path.display(), e))
    }
}

fn clear_dir_contents(dir: &Path) -> Result<(), String> {
    let entries = match fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(e) => return Err(format!("Cannot list {}: {}", dir.display(), e)),
    };
    for entry in entries {
        let entry = entry.map_err(|e| format!("Cannot list {}: {}", dir.display(), e))?;
        remove_entry(&entry.path())?;
    }
    Ok(())
}

/// Remove every captured/stale file inside a package data folder while keeping
/// the standard top-level folders themselves. Windows gives `LocalState`,
/// `LocalCache`, `Settings` and friends a package-SID ACL; keeping those
/// folders means restored files inherit the same access rights and the Store
/// app can still open its own data.
fn clear_package_data_at(root: &Path) -> Result<(), String> {
    if !root.is_dir() {
        return Ok(());
    }
    let entries = fs::read_dir(root)
        .map_err(|e| format!("Cannot list package data {}: {}", root.display(), e))?;
    for entry in entries {
        let entry = entry.map_err(|e| format!("Cannot list {}: {}", root.display(), e))?;
        let path = entry.path();
        let name = entry.file_name();
        let standard = name.to_str().map_or(false, |name| {
            STANDARD_PACKAGE_DIRS
                .iter()
                .any(|known| known.eq_ignore_ascii_case(name))
        });
        let is_dir = entry.file_type().map(|ft| ft.is_dir()).unwrap_or(false);
        if standard && is_dir {
            clear_dir_contents(&path)?;
        } else {
            remove_entry(&path)?;
        }
    }
    Ok(())
}

fn package_data_dir(package_family_name: &str) -> Option<PathBuf> {
    let pfn = package_family_name.trim();
    if pfn.is_empty() {
        return None;
    }
    let base = env::var("LOCALAPPDATA")
        .ok()
        .filter(|value| !value.trim().is_empty())?;
    Some(PathBuf::from(base).join("Packages").join(pfn))
}

/// Stop processes belonging to the installed Store package before its data is
/// replaced or removed. The package binaries stay untouched.
pub fn terminate_package_processes(package_family_name: &str) {
    let pfn = package_family_name.trim();
    if pfn.is_empty() {
        return;
    }
    let Some(sid) = current_user_sid() else {
        return;
    };
    let Ok(manager) = PackageManager::new() else {
        return;
    };
    let Ok(packages) = manager
        .FindPackagesByUserSecurityIdPackageFamilyName(&HSTRING::from(sid), &HSTRING::from(pfn))
    else {
        return;
    };
    let Ok(iter) = packages.First() else {
        return;
    };
    while iter.HasCurrent().unwrap_or(false) {
        if let Ok(package) = iter.Current() {
            if let Ok(folder) = package.InstalledLocation() {
                if let Ok(path) = folder.Path() {
                    let location = PathBuf::from(path.to_string_lossy().to_string());
                    trace::log(&format!(
                        "closing running processes of {}",
                        location.display()
                    ));
                    crate::util::terminate_processes_in(&location);
                }
            }
        }
        if !iter.MoveNext().unwrap_or(false) {
            break;
        }
    }
}

/// Clear the currently installed user data for a Store package so captured
/// data can be restored without leftovers from the fresh install. Standard
/// top-level package folders are preserved for their ACLs.
pub fn clear_package_data(package_family_name: &str) -> Result<(), String> {
    let Some(dir) = package_data_dir(package_family_name) else {
        return Ok(());
    };
    if !dir.is_dir() {
        return Ok(());
    }
    trace::log(&format!(
        "clearing existing package data: {}",
        dir.display()
    ));
    let mut last_error = String::new();
    for attempt in 0..10 {
        match clear_package_data_at(&dir) {
            Ok(()) => return Ok(()),
            Err(e) => {
                last_error = e;
                if attempt == 0 || attempt == 4 {
                    terminate_package_processes(package_family_name);
                }
                std::thread::sleep(Duration::from_millis(250));
            }
        }
    }
    Err(format!(
        "Cannot replace existing app data in {}: {}",
        dir.display(),
        last_error
    ))
}

/// Remove the captured per-user package data restored by the Store setup.
/// Never touches the protected `WindowsApps` folder.
pub fn remove_package_data(package_family_name: &str) -> Result<(), String> {
    let Some(dir) = package_data_dir(package_family_name) else {
        return Ok(());
    };
    if !dir.is_dir() {
        return Ok(());
    }
    trace::log(&format!(
        "removing restored package data: {}",
        dir.display()
    ));
    let mut last_error = String::new();
    for attempt in 0..10 {
        match clear_package_data_at(&dir) {
            Ok(()) => return Ok(()),
            Err(e) => {
                last_error = e;
                if attempt == 0 || attempt == 4 {
                    terminate_package_processes(package_family_name);
                }
                std::thread::sleep(Duration::from_millis(250));
            }
        }
    }
    Err(format!(
        "Cannot remove restored app data {}: {}",
        dir.display(),
        last_error
    ))
}

#[cfg(test)]
mod tests {
    use super::{clean_winget_line, clear_package_data_at, is_product_id, parse_winget_search};
    use std::fs;
    use std::path::PathBuf;

    #[test]
    fn finds_exact_store_product_id() {
        let output = "Name          Id           Version\r\n\
-------------------------------------\r\n\
WhatsApp      9NKSQGP7F2NH Unknown\r\n\
WhatsApp Beta 9NBDXK71NK08 Unknown\r\n";
        assert_eq!(
            parse_winget_search(output, "WhatsApp").as_deref(),
            Some("9NKSQGP7F2NH")
        );
        assert_eq!(
            parse_winget_search(output, "whatsapp beta").as_deref(),
            Some("9NBDXK71NK08")
        );
    }

    #[test]
    fn parses_single_space_rows_and_rejects_inexact_names() {
        let output = "Name     Id           Version\r\n\
--------------------------------\r\n\
WhatsApp 9NKSQGP7F2NH Unknown\r\n";
        assert_eq!(
            parse_winget_search(output, "WhatsApp").as_deref(),
            Some("9NKSQGP7F2NH")
        );
        assert_eq!(parse_winget_search(output, "WhatsApp Beta"), None);
    }

    #[test]
    fn product_ids_are_twelve_alphanumeric_characters() {
        assert!(is_product_id("9NKSQGP7F2NH"));
        assert!(!is_product_id("Unknown"));
        assert!(!is_product_id("short"));
    }

    #[test]
    fn cleans_winget_control_sequences_and_whitespace() {
        assert_eq!(
            clean_winget_line("\u{1b}[?25lDownloading WhatsApp...   \u{1b}[0m"),
            "Downloading WhatsApp..."
        );
        assert_eq!(clean_winget_line("  Found   one app.  "), "Found one app.");
        assert_eq!(clean_winget_line("\r\n"), "");
    }

    #[test]
    fn clears_stale_package_data_but_keeps_standard_folder_shells() {
        let root =
            std::env::temp_dir().join(format!("pusa_clear_package_test_{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(root.join("LocalState").join("sessions")).unwrap();
        fs::create_dir_all(root.join("LocalCache").join("EBWebView").join("Default")).unwrap();
        fs::create_dir_all(root.join("Settings")).unwrap();
        fs::create_dir_all(root.join("OldCustomFolder").join("nested")).unwrap();
        fs::write(
            root.join("LocalState").join("sessions").join("fresh.db"),
            "fresh",
        )
        .unwrap();
        fs::write(
            root.join("LocalCache")
                .join("EBWebView")
                .join("Default")
                .join("Cookies"),
            "fresh",
        )
        .unwrap();
        fs::write(
            root.join("OldCustomFolder").join("nested").join("file.bin"),
            "x",
        )
        .unwrap();
        fs::write(root.join("stray-file.txt"), "x").unwrap();

        clear_package_data_at(&root).unwrap();

        assert!(
            root.join("LocalState").is_dir(),
            "LocalState shell must stay"
        );
        assert!(
            root.join("LocalCache").is_dir(),
            "LocalCache shell must stay"
        );
        assert!(root.join("Settings").is_dir(), "Settings shell must stay");
        assert!(!root.join("LocalState").join("sessions").exists());
        assert!(!root.join("LocalCache").join("EBWebView").exists());
        assert!(!root.join("OldCustomFolder").exists());
        assert!(!root.join("stray-file.txt").exists());

        // Clearing a missing package folder is a no-op.
        clear_package_data_at(&root.join("missing")).unwrap();
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn clearing_package_data_removes_readonly_files() {
        let root: PathBuf = std::env::temp_dir().join(format!(
            "pusa_clear_package_readonly_test_{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(root.join("LocalState").join("locked")).unwrap();
        let file = root.join("LocalState").join("locked").join("state.dat");
        fs::write(&file, "old").unwrap();
        let mut perms = fs::metadata(&file).unwrap().permissions();
        perms.set_readonly(true);
        fs::set_permissions(&file, perms).unwrap();

        clear_package_data_at(&root).unwrap();
        assert!(!root.join("LocalState").join("locked").exists());
        let _ = fs::remove_dir_all(&root);
    }
}
