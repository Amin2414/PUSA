//! Microsoft Store package installation for Store setups.
//!
//! The setup never touches `C:\Program Files\WindowsApps`; it asks `winget`
//! (Microsoft Store source) to install the package by product id, or opens the
//! Store page by package family name as a fallback and waits for Windows to
//! register the package.

use std::env;
use std::fs;
use std::path::PathBuf;
use std::process::{Command, Stdio};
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

/// Run `winget install` with a generous timeout. Returns a human-readable
/// error when winget is missing, fails or times out.
fn winget_install(product_id: Option<&str>, name: &str, timeout: Duration) -> Result<(), String> {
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
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(0x0800_0000);
    }
    let mut child = command
        .spawn()
        .map_err(|e| format!("winget could not be started ({})", e))?;
    let started = Instant::now();
    let mut last_note = Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(status)) => {
                let code = status.code().unwrap_or(-1);
                trace::log(&format!("winget install finished with exit code {code}"));
                if code == 0 {
                    return Ok(());
                }
                return Err(format!(
                    "winget could not install {} from Microsoft Store (exit code {}). Check the internet connection, Microsoft Store availability and the Windows license, then try again.",
                    name, code
                ));
            }
            Ok(None) => {
                if started.elapsed() >= timeout {
                    let _ = child.kill();
                    let _ = child.wait();
                    return Err(format!(
                        "Installing {} from Microsoft Store timed out.",
                        name
                    ));
                }
                if last_note.elapsed() >= Duration::from_secs(30) {
                    last_note = Instant::now();
                    trace::log(&format!(
                        "still waiting for Microsoft Store to install {} ({} s)",
                        name,
                        started.elapsed().as_secs()
                    ));
                }
                std::thread::sleep(Duration::from_millis(150));
            }
            Err(e) => return Err(format!("Cannot wait for winget: {}", e)),
        }
    }
}

fn wait_for_package(manifest: &Manifest, store: &StoreData, timeout: Duration) -> bool {
    let started = Instant::now();
    loop {
        if is_package_installed(manifest, store) {
            return true;
        }
        if started.elapsed() >= timeout {
            return false;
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
    let winget_result = winget_install(id_opt, name, Duration::from_secs(30 * 60));
    let winget_error = match winget_result {
        Ok(()) => {
            if wait_for_package(manifest, store, Duration::from_secs(90)) {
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
    if wait_for_package(manifest, store, Duration::from_secs(15 * 60)) {
        trace::log("Microsoft Store package registered after Store page install");
        return Ok(());
    }
    Err(format!(
        "{} was not installed from Microsoft Store in time.\n\n{}\n\nInstall it from Microsoft Store and run the setup again.",
        name, winget_error
    ))
}

/// Remove captured per-user package data restored by the Store setup. Never
/// touches the protected `WindowsApps` folder.
pub fn remove_package_data(package_family_name: &str) -> Result<(), String> {
    let pfn = package_family_name.trim();
    if pfn.is_empty() {
        return Ok(());
    }
    let Some(base) = env::var("LOCALAPPDATA")
        .ok()
        .filter(|v| !v.trim().is_empty())
    else {
        return Ok(());
    };
    let dir: PathBuf = PathBuf::from(base).join("Packages").join(pfn);
    if !dir.is_dir() {
        return Ok(());
    }
    trace::log(&format!(
        "removing restored package data: {}",
        dir.display()
    ));
    fs::remove_dir_all(&dir)
        .map_err(|e| format!("Cannot remove restored app data {}: {}", dir.display(), e))
}

#[cfg(test)]
mod tests {
    use super::{is_product_id, parse_winget_search};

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
}
