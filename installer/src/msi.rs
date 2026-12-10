//! Windows Installer package install/uninstall through msi.dll.

use std::path::{Path, PathBuf};

use pusa_shared::{Manifest, MsiData};
use windows::core::{HSTRING, PWSTR};
use windows::Win32::Foundation::{ERROR_MORE_DATA, ERROR_SUCCESS};
use windows::Win32::System::ApplicationInstallationAndServicing::{
    MsiConfigureProductW, MsiEnableLogW, MsiGetProductInfoW, MsiInstallProductW,
    MsiQueryProductStateW, MsiSetInternalUI, INSTALLLEVEL_DEFAULT, INSTALLLOGMODE_VERBOSE,
    INSTALLPROPERTY_PACKAGENAME, INSTALLSTATE_ABSENT, INSTALLSTATE_BROKEN, INSTALLSTATE_DEFAULT,
    INSTALLSTATE_INCOMPLETE, INSTALLSTATE_LOCAL, INSTALLSTATE_SOURCE, INSTALLUILEVEL_NONE,
};

const SUCCESS_CODES: [u32; 3] = [0, 3010, 1641];

/// Install the bundled MSI, or repair the existing installation when the
/// product is already present.
///
/// Running an MSI whose product is already installed puts Windows Installer
/// into maintenance mode. It then resolves the *original* package name (for
/// example `app-1.2.3-x64.msi`) from the product's `PackageName` property. Our
/// bundled copy is called `app.msi`, so source resolution fails with 1603. To
/// keep re-installs working we expose a temporary copy under the expected name
/// and request a full reinstall.
pub fn install(dir: &Path, msi: &MsiData) -> Result<(), String> {
    let package = dir.join(msi.package_entry.replace('/', "\\"));
    if !package.is_file() {
        return Err(format!(
            "The bundled MSI package is missing: {}",
            package.display()
        ));
    }
    let mut properties: Vec<String> = Vec::new();
    if let Some(transform) = &msi.transform_entry {
        let path = dir.join(transform);
        if path.is_file() {
            properties.push(format!("TRANSFORMS=\"{}\"", path.display()));
        }
    }

    let mut package = package;
    let mut repair_copy: Option<PathBuf> = None;
    if product_is_installed(&msi.product_code) {
        let repair_package = prepare_repair_package(&package, &msi.product_code)?;
        if repair_package != package {
            repair_copy = Some(repair_package.clone());
        }
        package = repair_package;
        properties.push("REINSTALL=ALL".to_string());
        properties.push("REINSTALLMODE=amus".to_string());
    }
    let properties = properties.join(" ");

    let log_dir = dir.join("_pusa");
    let _ = std::fs::create_dir_all(&log_dir);
    let log = log_dir.join("msi-install.log");

    let code = unsafe {
        MsiSetInternalUI(INSTALLUILEVEL_NONE, None);
        let _ = MsiEnableLogW(
            INSTALLLOGMODE_VERBOSE,
            &HSTRING::from(log.to_string_lossy().to_string()),
            0,
        );
        MsiInstallProductW(
            &HSTRING::from(package.to_string_lossy().to_string()),
            &HSTRING::from(properties),
        )
    };
    if let Some(copy) = repair_copy {
        if SUCCESS_CODES.contains(&code) {
            let _ = std::fs::remove_file(copy);
        }
    }
    if !SUCCESS_CODES.contains(&code) {
        return Err(format!(
            "Windows Installer failed with code {}.\nSee {}",
            code,
            log.display()
        ));
    }
    Ok(())
}

fn product_is_installed(product_code: &str) -> bool {
    if product_code.trim().is_empty() {
        return false;
    }
    let state = unsafe { MsiQueryProductStateW(&HSTRING::from(product_code)) };
    matches!(
        state,
        INSTALLSTATE_DEFAULT
            | INSTALLSTATE_LOCAL
            | INSTALLSTATE_SOURCE
            | INSTALLSTATE_INCOMPLETE
            | INSTALLSTATE_BROKEN
    )
}

/// If the installed product remembers a different package file name, put the
/// bundled package next to itself under that name and return the new path.
fn prepare_repair_package(
    package: &Path,
    product_code: &str,
) -> Result<PathBuf, String> {
    let Some(name) = registered_package_name(product_code) else {
        return Ok(package.to_path_buf());
    };
    if !is_safe_file_name(&name) {
        return Ok(package.to_path_buf());
    }
    let expected = package.with_file_name(&name);
    if expected == package {
        return Ok(expected);
    }
    if expected.is_file() {
        return Ok(expected);
    }
    std::fs::copy(package, &expected).map_err(|e| {
        format!(
            "Could not prepare the MSI package for repair ({}): {}",
            expected.display(),
            e
        )
    })?;
    Ok(expected)
}

/// Read `PackageName` (the file name of the package the product was installed
/// from) from the Windows Installer registration database.
fn registered_package_name(product_code: &str) -> Option<String> {
    let product = HSTRING::from(product_code);
    let mut capacity = 260u32;
    loop {
        let mut buffer = vec![0u16; capacity as usize];
        let mut length = capacity;
        let code = unsafe {
            MsiGetProductInfoW(
                &product,
                INSTALLPROPERTY_PACKAGENAME,
                PWSTR(buffer.as_mut_ptr()),
                Some(&mut length),
            )
        };
        if code == ERROR_SUCCESS.0 {
            let end = buffer
                .iter()
                .position(|&c| c == 0)
                .unwrap_or(buffer.len());
            let name = String::from_utf16_lossy(&buffer[..end]);
            return if name.trim().is_empty() {
                None
            } else {
                Some(name)
            };
        }
        if code == ERROR_MORE_DATA.0 && length > capacity {
            capacity = length;
            continue;
        }
        return None;
    }
}

fn is_safe_file_name(name: &str) -> bool {
    !name.is_empty()
        && name == name.trim_end_matches([' ', '.'])
        && name != "."
        && name != ".."
        && !name.contains(['\\', '/', ':'])
        && !name.chars().any(|c| c < ' ' || "<>\"|?*".contains(c))
}

#[cfg(test)]
mod tests {
    use super::is_safe_file_name;

    #[test]
    fn package_names_must_be_plain_file_names() {
        assert!(is_safe_file_name("app-1.2.3-x64.msi"));
        assert!(is_safe_file_name("DeckCraft.msi"));
        assert!(!is_safe_file_name(""));
        assert!(!is_safe_file_name("../evil.msi"));
        assert!(!is_safe_file_name(r"sub\evil.msi"));
        assert!(!is_safe_file_name("bad:name.msi"));
        assert!(!is_safe_file_name("trailing."));
    }
}

pub fn uninstall(manifest: &Manifest) {
    let Some(msi) = &manifest.msi else {
        return;
    };
    if msi.product_code.trim().is_empty() {
        return;
    }
    unsafe {
        MsiConfigureProductW(
            &HSTRING::from(msi.product_code.as_str()),
            INSTALLLEVEL_DEFAULT,
            INSTALLSTATE_ABSENT,
        );
    }
}
