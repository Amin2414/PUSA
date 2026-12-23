//! Microsoft Store (packaged app) discovery, product-id resolution and
//! per-user package data/registry capture.

use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use regex::Regex;
use windows::core::{HSTRING, PWSTR};
use windows::ApplicationModel::PackageSignatureKind;
use windows::Management::Deployment::PackageManager;
use windows::Win32::Foundation::{CloseHandle, LocalFree, HANDLE, HLOCAL};
use windows::Win32::Security::Authorization::ConvertSidToStringSidW;
use windows::Win32::Security::{GetTokenInformation, TokenUser, PSID, TOKEN_QUERY, TOKEN_USER};
use windows::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};
use winreg::enums::*;
use winreg::RegKey;

use crate::capture::AppInfo;
use crate::core::Log;
use crate::progress;

/// Top-level folders inside `%LOCALAPPDATA%\Packages\<PFN>` that only hold
/// volatile scratch state and are deliberately not captured.
pub const PACKAGE_SKIP_DIRS: &[&str] = &["AC", "TempState"];

/// True when `rel` (relative to the package data folder) is volatile cache
/// data that Windows or the app rebuilds on demand.
///
/// `LocalCache` itself is captured because WebView2 apps (for example
/// WhatsApp) keep their cookies, login state and IndexedDB below
/// `LocalCache\EBWebView`. Only known regenerable cache folders inside that
/// profile are skipped, so a restored app opens its captured session instead
/// of creating a fresh login.
pub fn package_path_skipped(rel: &Path) -> bool {
    let parts: Vec<String> = rel
        .components()
        .filter_map(|c| match c {
            std::path::Component::Normal(s) => s.to_str().map(str::to_lowercase),
            _ => None,
        })
        .collect();
    if parts.is_empty() {
        return false;
    }
    if PACKAGE_SKIP_DIRS
        .iter()
        .any(|skip| skip.eq_ignore_ascii_case(&parts[0]))
    {
        return true;
    }
    if parts.len() >= 2 && parts[0] == "localcache" && parts[1] == "ebwebview" {
        let rest: Vec<&str> = parts[2..].iter().map(String::as_str).collect();
        const SKIPPED: &[&[&str]] = &[
            &["grshadercache"],
            &["shadercache"],
            &["gpupersistentcache"],
            &["component_crx_cache"],
            &["extensions_crx_cache"],
            &["crashpad"],
            &["default", "cache"],
            &["default", "code cache"],
            &["default", "gpucache"],
            &["default", "dawngraphitecache"],
            &["default", "dawnwebgpucache"],
            &["default", "autofillaimodelcache"],
        ];
        if SKIPPED.iter().any(|prefix| {
            rest.len() >= prefix.len()
                && rest
                    .iter()
                    .zip(prefix.iter())
                    .all(|(value, expected)| value == expected)
        }) {
            return true;
        }
    }
    false
}

const APP_CONTAINER_STORAGE: &str = r"Software\Classes\Local Settings\Software\Microsoft\Windows\CurrentVersion\AppContainer\Storage";
const SYSTEM_APP_DATA: &str = r"Software\Classes\Local Settings\Software\Microsoft\Windows\CurrentVersion\AppModel\SystemAppData";
const REPOSITORY_PACKAGES: &str = r"Software\Classes\Local Settings\Software\Microsoft\Windows\CurrentVersion\AppModel\Repository\Packages";

/// WinRT returns `HSTRING` values; this helper reads them without panicking.
fn hs(value: windows::core::Result<HSTRING>) -> String {
    value.map(|s| s.to_string_lossy()).unwrap_or_default()
}

/// Current user's SID as `S-1-5-21-...`, needed by `PackageManager`.
pub fn current_user_sid() -> Option<String> {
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

fn parse_version(version: windows::ApplicationModel::PackageVersion) -> String {
    format!(
        "{}.{}.{}.{}",
        version.Major, version.Minor, version.Build, version.Revision
    )
}

fn manifest_text(install_location: &str) -> String {
    if install_location.trim().is_empty() {
        return String::new();
    }
    fs::read_to_string(Path::new(install_location).join("AppxManifest.xml")).unwrap_or_default()
}

fn xml_tag(text: &str, tag: &str) -> String {
    let pattern = format!(r"(?is)<{tag}(?:\s[^>]*)?>([^<]*)</{tag}>");
    if let Ok(re) = Regex::new(&pattern) {
        if let Some(caps) = re.captures(text) {
            return caps
                .get(1)
                .map(|m| m.as_str().trim().to_string())
                .unwrap_or_default();
        }
    }
    String::new()
}

fn has_application(manifest: &str) -> bool {
    Regex::new(r"(?is)<Application(?:\s|>)")
        .map(|re| re.is_match(manifest))
        .unwrap_or(false)
}

fn manifest_logo(manifest: &str) -> String {
    for tag in [
        "uap:VisualElements",
        "VisualElements",
        "Square44x44Logo",
        "Logo",
    ] {
        if tag.contains("Logo") {
            let value = xml_tag(manifest, tag);
            if !value.is_empty() {
                return value;
            }
            continue;
        }
        let pattern = format!(r#"(?is)<{tag}\b[^>]*\bSquare44x44Logo\s*=\s*"([^"]+)""#);
        if let Ok(re) = Regex::new(&pattern) {
            if let Some(caps) = re.captures(manifest) {
                return caps
                    .get(1)
                    .map(|m| m.as_str().trim().to_string())
                    .unwrap_or_default();
            }
        }
        let pattern = format!(r#"(?is)<{tag}\b[^>]*\bLogo\s*=\s*"([^"]+)""#);
        if let Ok(re) = Regex::new(&pattern) {
            if let Some(caps) = re.captures(manifest) {
                return caps
                    .get(1)
                    .map(|m| m.as_str().trim().to_string())
                    .unwrap_or_default();
            }
        }
    }
    // Fallback to a plain `<Logo>` element used by some manifests.
    let plain = xml_tag(manifest, "Logo");
    if !plain.is_empty() {
        return plain;
    }
    String::new()
}

fn usable_display_name(candidate: &str) -> bool {
    let c = candidate.trim();
    !c.is_empty() && !c.to_lowercase().starts_with("ms-resource:")
}

/// Score a package asset variant such as `AppList.scale-200.png` or
/// `AppList.targetsize-48.png`. Plain 100/200% scales beat contrast or
/// unplated variants, and larger raster sizes win among plain variants.
fn logo_variant_score(low_name: &str) -> u32 {
    let mut score = 100u32;
    if let Some(rest) = low_name.split("targetsize-").nth(1) {
        let digits: String = rest.chars().take_while(|c| c.is_ascii_digit()).collect();
        if let Ok(size) = digits.parse::<u32>() {
            score = 10_000 + size;
        }
    } else if let Some(rest) = low_name.split("scale-").nth(1) {
        let digits: String = rest.chars().take_while(|c| c.is_ascii_digit()).collect();
        if let Ok(scale) = digits.parse::<u32>() {
            score = 5_000 + scale;
        }
    }
    if low_name.contains("altform") || low_name.contains("contrast") || low_name.contains("theme-")
    {
        score = score.saturating_sub(2_000);
    }
    score
}

/// Resolve a manifest logo reference to an actual file. Packaged apps ship
/// scale/targetsize variants (`AppList.scale-200.png`,
/// `Square44x44Logo.targetsize-48.png`) instead of the bare name declared in
/// `AppxManifest.xml`, so look for matching variants when the exact file is
/// missing.
fn resolve_logo_file(root: &Path, rel: &str) -> Option<PathBuf> {
    let rel = rel.trim().replace('/', "\\");
    if rel.is_empty() {
        return None;
    }
    let exact = root.join(&rel);
    if exact.is_file() {
        return Some(exact);
    }
    let path = Path::new(&rel);
    let parent = root.join(path.parent().unwrap_or_else(|| Path::new("")));
    let file_name = path.file_name()?.to_str()?;
    let stem = Path::new(file_name).file_stem()?.to_str()?.to_lowercase();
    if stem.is_empty() {
        return None;
    }
    let prefix = format!("{}.", stem);
    let mut best: Option<(u32, PathBuf)> = None;
    for entry in fs::read_dir(&parent).ok()?.flatten() {
        let name = entry.file_name().to_string_lossy().to_string();
        let low = name.to_lowercase();
        if !low.ends_with(".png") || !low.starts_with(&prefix) {
            continue;
        }
        let candidate = entry.path();
        if !candidate.is_file() {
            continue;
        }
        let score = logo_variant_score(&low);
        if best.as_ref().map(|(s, _)| score > *s).unwrap_or(true) {
            best = Some((score, candidate));
        }
    }
    best.map(|(_, path)| path)
}

fn resolve_logo_path(install_location: &str, manifest: &str) -> String {
    if install_location.trim().is_empty() {
        return String::new();
    }
    let root = Path::new(install_location);
    let mut candidates = Vec::new();
    let logo = manifest_logo(manifest);
    if !logo.is_empty() {
        candidates.push(logo);
    }
    for rel in [
        r"Assets\StoreLogo.png",
        r"Assets\Square44x44Logo.png",
        r"Assets\AppIcon.png",
        r"Assets\Logo.png",
        r"Assets\AppList.png",
    ] {
        candidates.push(rel.to_string());
    }
    for rel in candidates {
        if let Some(path) = resolve_logo_file(root, &rel) {
            return path.to_string_lossy().to_string();
        }
    }
    String::new()
}

fn from_package(package: &windows::ApplicationModel::Package) -> Option<AppInfo> {
    if package.IsFramework().unwrap_or(false) || package.IsResourcePackage().unwrap_or(false) {
        return None;
    }
    if package.SignatureKind().ok() != Some(PackageSignatureKind::Store) {
        return None;
    }
    let id = package.Id().ok()?;
    let package_name = hs(id.Name());
    let family = hs(id.FamilyName());
    let full_name = hs(id.FullName());
    if family.trim().is_empty() {
        return None;
    }
    let version = id.Version().map(parse_version).unwrap_or_default();
    let install_location = package
        .InstalledLocation()
        .ok()
        .and_then(|folder| folder.Path().ok())
        .map(|path| path.to_string_lossy())
        .unwrap_or_default();
    let manifest = manifest_text(&install_location);
    if !manifest.is_empty() && !has_application(&manifest) {
        return None;
    }

    let mut name = hs(package.DisplayName());
    if !usable_display_name(&name) {
        let fallback = xml_tag(&manifest, "DisplayName");
        if usable_display_name(&fallback) {
            name = fallback;
        } else {
            name = package_name.clone();
        }
    }
    let mut publisher = hs(package.PublisherDisplayName());
    if publisher.trim().is_empty() || publisher.to_lowercase().starts_with("ms-resource:") {
        publisher = xml_tag(&manifest, "PublisherDisplayName");
    }
    if publisher.trim().is_empty() {
        publisher = hs(id.Publisher());
    }

    let icon = resolve_logo_path(&install_location, &manifest);
    Some(AppInfo {
        name: name.trim().to_string(),
        version,
        publisher: publisher.trim().to_string(),
        display_icon: icon,
        install_location,
        hive: "Store".to_string(),
        is_store: true,
        package_family_name: family.trim().to_string(),
        package_name: package_name.trim().to_string(),
        package_full_name: full_name.trim().to_string(),
        ..Default::default()
    })
}

fn packages_from_winrt() -> Result<Vec<AppInfo>, String> {
    let sid = current_user_sid().ok_or_else(|| "current user SID unavailable".to_string())?;
    let manager = PackageManager::new().map_err(|e| e.message().to_string())?;
    let iterable = manager
        .FindPackagesByUserSecurityId(&HSTRING::from(sid))
        .map_err(|e| e.message().to_string())?;
    let iter = iterable.First().map_err(|e| e.message().to_string())?;
    let mut apps = Vec::new();
    loop {
        if !iter.HasCurrent().unwrap_or(false) {
            break;
        }
        if let Ok(package) = iter.Current() {
            if let Some(info) = from_package(&package) {
                apps.push(info);
            }
        }
        if !iter.MoveNext().unwrap_or(false) {
            break;
        }
    }
    Ok(apps)
}

fn repository_apps() -> Vec<AppInfo> {
    let mut apps = Vec::new();
    let Some(root) = RegKey::predef(HKEY_CURRENT_USER)
        .open_subkey_with_flags(REPOSITORY_PACKAGES, KEY_READ | KEY_WOW64_64KEY)
        .ok()
    else {
        return apps;
    };
    for name in root.enum_keys().flatten() {
        let Ok(key) = root.open_subkey_with_flags(&name, KEY_READ | KEY_WOW64_64KEY) else {
            continue;
        };
        let read =
            |value: &str| -> String { key.get_value::<String, _>(value).unwrap_or_default() };
        let full_name = read("PackageID");
        if full_name.trim().is_empty() {
            continue;
        }
        let parts: Vec<&str> = full_name.split('_').collect();
        if parts.len() < 2 {
            continue;
        }
        let package_name = parts[0].to_string();
        let family = if parts.len() >= 5 {
            format!("{}_{}", parts[0], parts[parts.len() - 1])
        } else {
            package_name.clone()
        };
        let install_location = read("PackageRootFolder");
        if install_location.is_empty() {
            continue;
        }
        let manifest = manifest_text(&install_location);
        if !manifest.is_empty() && !has_application(&manifest) {
            continue;
        }
        let mut display = read("DisplayName");
        if !usable_display_name(&display) {
            display = xml_tag(&manifest, "DisplayName");
        }
        if !usable_display_name(&display) {
            display = package_name.clone();
        }
        let publisher = {
            let p = xml_tag(&manifest, "PublisherDisplayName");
            if p.is_empty() {
                package_name.clone()
            } else {
                p
            }
        };
        let version = parts.get(1).map(|v| v.to_string()).unwrap_or_default();
        apps.push(AppInfo {
            name: display.trim().to_string(),
            version,
            publisher,
            install_location: install_location.clone(),
            display_icon: resolve_logo_path(&install_location, &manifest),
            hive: "Store".to_string(),
            is_store: true,
            package_family_name: family,
            package_name,
            package_full_name: full_name,
            ..Default::default()
        });
    }
    apps
}

/// Discover Microsoft Store packages installed for the current user.
pub fn list_store_apps() -> Vec<AppInfo> {
    let mut apps = match packages_from_winrt() {
        Ok(apps) => apps,
        Err(_) => Vec::new(),
    };
    if apps.is_empty() {
        apps = repository_apps();
    }
    apps.sort_by(|a, b| a.name.to_lowercase().cmp(&b.name.to_lowercase()));
    apps
}

fn normalise_name(text: &str) -> String {
    text.split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_lowercase()
}

/// Run a command with a timeout and capture stdout. Used for short `winget
/// search` queries; installs use a separate long-running helper.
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
                std::thread::sleep(Duration::from_millis(80));
            }
            Err(_) => break None,
        }
    };
    let text = reader.join().unwrap_or_default();
    status.map(|code| (code, text))
}

/// Parse `winget search --source msstore --name <name>` output and return the
/// product id whose display name matches exactly.
fn is_product_id(token: &str) -> bool {
    token.len() == 12 && token.chars().all(|c| c.is_ascii_alphanumeric())
}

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

pub fn search_product_id(app_name: &str) -> Option<String> {
    let name = app_name.trim();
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

/// Resolve the Microsoft Store product id for an app when the capture happens.
pub fn resolve_product_id(app: &AppInfo, log: &Log) -> String {
    if !app.store_product_id.trim().is_empty() {
        return app.store_product_id.trim().to_string();
    }
    log(&format!(
        "Looking up the Microsoft Store product id for {}...",
        app.name
    ));
    match search_product_id(&app.name) {
        Some(id) => {
            log(&format!("Microsoft Store product id: {}", id));
            id
        }
        None => {
            log(
                "Microsoft Store product id could not be resolved now; the setup will try again or open the Store page by package family name.",
            );
            String::new()
        }
    }
}

pub fn package_data_dir(package_family_name: &str) -> Option<PathBuf> {
    let base = env::var("LOCALAPPDATA").ok()?;
    if base.trim().is_empty() || package_family_name.trim().is_empty() {
        return None;
    }
    Some(
        PathBuf::from(base)
            .join("Packages")
            .join(package_family_name.trim()),
    )
}

/// Copy non-volatile data from `%LOCALAPPDATA%\Packages\<PFN>` into the
/// payload as `_pusa\appdata\Local\Packages\<PFN>`. The installer's existing
/// appdata mapping restores it into the installing user's profile.
pub fn capture_package_data(app: &AppInfo, payload: &Path, log: &Log) -> Result<usize, String> {
    let pfn = app.package_family_name.trim();
    if pfn.is_empty() {
        return Ok(0);
    }
    let Some(src) = package_data_dir(pfn) else {
        return Ok(0);
    };
    if !src.is_dir() {
        log(&format!(
            "No per-user package data folder was found for {}.",
            app.name
        ));
        return Ok(0);
    }
    capture_package_data_from(app, &src, payload, log)
}

/// Copy package data from an explicit package folder. Kept separate from
/// `capture_package_data` so the skip list and payload layout can be tested
/// without touching `%LOCALAPPDATA%`.
fn capture_package_data_from(
    app: &AppInfo,
    src: &Path,
    payload: &Path,
    log: &Log,
) -> Result<usize, String> {
    let pfn = app.package_family_name.trim();
    let dst = payload
        .join("_pusa")
        .join("appdata")
        .join("Local")
        .join("Packages")
        .join(pfn);
    log(&format!(
        "Copying Microsoft Store package data {} -> %LOCALAPPDATA%\\Packages\\{}",
        src.display(),
        pfn
    ));

    let walker = walkdir::WalkDir::new(src)
        .into_iter()
        .filter_entry(|entry| match entry.path().strip_prefix(src) {
            Ok(rel) if !rel.as_os_str().is_empty() => !package_path_skipped(rel),
            _ => true,
        });
    let mut copied = 0usize;
    let mut failures = 0usize;
    for entry in walker.filter_map(Result::ok) {
        progress::check()?;
        let rel = match entry.path().strip_prefix(src) {
            Ok(rel) if !rel.as_os_str().is_empty() => rel,
            _ => continue,
        };
        let target = dst.join(rel);
        if entry.file_type().is_dir() {
            let _ = fs::create_dir_all(&target);
            continue;
        }
        if !entry.file_type().is_file() {
            continue;
        }
        if let Some(parent) = target.parent() {
            let _ = fs::create_dir_all(parent);
        }
        match fs::copy(entry.path(), &target) {
            Ok(_) => copied += 1,
            Err(e) => {
                failures += 1;
                if failures <= 10 {
                    log(&format!(
                        "WARNING: could not copy package file {} ({})",
                        entry.path().display(),
                        e
                    ));
                }
            }
        }
        if copied > 0 && copied % 64 == 0 {
            progress::set(0.56, "Copying Microsoft Store package data");
        }
    }
    if failures > 10 {
        log(&format!(
            "WARNING: {} more package file(s) could not be copied.",
            failures - 10
        ));
    }
    log(&format!(
        "Microsoft Store package data captured: {} file(s) (volatile caches skipped).",
        copied
    ));
    Ok(copied)
}

/// Registry keys that belong to a Store package for the current user.
pub fn store_registry_keys(app: &AppInfo) -> Vec<String> {
    let mut keys = Vec::new();
    let pfn = app.package_family_name.trim();
    if pfn.is_empty() {
        return keys;
    }
    let lower = pfn.to_lowercase();
    keys.push(format!(r"HKCU\{}\{}", APP_CONTAINER_STORAGE, lower));
    keys.push(format!(r"HKCU\{}\{}", SYSTEM_APP_DATA, pfn));
    // Manifest protocol/file associations live in the package identity and
    // Windows rebuilds the shared HKCU\Software\Classes placeholders. Capturing
    // and later deleting keys such as `tel` or `whatsapp` would touch system
    // associations that belong to other applications too.
    keys
}

/// Remove the captured package data folder for a Store app (used by the
/// Store setup's uninstaller; never touches `C:\Program Files\WindowsApps`).
pub fn remove_package_data(package_family_name: &str) -> Result<(), String> {
    let Some(dir) = package_data_dir(package_family_name) else {
        return Ok(());
    };
    if !dir.is_dir() {
        return Ok(());
    }
    // Do not remove a folder that Windows Apps owns outside the user profile;
    // package_data_dir always resolves below %LOCALAPPDATA%\Packages.
    fs::remove_dir_all(&dir).map_err(|e| format!("Cannot remove {}: {}", dir.display(), e))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_winget_search_rows() {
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
    fn parses_single_space_winget_rows() {
        let output = "Name     Id           Version\r\n\
--------------------------------\r\n\
WhatsApp 9NKSQGP7F2NH Unknown\r\n";
        assert_eq!(
            parse_winget_search(output, "whatsapp").as_deref(),
            Some("9NKSQGP7F2NH")
        );
        assert_eq!(parse_winget_search(output, "WhatsApp Beta"), None);
    }

    #[test]
    fn package_skip_list_keeps_user_state_and_drops_caches() {
        for name in PACKAGE_SKIP_DIRS {
            assert!(name.eq_ignore_ascii_case(&name.to_lowercase()));
        }
        assert!(PACKAGE_SKIP_DIRS.contains(&"TempState"));
        assert!(PACKAGE_SKIP_DIRS.contains(&"AC"));
        assert!(!PACKAGE_SKIP_DIRS.contains(&"LocalCache"));
        assert!(!PACKAGE_SKIP_DIRS.contains(&"LocalState"));
        assert!(!PACKAGE_SKIP_DIRS.contains(&"Settings"));
        assert!(!PACKAGE_SKIP_DIRS.contains(&"SystemAppData"));
    }

    #[test]
    fn package_skip_rules_keep_webview_profile_and_drop_browser_caches() {
        let keep = [
            r"LocalCache\EBWebView\Default\Local Storage\leveldb\000003.log",
            r"LocalCache\EBWebView\Default\Network\Cookies",
            r"LocalCache\EBWebView\Default\IndexedDB\https_app.example_0.indexeddb.leveldb\000001.log",
            r"LocalCache\EBWebView\Default\Service Worker\Database\000001.log",
            r"LocalCache\EBWebView\Default\Session Storage\000003.log",
            r"LocalCache\EBWebView\Default\Preferences",
            r"LocalCache\Local\App\session.dat",
            r"LocalState\sessions\abc\session.db",
            r"Settings\settings.dat",
            r"SystemAppData\data.bin",
        ];
        for path in keep {
            assert!(!package_path_skipped(Path::new(path)), "must keep {path}");
        }
        let drop = [
            r"AC\ac.bin",
            r"TempState\tmp.bin",
            r"LocalCache\EBWebView\Default\Cache\Cache_Data\f_000001",
            r"LocalCache\EBWebView\Default\Code Cache\js\index",
            r"LocalCache\EBWebView\Default\GPUCache\data_0",
            r"LocalCache\EBWebView\Default\DawnGraphiteCache\data_0",
            r"LocalCache\EBWebView\Default\DawnWebGPUCache\data_0",
            r"LocalCache\EBWebView\GrShaderCache\data_0",
            r"LocalCache\EBWebView\ShaderCache\data_0",
            r"LocalCache\EBWebView\component_crx_cache\metadata.json",
            r"LocalCache\EBWebView\Crashpad\reports\x.dmp",
        ];
        for path in drop {
            assert!(package_path_skipped(Path::new(path)), "must skip {path}");
        }
    }

    #[test]
    fn captures_package_state_and_skips_volatile_cache_folders() {
        let root =
            std::env::temp_dir().join(format!("pusa_store_capture_test_{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let src = root.join("src");
        fs::create_dir_all(src.join("LocalState").join("sub")).unwrap();
        fs::create_dir_all(
            src.join("LocalCache")
                .join("EBWebView")
                .join("Default")
                .join("Local Storage")
                .join("leveldb"),
        )
        .unwrap();
        fs::create_dir_all(
            src.join("LocalCache")
                .join("EBWebView")
                .join("Default")
                .join("Cache")
                .join("Cache_Data"),
        )
        .unwrap();
        fs::create_dir_all(src.join("LocalCache").join("Other")).unwrap();
        fs::create_dir_all(src.join("TempState")).unwrap();
        fs::create_dir_all(src.join("AC")).unwrap();
        fs::create_dir_all(src.join("SystemAppData")).unwrap();
        fs::write(
            src.join("LocalState").join("sub").join("state.json"),
            "kept",
        )
        .unwrap();
        fs::write(
            src.join("LocalCache")
                .join("EBWebView")
                .join("Default")
                .join("Local Storage")
                .join("leveldb")
                .join("000003.log"),
            "webview",
        )
        .unwrap();
        fs::write(
            src.join("LocalCache")
                .join("EBWebView")
                .join("Default")
                .join("Cache")
                .join("Cache_Data")
                .join("f_000001"),
            "dropped",
        )
        .unwrap();
        fs::write(
            src.join("LocalCache").join("Other").join("state.dat"),
            "kept",
        )
        .unwrap();
        fs::write(src.join("TempState").join("tmp.bin"), "dropped").unwrap();
        fs::write(src.join("AC").join("ac.bin"), "dropped").unwrap();
        fs::write(src.join("SystemAppData").join("data.bin"), "kept").unwrap();

        let app = AppInfo {
            name: "Example".to_string(),
            package_family_name: "Publisher.Example_abc".to_string(),
            is_store: true,
            ..Default::default()
        };
        let payload = root.join("payload");
        let log: Log = std::sync::Arc::new(|_| {});
        let copied = capture_package_data_from(&app, &src, &payload, &log).unwrap();
        assert_eq!(copied, 4);

        let base = payload
            .join("_pusa")
            .join("appdata")
            .join("Local")
            .join("Packages")
            .join("Publisher.Example_abc");
        assert_eq!(
            fs::read_to_string(base.join("LocalState").join("sub").join("state.json")).unwrap(),
            "kept"
        );
        assert_eq!(
            fs::read_to_string(
                base.join("LocalCache")
                    .join("EBWebView")
                    .join("Default")
                    .join("Local Storage")
                    .join("leveldb")
                    .join("000003.log")
            )
            .unwrap(),
            "webview"
        );
        assert_eq!(
            fs::read_to_string(base.join("LocalCache").join("Other").join("state.dat")).unwrap(),
            "kept"
        );
        assert_eq!(
            fs::read_to_string(base.join("SystemAppData").join("data.bin")).unwrap(),
            "kept"
        );
        assert!(!base
            .join("LocalCache")
            .join("EBWebView")
            .join("Default")
            .join("Cache")
            .exists());
        assert!(!base.join("TempState").exists());
        assert!(!base.join("AC").exists());
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn extracts_manifest_application_and_logo() {
        let manifest = r#"<Package>
            <Properties><DisplayName>Example</DisplayName></Properties>
            <Applications><Application Id="App">
                <uap:VisualElements DisplayName="Example" Square44x44Logo="Assets\Logo.png"/>
            </Application></Applications>
        </Package>"#;
        assert!(has_application(manifest));
        assert_eq!(manifest_logo(manifest), r"Assets\Logo.png");
    }

    #[test]
    fn resolves_scaled_logo_variants() {
        let root =
            std::env::temp_dir().join(format!("pusa_store_logo_test_{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let assets = root.join("Assets");
        fs::create_dir_all(&assets).unwrap();
        for name in [
            "AppList.scale-200.png",
            "AppList.targetsize-16.png",
            "AppList.targetsize-48.png",
            "AppList.targetsize-48_altform-unplated.png",
        ] {
            fs::write(assets.join(name), b"png").unwrap();
        }
        let manifest = r#"<Package><Applications><Application Id="App">
            <uap:VisualElements DisplayName="Example" Square44x44Logo="Assets\AppList.png"/>
        </Application></Applications></Package>"#;
        let resolved = resolve_logo_path(&root.to_string_lossy(), manifest);
        assert!(
            resolved.ends_with(r"Assets\AppList.targetsize-48.png"),
            "{resolved}"
        );
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn store_registry_keys_target_appcontainer_and_system_app_data_only() {
        let app = AppInfo {
            name: "Example".to_string(),
            package_family_name: "Publisher.Example_abc".to_string(),
            is_store: true,
            ..Default::default()
        };
        let keys = store_registry_keys(&app);
        assert_eq!(keys.len(), 2);
        assert!(keys[0]
            .to_lowercase()
            .ends_with("appcontainer\\storage\\publisher.example_abc"));
        assert!(keys[1]
            .to_lowercase()
            .ends_with("systemappdata\\publisher.example_abc"));
    }
}
