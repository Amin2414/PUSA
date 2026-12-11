//! Startup maintenance for applications installed by PUSA.
//!
//! Uninstallers are standalone copies of the installer stub embedded in the
//! PUSA build that created them. When a later PUSA fixes uninstall behaviour,
//! applications installed from an older setup still carry the old uninstaller.
//! This module rewrites those files with the current stub while keeping the
//! original manifest, so Control Panel starts using the fixed cleanup code
//! without reinstalling anything.
//!
//! Only entries named `PUSA ...` are considered, and a file is rewritten only
//! when its trailer and manifest validate as a PUSA uninstaller for the folder
//! it lives in. Anything else is left untouched.

use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};

use pusa_shared::{
    build_package, read_trailer, split_package, write_trailer, InstallMode, Manifest, Trailer,
    FOOTER_LEN, STUB_CLEANUP_MARKER,
};
use winreg::enums::{HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE};
use winreg::RegKey;

use crate::core::{self, Log};
use crate::{icon_embed, setup};

const UNINSTALL_PATH: &str = r"Software\Microsoft\Windows\CurrentVersion\Uninstall";

/// Refresh every PUSA-managed uninstaller found in the registry.
///
/// Returns the number of files that were replaced.
pub fn refresh_uninstallers(log: &Log) -> usize {
    let mut repaired = 0usize;
    let mut denied = 0usize;
    for (hive, base) in [
        (HKEY_CURRENT_USER, UNINSTALL_PATH),
        (HKEY_LOCAL_MACHINE, UNINSTALL_PATH),
        (
            HKEY_LOCAL_MACHINE,
            r"Software\WOW6432Node\Microsoft\Windows\CurrentVersion\Uninstall",
        ),
    ] {
        let root = RegKey::predef(hive);
        let Ok(uninstall) = root.open_subkey(base) else {
            continue;
        };
        for key_name in uninstall.enum_keys().flatten() {
            if !key_name.to_lowercase().starts_with("pusa ") {
                continue;
            }
            let Ok(key) = uninstall.open_subkey(&key_name) else {
                continue;
            };
            let Ok(command) = key.get_value::<String, _>("UninstallString") else {
                continue;
            };
            let Some(exe) = uninstall_path(&command) else {
                continue;
            };
            let display = key_name.strip_prefix("PUSA ").unwrap_or(&key_name);
            match refresh_one(&exe) {
                Ok(true) => {
                    repaired += 1;
                    log(&format!(
                        "Refreshed the uninstaller for {} so it can close running files.",
                        display
                    ));
                }
                Ok(false) => {}
                Err(e) => {
                    if e.contains("Access is denied") || e.contains("os error 5") {
                        denied += 1;
                    }
                    log(&format!(
                        "WARNING: cannot refresh the uninstaller for {}: {}",
                        display, e
                    ));
                }
            }
        }
    }
    if repaired > 0 {
        log(&format!(
            "Updated {} installed uninstaller(s) to the current cleanup logic.",
            repaired
        ));
    }
    if denied > 0 {
        log("Run PUSA as administrator once to refresh the uninstallers installed under Program Files.");
    }
    repaired
}

/// Extract the executable path from a registry `UninstallString`, which may be
/// quoted and may carry arguments.
fn uninstall_path(command: &str) -> Option<PathBuf> {
    let command = command.trim();
    let path = if let Some(rest) = command.strip_prefix('"') {
        PathBuf::from(rest.split('"').next()?)
    } else {
        PathBuf::from(command.split_whitespace().next()?)
    };
    if !path
        .file_name()
        .map(|name| name.eq_ignore_ascii_case("Uninstall.exe"))
        .unwrap_or(false)
        || !path.is_file()
    {
        return None;
    }
    Some(path)
}

/// Rewrite one uninstaller when it still uses an older cleanup stub.
fn refresh_one(path: &Path) -> Result<bool, String> {
    let data = fs::read(path).map_err(|e| format!("cannot read {}: {}", path.display(), e))?;
    let (trailer, manifest_bytes, _) =
        split_package(&data).map_err(|e| format!("not a PUSA uninstaller: {}", e))?;
    let manifest: Manifest =
        serde_json::from_slice(manifest_bytes).map_err(|e| format!("bad manifest: {}", e))?;
    if manifest.mode != InstallMode::Uninstall {
        return Ok(false);
    }

    let dir = path
        .parent()
        .ok_or_else(|| "uninstaller has no parent folder".to_string())?;
    if let Some(expected) = manifest.install_dir_override.as_deref() {
        if !same_dir(Path::new(expected), dir) {
            return Ok(false);
        }
    }

    if stub_is_current(&data, trailer.stub_len as usize) {
        return Ok(false);
    }

    let stub = current_stub(dir, &manifest);
    let package = build_package(&stub, manifest_bytes, &[]);
    if package == data {
        return Ok(false);
    }
    fs::write(path, package).map_err(|e| format!("cannot write {}: {}", path.display(), e))?;
    Ok(true)
}

/// Replace the installer stub inside a setup extracted from a backup when it
/// predates the current cleanup logic, keeping the manifest and payload.
///
/// Setups are built when the backup is created, so a backup made by an older
/// PUSA still contains uninstallers that cannot close a running application.
/// Refreshing the setup before it runs means the installed program is fixed
/// straight away, including installs under `Program Files` that a non-elevated
/// PUSA could not rewrite afterwards.
///
/// The payload is copied through without being loaded, so very large setups do
/// not need extra memory.
pub fn refresh_setup_file(setup_path: &Path, work: &Path) -> Result<bool, String> {
    use std::io::{Read, Seek, SeekFrom};

    let mut file = fs::File::open(setup_path)
        .map_err(|e| format!("cannot read {}: {}", setup_path.display(), e))?;
    let total_len = file
        .metadata()
        .map_err(|e| format!("cannot inspect {}: {}", setup_path.display(), e))?
        .len();
    if total_len < FOOTER_LEN as u64 {
        return Ok(false);
    }

    let mut footer = [0u8; FOOTER_LEN];
    file.seek(SeekFrom::End(-(FOOTER_LEN as i64)))
        .and_then(|_| file.read_exact(&mut footer))
        .map_err(|e| format!("cannot read {}: {}", setup_path.display(), e))?;
    let Some(trailer) = read_trailer(&footer) else {
        return Ok(false);
    };
    if trailer.total_len() + FOOTER_LEN as u64 != total_len {
        return Ok(false);
    }

    let stub_len =
        usize::try_from(trailer.stub_len).map_err(|_| "setup stub is too large".to_string())?;
    let manifest_len = usize::try_from(trailer.manifest_len)
        .map_err(|_| "setup manifest is too large".to_string())?;
    let zip_len =
        usize::try_from(trailer.zip_len).map_err(|_| "setup payload is too large".to_string())?;
    if stub_len == 0
        || stub_len
            .checked_add(manifest_len)
            .and_then(|v| v.checked_add(zip_len))
            .and_then(|v| v.checked_add(FOOTER_LEN))
            != Some(total_len as usize)
    {
        return Ok(false);
    }

    let mut stub = vec![0u8; stub_len];
    file.seek(SeekFrom::Start(0))
        .and_then(|_| file.read_exact(&mut stub))
        .map_err(|e| format!("cannot read {}: {}", setup_path.display(), e))?;
    if stub
        .windows(STUB_CLEANUP_MARKER.len())
        .any(|window| window == STUB_CLEANUP_MARKER)
    {
        return Ok(false);
    }

    let mut manifest_bytes = vec![0u8; manifest_len];
    file.seek(SeekFrom::Start(stub_len as u64))
        .and_then(|_| file.read_exact(&mut manifest_bytes))
        .map_err(|e| format!("cannot read {}: {}", setup_path.display(), e))?;
    let manifest: Manifest =
        serde_json::from_slice(&manifest_bytes).map_err(|e| format!("bad manifest: {}", e))?;
    if manifest.mode != InstallMode::Install {
        return Ok(false);
    }

    // The old setup already carries the application icon, so it can be copied
    // onto the refreshed stub without touching the payload ZIP.
    let new_stub = icon_embed::with_application_icon(setup::stub_bytes(), setup_path, work)
        .unwrap_or_else(|_| setup::stub_bytes().to_vec());

    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let temp = setup_path.with_file_name(format!(
        ".pusa-refresh-{}-{}.tmp",
        std::process::id(),
        stamp
    ));
    let write_result = (|| -> Result<(), String> {
        let mut out = fs::File::create(&temp)
            .map_err(|e| format!("cannot create {}: {}", temp.display(), e))?;
        out.write_all(&new_stub)
            .map_err(|e| format!("cannot write {}: {}", temp.display(), e))?;
        file.seek(SeekFrom::Start(stub_len as u64))
            .map_err(|e| format!("cannot read {}: {}", setup_path.display(), e))?;
        std::io::copy(
            &mut (&mut file).take((manifest_len + zip_len) as u64),
            &mut out,
        )
        .map_err(|e| format!("cannot copy {}: {}", setup_path.display(), e))?;
        let mut tail = Vec::with_capacity(FOOTER_LEN);
        write_trailer(
            &mut tail,
            &Trailer {
                stub_len: new_stub.len() as u64,
                ..trailer
            },
        );
        out.write_all(&tail)
            .map_err(|e| format!("cannot write {}: {}", temp.display(), e))?;
        out.sync_all()
            .map_err(|e| format!("cannot write {}: {}", temp.display(), e))
    })();
    if let Err(e) = write_result {
        drop(file);
        let _ = fs::remove_file(&temp);
        return Err(e);
    }
    drop(file);
    fs::remove_file(setup_path)
        .map_err(|e| format!("cannot replace {}: {}", setup_path.display(), e))?;
    fs::rename(&temp, setup_path).map_err(|e| {
        let _ = fs::remove_file(&temp);
        format!("cannot write {}: {}", setup_path.display(), e)
    })?;
    Ok(true)
}

/// True when the stub section already contains the current cleanup revision.
fn stub_is_current(data: &[u8], stub_len: usize) -> bool {
    stub_len <= data.len()
        && data[..stub_len]
            .windows(STUB_CLEANUP_MARKER.len())
            .any(|window| window == STUB_CLEANUP_MARKER)
}

/// Build the current stub with the application icon when it is available, so
/// Apps & features keeps showing the captured app's icon.
fn current_stub(dir: &Path, manifest: &Manifest) -> Vec<u8> {
    let source = [manifest.icon_rel.as_str(), manifest.exe_rel.as_str()]
        .into_iter()
        .filter(|rel| !rel.trim().is_empty())
        .map(|rel| dir.join(rel))
        .find(|candidate| candidate.is_file());
    if let Some(source) = source {
        let work = core::workflow_dir("uninstallers");
        if let Ok(stub) = icon_embed::with_application_icon(setup::stub_bytes(), &source, &work) {
            return stub;
        }
    }
    setup::stub_bytes().to_vec()
}

fn same_dir(left: &Path, right: &Path) -> bool {
    let normalise = |path: &Path| {
        fs::canonicalize(path)
            .unwrap_or_else(|_| path.to_path_buf())
            .to_string_lossy()
            .trim_end_matches(['\\', '/'])
            .to_lowercase()
    };
    normalise(left) == normalise(right)
}

#[cfg(test)]
mod tests {
    use super::{refresh_setup_file, stub_is_current, uninstall_path};
    use pusa_shared::{build_package, split_package, Manifest};

    #[test]
    fn parses_quoted_and_plain_uninstall_commands() {
        let dir = std::env::temp_dir().join(format!("pusa-maint-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let exe = dir.join("Uninstall.exe");
        std::fs::write(&exe, b"MZ").unwrap();
        let quoted = format!("\"{}\" /S", exe.display());
        assert_eq!(uninstall_path(&quoted), Some(exe.clone()));
        assert_eq!(uninstall_path(&exe.to_string_lossy()), Some(exe.clone()));
        let other = dir.join("Other.exe");
        assert_eq!(uninstall_path(&format!("\"{}\"", other.display())), None);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn refreshes_old_setups_and_keeps_their_manifest_and_payload() {
        let dir = std::env::temp_dir().join(format!("pusa-maint-setup-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let manifest = Manifest {
            app_name: "Probe".to_string(),
            publisher: "Test".to_string(),
            version: "1.0".to_string(),
            ..Default::default()
        };
        let manifest_bytes = serde_json::to_vec(&manifest).unwrap();
        let payload = b"payload".as_slice();
        let old = build_package(b"PUSA-OLD-STUB", &manifest_bytes, payload);
        let setup = dir.join("app-0001.exe");
        std::fs::write(&setup, &old).unwrap();

        assert!(refresh_setup_file(&setup, &dir).unwrap());
        let data = std::fs::read(&setup).unwrap();
        let (trailer, kept_manifest, kept_payload) = split_package(&data).unwrap();
        assert_eq!(kept_manifest, &manifest_bytes[..]);
        assert_eq!(kept_payload, payload);
        assert!(stub_is_current(&data, trailer.stub_len as usize));
        // A refreshed setup is left alone on the next pass.
        assert!(!refresh_setup_file(&setup, &dir).unwrap());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
