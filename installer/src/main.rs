//! Rust setup runtime. A PUSA setup is this executable followed by a JSON
//! manifest and a ZIP payload (see `pusa-shared`). It performs install,
//! uninstall and cleanup without calling any external tools.

#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

mod envvars;
mod firewall;
mod msi;
mod registry;
mod services;
mod shortcuts;
mod tasks;
mod trace;
mod ui;
mod util;

use std::fs;
use std::io::{Cursor, Write};
use std::path::{Path, PathBuf};

use pusa_shared::{build_package, read_trailer, split_package, InstallMode, Manifest};

// Keep this marker in the stub's code/data. PUSA uses it to recognise an
// uninstaller that already contains the current cleanup logic.
#[used]
static CLEANUP_MARKER: [u8; 16] = *pusa_shared::STUB_CLEANUP_MARKER;

fn main() {
    // Keep the revision marker in the released stub so PUSA can recognise it.
    let _ = std::hint::black_box(&CLEANUP_MARKER);
    trace::install_panic_hook();
    let code = run();
    trace::log(&format!("setup finished with exit code {code}"));
    std::process::exit(code);
}

fn run() -> i32 {
    trace::start();
    let args: Vec<String> = std::env::args().collect();

    // `--purge <dir>` runs from a temporary copy so the install directory can
    // be removed even while the original uninstaller is still shutting down.
    if let Some(pos) = args.iter().position(|a| a == "--purge") {
        let dir = args.get(pos + 1).cloned().unwrap_or_default();
        let silent = silent_setup(&args);
        let mut purged = false;
        if !dir.is_empty() {
            purged = util::purge_dir(Path::new(&dir));
            if !purged {
                // Put the uninstaller entry back so the application does not
                // vanish from Apps & features while its files are still there.
                restore_uninstaller(Path::new(&dir));
                let text = format!(
                    "The files in\n{}\ncould not be removed completely.\n\nClose the application (and any files it has open) and run the uninstaller again.",
                    dir
                );
                if silent {
                    eprintln!("PUSA setup: {text}");
                } else {
                    ui::error(&text);
                }
            }
        }
        if let Some(pos) = args.iter().position(|a| a == "--purge-self") {
            if let Some(p) = args.get(pos + 1) {
                util::delete_self_later(Path::new(p));
            }
        } else {
            util::delete_self_later(&std::env::current_exe().unwrap_or_default());
        }
        return if purged || dir.is_empty() { 0 } else { 1 };
    }

    let self_path = std::env::current_exe().unwrap_or_default();
    let data = match fs::read(&self_path) {
        Ok(d) => d,
        Err(e) => {
            report(
                silent_setup(&args),
                &format!("Cannot read the setup file:\n{}", e),
            );
            return 1;
        }
    };
    trace::log(&format!("read {} bytes from the setup file", data.len()));
    let (_, manifest_bytes, zip_bytes) = match split_package(&data) {
        Ok(v) => v,
        Err(e) => {
            report(silent_setup(&args), &format!("Invalid setup file:\n{}", e));
            return 1;
        }
    };
    trace::log(&format!(
        "payload found: {} bytes of manifest, {} bytes of archive",
        manifest_bytes.len(),
        zip_bytes.len()
    ));
    let manifest: Manifest = match serde_json::from_slice(manifest_bytes) {
        Ok(m) => m,
        Err(e) => {
            report(
                silent_setup(&args),
                &format!("Invalid setup manifest:\n{}", e),
            );
            return 1;
        }
    };
    trace::log(&format!(
        "manifest: app '{}' version '{}' mode {} administrator {} default folder {}",
        manifest.app_name,
        manifest.version,
        match manifest.mode {
            InstallMode::Install => "install",
            InstallMode::Uninstall => "uninstall",
        },
        if manifest.admin {
            "required"
        } else {
            "not required"
        },
        manifest.default_install_dir().display()
    ));

    let silent = silent_setup(&args);
    let dir_arg = args.iter().find_map(|a| {
        a.strip_prefix("/D=")
            .or_else(|| a.strip_prefix("--dir="))
            .map(str::to_string)
    });
    let already_elevated = args.iter().any(|a| a == "--elevated");
    trace::log(&format!(
        "run: {} setup, {} folder, {}",
        if silent { "silent" } else { "interactive" },
        dir_arg.clone().unwrap_or_else(|| "<default>".to_string()),
        if already_elevated {
            "already elevated"
        } else {
            "not elevated"
        }
    ));

    ui::com_init();

    if manifest.admin && !util::is_elevated() {
        if already_elevated {
            report(
                silent,
                "Administrator rights are required, but the setup did not receive them.",
            );
            return 1;
        }
        return match util::relaunch_elevated(&args) {
            Ok(()) => 0,
            Err(e) => {
                report(silent, &e);
                1
            }
        };
    }

    let result = match manifest.mode {
        InstallMode::Install => install(&manifest, zip_bytes, silent, dir_arg, already_elevated),
        InstallMode::Uninstall => uninstall(&manifest, silent, already_elevated),
    };

    match result {
        Ok(()) => 0,
        Err(e) => {
            report(silent, &e);
            1
        }
    }
}

fn silent_setup(args: &[String]) -> bool {
    args.iter()
        .any(|a| a.eq_ignore_ascii_case("/S") || a.eq_ignore_ascii_case("--silent"))
}

/// Errors go to stderr in silent mode so unattended runs never block on a
/// message box. Every error also lands in `%TEMP%\PUSA_Setup.log`, which is the
/// only trace left behind when the setup runs on a machine whose dialogs are
/// suppressed.
fn report(silent: bool, text: &str) {
    trace::log(&format!("error: {text}"));
    if silent {
        eprintln!("PUSA setup: {text}");
    } else {
        ui::error(text);
    }
}

/// Folder the interactive picker opens in. Setups always offer Program Files
/// first, independent of the location the application was captured from.
fn default_location() -> PathBuf {
    for var in ["ProgramW6432", "ProgramFiles"] {
        if let Ok(value) = std::env::var(var) {
            if !value.trim().is_empty() {
                return PathBuf::from(value);
            }
        }
    }
    PathBuf::from(r"C:\Program Files")
}

fn under_program_files(dir: &Path) -> bool {
    let target = dir
        .to_string_lossy()
        .trim_end_matches(['\\', '/'])
        .to_lowercase();
    for var in ["ProgramW6432", "ProgramFiles", "ProgramFiles(x86)"] {
        if let Ok(base) = std::env::var(var) {
            let base = base.trim_end_matches(['\\', '/']).to_lowercase();
            if !base.is_empty() && (target == base || target.starts_with(&(base.clone() + "\\"))) {
                return true;
            }
        }
    }
    false
}

/// Re-run the setup elevated with the chosen folder passed as `/D=`, so the
/// picker is not shown twice and the auto-subfolder rule is not applied again.
fn relaunch_elevated_for(dir: &Path) -> Result<(), String> {
    let mut args: Vec<String> = std::env::args().collect();
    args.retain(|a| {
        !a.starts_with("/D=") && !a.starts_with("--dir=") && a.as_str() != "--elevated"
    });
    args.push(format!("/D={}", dir.display()));
    util::relaunch_elevated(&args)
}

fn install(
    manifest: &Manifest,
    zip_bytes: &[u8],
    silent: bool,
    dir_arg: Option<String>,
    already_elevated: bool,
) -> Result<(), String> {
    let explicit_dir = dir_arg
        .map(PathBuf::from)
        .filter(|p| !p.as_os_str().is_empty());
    let mut dir = explicit_dir
        .clone()
        .unwrap_or_else(|| manifest.default_install_dir());

    // Interactive installs first confirm the default location
    // (`C:\Program Files\<App>`). OK accepts it; the second button opens the
    // folder picker to choose another location. The selected location always
    // gets PUSA's own app subfolder, so uninstalling cannot delete unrelated
    // user files.
    if !silent && explicit_dir.is_none() {
        let location = default_location();
        let default_dir = location.join(app_subfolder(&manifest.app_name));

        match ui::choose_install_location(&manifest.app_name, &default_dir)? {
            ui::LocationChoice::Default => {
                trace::log("location dialog: accepted the default folder");
                dir = default_dir;
            }
            ui::LocationChoice::Change => {
                trace::log("location dialog: choose a different folder");
                let mut base = location.clone();
                let mut attempts = 0;
                loop {
                    match ui::pick_folder(
                        &base,
                        &format!("Choose a location for {}", manifest.app_name),
                    )? {
                        Some(chosen) => {
                            let target = chosen.join(app_subfolder(&manifest.app_name));
                            trace::log(&format!("folder picker: {}", target.display()));
                            if util::is_protected_dir(&target) {
                                attempts += 1;
                                ui::error(&format!(
                                    "Please choose a different location.\n\n{} would be created inside a Windows or user folder.",
                                    target.display()
                                ));
                                if attempts >= 5 {
                                    return Err(
                                        "No valid install location was selected.".to_string()
                                    );
                                }
                                base = location.clone();
                                continue;
                            }
                            dir = target;
                            break;
                        }
                        None => return Ok(()),
                    }
                }
            }
            ui::LocationChoice::Cancel => return Ok(()),
        }

        // Installing under Program Files needs administrator rights even for
        // an otherwise per-user package. Relaunch elevated with the chosen
        // folder so the default works and the picker is not shown twice.
        if under_program_files(&dir) && !util::is_elevated() {
            if already_elevated {
                return Err(
                    "Administrator rights are required to install into Program Files, but they were not granted."
                        .to_string(),
                );
            }
            trace::log(&format!(
                "asking for administrator rights to install into {}",
                dir.display()
            ));
            return relaunch_elevated_for(&dir);
        }
    }

    if util::is_protected_dir(&dir) {
        return Err(format!(
            "Refusing to install into a protected folder:\n{}\n\nChoose a dedicated application folder.",
            dir.display()
        ));
    }

    let progress = ui::Progress::start(&manifest.app_name, silent);
    progress.set_line(&format!("Installing to {}", dir.display()));
    trace::log(&format!("installing to {}", dir.display()));
    util::create_dir_all(&dir)?;

    // Updating over an existing installation: close the running application
    // (and its helpers) so the new files can replace the old ones. PUSA's own
    // updater launches this setup and then exits, but a user can also run the
    // new setup manually while the old version is still open.
    if dir.join("Uninstall.exe").is_file() {
        trace::log("existing installation found; closing running processes");
        progress.set_line("Closing the running application...");
        util::terminate_processes_in(&dir);
        std::thread::sleep(std::time::Duration::from_millis(350));
    }

    // Captured registry data, task XML and env values contain absolute paths
    // from the capture machine; retarget them when installing into a folder
    // the user picked instead of the recorded default.
    let original_dir = manifest.default_install_dir();

    progress.set_line("Extracting files...");
    trace::log("step: extracting files");
    extract_zip(zip_bytes, &dir, &progress)?;

    if let Some(msi) = &manifest.msi {
        progress.set_line("Running Windows Installer...");
        trace::log("step: running Windows Installer");
        msi::install(&dir, msi)?;
    } else {
        progress.set_line("Writing registry entries...");
        trace::log("step: writing registry entries");
        registry::apply(&manifest.reg_keys, &dir, &original_dir)?;

        progress.set_line("Registering services and drivers...");
        trace::log("step: registering services and drivers");
        services::install(manifest, &dir)?;
    }

    progress.set_line("Applying environment variables...");
    trace::log("step: applying environment variables");
    envvars::apply(&manifest.env, &dir);

    progress.set_line("Restoring scheduled tasks...");
    trace::log("step: restoring scheduled tasks");
    tasks::install(manifest, &dir)?;

    progress.set_line("Restoring firewall rules...");
    trace::log("step: restoring firewall rules");
    firewall::install(manifest, &dir)?;

    progress.set_line("Creating shortcuts...");
    trace::log("step: creating shortcuts");
    shortcuts::create(manifest, &dir)?;

    progress.set_line("Writing uninstaller...");
    trace::log("step: writing uninstaller");
    registry::write_uninstall_entry(manifest, &dir)?;
    write_uninstaller(manifest, &dir)?;

    progress.finish();
    trace::log("install complete");
    if !silent {
        ui::info(&format!(
            "{} has been installed to:\n{}",
            manifest.app_name,
            dir.display()
        ));
    }
    Ok(())
}

fn uninstall(manifest: &Manifest, silent: bool, already_elevated: bool) -> Result<(), String> {
    let dir = manifest
        .install_dir_override
        .as_deref()
        .map(PathBuf::from)
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| manifest.default_install_dir());
    trace::log(&format!("uninstalling from {}", dir.display()));

    if util::is_protected_dir(&dir) {
        return Err(format!(
            "Refusing to uninstall from a protected folder:\n{}\n\nThis setup was installed into a Windows or user folder; its files were left untouched.",
            dir.display()
        ));
    }

    // A per-user package may have been installed into Program Files through the
    // interactive default. Removing it needs administrator rights even though
    // the captured package itself did not ask for them at install time.
    if util::needs_admin(&dir) && !util::is_elevated() {
        if already_elevated {
            return Err(format!(
                "Administrator rights are required to remove:\n{}\n\nRight-click Uninstall.exe and choose \"Run as administrator\".",
                dir.display()
            ));
        }
        let args: Vec<String> = std::env::args().collect();
        return util::relaunch_elevated(&args);
    }

    if !silent
        && !ui::confirm(&format!(
            "Uninstall {} from:\n{}?",
            manifest.app_name,
            dir.display()
        ))
    {
        return Ok(());
    }

    let progress = ui::Progress::start(&format!("Uninstalling {}", manifest.app_name), silent);
    progress.set_line("Removing services...");
    services::uninstall(manifest);
    progress.set_line("Removing scheduled tasks...");
    tasks::uninstall(manifest);
    progress.set_line("Removing firewall rules...");
    firewall::uninstall(manifest);
    progress.set_line("Cleaning environment variables...");
    envvars::remove(&manifest.env, &dir);
    progress.set_line("Removing shortcuts...");
    shortcuts::remove(manifest, &dir);
    progress.set_line("Removing registry entries...");
    registry::remove_uninstall_entry(manifest);
    if manifest.msi.is_some() {
        progress.set_line("Uninstalling Windows Installer package...");
        msi::uninstall(manifest);
    }
    progress.finish();

    // Let a temporary copy delete the install directory, including this exe.
    util::spawn_purge(&dir, silent)?;
    trace::log("uninstall complete");
    Ok(())
}

/// Called by the temporary cleanup copy when the folder could not be removed.
/// Restores the uninstaller file and the Apps & features entry so the user can
/// close the application and retry instead of being left with an orphan folder.
fn restore_uninstaller(dir: &Path) {
    let self_path = std::env::current_exe().unwrap_or_default();
    let marker = dir.join("Uninstall.exe");
    if !marker.is_file() {
        let _ = fs::copy(&self_path, &marker);
    }
    if !marker.is_file() {
        return;
    }
    let Ok(data) = fs::read(&self_path) else {
        return;
    };
    let Ok((_, manifest_bytes, _)) = split_package(&data) else {
        return;
    };
    let Ok(manifest) = serde_json::from_slice::<Manifest>(manifest_bytes) else {
        return;
    };
    if manifest.mode != InstallMode::Uninstall {
        return;
    }
    let _ = shortcuts::create(&manifest, dir);
    let _ = registry::write_uninstall_entry(&manifest, dir);
}

fn extract_zip(zip_bytes: &[u8], dir: &Path, progress: &ui::Progress) -> Result<(), String> {
    let mut archive = zip::ZipArchive::new(Cursor::new(zip_bytes))
        .map_err(|e| format!("Cannot read embedded payload: {}", e))?;
    let total = archive.len() as u64;
    progress.set_total(total);

    for i in 0..archive.len() {
        let mut entry = archive
            .by_index(i)
            .map_err(|e| format!("Payload entry {} unreadable: {}", i, e))?;
        let rel = entry
            .enclosed_name()
            .ok_or_else(|| format!("Illegal payload path: {}", entry.name()))?;
        let out = dir.join(&rel);
        if entry.is_dir() {
            util::create_dir_all(&out)?;
        } else {
            if let Some(parent) = out.parent() {
                util::create_dir_all(parent)?;
            }
            let mut file = fs::File::create(&out)
                .map_err(|e| format!("Cannot create {}: {}", out.display(), e))?;
            std::io::copy(&mut entry, &mut file)
                .map_err(|e| format!("Cannot write {}: {}", out.display(), e))?;
            let _ = file.flush();
        }
        progress.set_done(i as u64 + 1, total);
    }
    Ok(())
}

fn write_uninstaller(manifest: &Manifest, dir: &Path) -> Result<(), String> {
    let self_path = std::env::current_exe().unwrap_or_default();
    let data =
        fs::read(&self_path).map_err(|e| format!("Cannot read setup for uninstaller: {}", e))?;
    let trailer = read_trailer(&data).ok_or_else(|| "Setup trailer missing".to_string())?;
    let stub_len = trailer.stub_len as usize;
    if stub_len == 0 || stub_len > data.len() {
        return Err("Corrupt setup trailer".to_string());
    }
    let stub = &data[..stub_len];

    let mut un = manifest.clone();
    un.mode = InstallMode::Uninstall;
    un.install_dir_override = Some(dir.to_string_lossy().to_string());
    un.reg_keys.clear();
    let json = serde_json::to_vec(&un)
        .map_err(|e| format!("Cannot serialise uninstaller manifest: {}", e))?;
    let package = build_package(stub, &json, &[]);
    let target = dir.join("Uninstall.exe");
    fs::write(&target, package).map_err(|e| format!("Cannot write {}: {}", target.display(), e))?;
    Ok(())
}

/// Folder name the interactive setup creates inside the location the user
/// picks. Invalid filename characters are stripped, so `app_name` always maps
/// to a single, safe subfolder.
fn app_subfolder(app_name: &str) -> String {
    shortcuts::sanitize(app_name)
}

#[cfg(test)]
mod tests {
    use super::app_subfolder;

    #[test]
    fn app_folder_is_sanitized() {
        assert_eq!(app_subfolder("FileZilla 3.71.1"), "FileZilla 3.71.1");
        assert_eq!(app_subfolder(r"My/App: X"), "MyApp X");
        assert_eq!(app_subfolder("..."), "Application");
        assert_eq!(app_subfolder("  .hidden. "), "hidden");
    }
}
