//! Rust setup runtime. A PUSA setup is this executable followed by a JSON
//! manifest and a ZIP payload (see `pusa-shared`). It performs install,
//! uninstall and cleanup without calling any external tools.

#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

mod envvars;
mod existing;
mod firewall;
mod msi;
mod registry;
mod services;
mod shortcuts;
mod store;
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
    let _ = PROFILE_DIRS.set(ProfileDirs::from_args(&args));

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
    let data_only = args
        .iter()
        .any(|a| a.eq_ignore_ascii_case("--data-only") || a.eq_ignore_ascii_case("/DataOnly"));
    let allow_downgrade = args.iter().any(|a| {
        a.eq_ignore_ascii_case("--allow-downgrade") || a.eq_ignore_ascii_case("/AllowDowngrade")
    });
    let relaunch = args.iter().any(|a| a == "--relaunch");
    let dir_arg = args.iter().find_map(|a| {
        a.strip_prefix("/D=")
            .or_else(|| a.strip_prefix("--dir="))
            .map(str::to_string)
    });
    let already_elevated = args.iter().any(|a| a == "--elevated");
    trace::log(&format!(
        "run: {} setup, {} folder, {}, {}{}",
        if silent { "silent" } else { "interactive" },
        dir_arg.clone().unwrap_or_else(|| "<default>".to_string()),
        if already_elevated {
            "already elevated"
        } else {
            "not elevated"
        },
        if data_only { "data-only, " } else { "" },
        if allow_downgrade {
            "downgrade allowed"
        } else {
            "downgrades refused"
        }
    ));

    if data_only && manifest.mode != InstallMode::Install {
        report(
            silent,
            "Data-only mode can only be used with an install setup, not an uninstaller.",
        );
        return 1;
    }

    ui::com_init();

    if manifest.admin && !data_only && !util::is_elevated() {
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
        InstallMode::Install if data_only => {
            install_data_only(&manifest, zip_bytes, silent, dir_arg)
        }
        InstallMode::Install => install(
            &manifest,
            zip_bytes,
            silent,
            dir_arg,
            already_elevated,
            relaunch,
            allow_downgrade,
        ),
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
    relaunch: bool,
    allow_downgrade: bool,
) -> Result<(), String> {
    let store_mode = manifest.store.is_some();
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
    // user files. Store setups only need a small per-user management folder for
    // the uninstaller and never ask for a program location.
    if !store_mode && !silent && explicit_dir.is_none() {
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

    // Earlier we checked only for PUSA's own Uninstall.exe marker. The
    // application may instead be installed officially (or by a previous PUSA
    // version using the original identity). Detect it through Windows'
    // Uninstall/App Paths registration before touching any files: a second
    // copy in another folder would conflict with its updater, and restoring an
    // older capture over a newer installation would silently downgrade it.
    let mut overwrite_existing = dir.join("Uninstall.exe").is_file();
    if !store_mode && manifest.msi.is_none() {
        if let Some(found) = existing::find_existing_install(manifest) {
            let target_has_app = !manifest.exe_rel.trim().is_empty()
                && dir
                    .join(manifest.exe_rel.trim().replace('/', "\\"))
                    .is_file();
            let existing_dir = found.install_dir.as_ref();
            let existing_dir_is_dir = existing_dir.map_or(false, |folder| folder.is_dir());
            let same_folder = existing_dir.map_or(false, |folder| {
                existing_dir_is_dir && util::same_dir(folder, &dir)
            }) || (existing_dir.is_none() && target_has_app);
            if same_folder {
                overwrite_existing = true;
                if let Some(std::cmp::Ordering::Less) =
                    existing::compare_versions(&manifest.version, &found.version)
                {
                    let text = format!(
                        "{} {} is already installed in this folder, which is newer than the version in this setup ({}).\n\nRestoring the older version can downgrade the application and damage its data.\n\nRun the setup with --allow-downgrade (or /AllowDowngrade) to restore the older version anyway.",
                        found.display_name, found.version, manifest.version
                    );
                    if allow_downgrade {
                        trace::log(&format!(
                            "downgrade allowed by command line: {} {} -> {}",
                            found.display_name, found.version, manifest.version
                        ));
                    } else if silent {
                        trace::log(&format!(
                            "refused downgrade in silent mode: {} {} -> {}",
                            found.display_name, found.version, manifest.version
                        ));
                        return Err(text);
                    } else {
                        trace::log(&format!(
                            "interactive downgrade confirmation: {} {} -> {}",
                            found.display_name, found.version, manifest.version
                        ));
                        let question = format!(
                            "{}\n\nRestore the older version anyway? The recommended answer is No.",
                            text.replace(
                                "\n\nRun the setup with --allow-downgrade (or /AllowDowngrade) to restore the older version anyway.",
                                ""
                            )
                        );
                        if !ui::confirm_default_no(&question) {
                            trace::log("downgrade declined by the user");
                            return Ok(());
                        }
                    }
                }
            } else if let Some(folder) = existing_dir {
                if existing_dir_is_dir {
                    let text = format!(
                        "{} is already installed in a different folder:\n{}\n\nThis setup would restore it to:\n{}\n\nPUSA will not create a second copy or take over the other installation's uninstall/update registration. Uninstall or move the existing installation first, or restore it to the folder shown above.",
                        found.display_name,
                        folder.display(),
                        dir.display()
                    );
                    trace::log(&format!(
                        "existing installation conflict: installed at {}, requested {}",
                        folder.display(),
                        dir.display()
                    ));
                    return Err(text);
                }
                trace::log(&format!(
                    "ignoring stale uninstall registration for {} (folder no longer exists: {})",
                    found.display_name,
                    folder.display()
                ));
            } else if !target_has_app {
                let text = format!(
                    "An existing installation of {} was found, but its install folder could not be determined.\n\nPUSA will not create a second copy or overwrite its uninstall/update registration. Uninstall the existing installation first, or reinstall it in the folder where you want to restore it.",
                    found.display_name
                );
                trace::log(&format!(
                    "existing installation conflict: folder unknown for {}",
                    found.display_name
                ));
                return Err(text);
            }
        }
    }

    let progress = ui::Progress::start(&manifest.app_name, silent);
    if let Some(store) = &manifest.store {
        store::install_store(manifest, store, silent, &progress)?;
        progress.set_line("Restoring captured data...");
    } else {
        progress.set_line(&format!("Installing to {}", dir.display()));
    }
    trace::log(&format!("installing to {}", dir.display()));
    util::create_dir_all(&dir)?;

    // Updating over an existing installation: close the running application
    // (and its helpers) so the new files can replace the old ones. PUSA's own
    // updater launches this setup and then exits, but a user can also run the
    // new setup manually while the old version is still open.
    if overwrite_existing {
        trace::log("existing installation found; closing running processes");
        progress.set_line("Closing the running application...");
        util::terminate_processes_in(&dir);
        std::thread::sleep(std::time::Duration::from_millis(350));
    }

    // Captured registry data, task XML and env values contain absolute paths
    // from the capture machine; retarget them when installing into a folder
    // the user picked instead of the recorded default.
    let original_dir = manifest.default_install_dir();

    if let Some(store) = &manifest.store {
        if zip_has_store_package_data(zip_bytes, &store.package_family_name) {
            progress.set_line("Closing the app and restoring captured data...");
            trace::log("step: clearing existing Microsoft Store package data before restore");
            store::terminate_package_processes(&store.package_family_name);
            std::thread::sleep(std::time::Duration::from_millis(300));
            store::clear_package_data(&store.package_family_name)?;
        } else {
            trace::log(
                "setup payload has no captured package data; existing app data is left in place",
            );
        }
    }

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
        // Store setups restore per-user package keys; their captured values do
        // not point at the small PUSA management folder, so do not retarget.
        let registry_original = if store_mode {
            dir.as_path()
        } else {
            original_dir.as_path()
        };
        registry::apply(&manifest.reg_keys, &dir, registry_original)?;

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
    if relaunch {
        relaunch_installed(manifest, &dir);
    }
    if !silent {
        if manifest.store.is_some() {
            ui::info(&format!(
                "{} has been installed from Microsoft Store.\n\nCaptured app data and registry settings were restored.",
                manifest.app_name
            ));
        } else {
            ui::info(&format!(
                "{} has been installed to:\n{}",
                manifest.app_name,
                dir.display()
            ));
        }
    }
    Ok(())
}

/// Restore captured AppData and per-user settings over an already-installed
/// classic application without touching program files, shortcuts, services,
/// tasks, firewall rules, environment variables or uninstall/update entries.
/// Runs without administrator rights, so it never triggers an elevation
/// prompt even when the captured setup normally asks for one.
fn install_data_only(
    manifest: &Manifest,
    zip_bytes: &[u8],
    silent: bool,
    dir_arg: Option<String>,
) -> Result<(), String> {
    if manifest.store.is_some() {
        return Err(
            "Data-only mode is only for classic desktop programs. Microsoft Store setups already restore only captured app data and user settings."
                .to_string(),
        );
    }
    if manifest.msi.is_some() {
        return Err(
            "Data-only mode is not available for Windows Installer packages. Install the official program first; setups built from its cached MSI reinstall it directly."
                .to_string(),
        );
    }
    let found = existing::find_existing_install(manifest).ok_or_else(|| {
        format!(
            "No existing installation of {} was found.\n\nData-only mode restores captured data over an installed program and does not install program files. Install the official application first.",
            manifest.app_name
        )
    })?;
    let install_dir = found
        .install_dir
        .clone()
        .filter(|folder| folder.is_dir())
        .ok_or_else(|| {
            format!(
                "An existing installation of {} was found, but its install folder could not be determined or no longer exists.\n\nData-only mode only restores data and will not install program files.",
                manifest.app_name
            )
        })?;
    if let Some(explicit) = dir_arg {
        let requested = PathBuf::from(explicit);
        if !util::same_dir(&requested, &install_dir) {
            return Err(format!(
                "Data-only mode restores data into the existing installation at:\n{}\n\nIt will not install program files into:\n{}",
                install_dir.display(),
                requested.display()
            ));
        }
    }
    trace::log(&format!(
        "data-only restore into existing installation {} ({})",
        install_dir.display(),
        found.display_name
    ));

    if !silent {
        let question = format!(
            "Restore captured app data and per-user settings for {}?\n\nExisting installation:\n{}\n\nProgram files, shortcuts, services and the app's uninstall/update registration are left unchanged.",
            manifest.app_name,
            install_dir.display()
        );
        if !ui::confirm_default_no(&question) {
            trace::log("data-only restore cancelled by the user");
            return Ok(());
        }
    }

    let progress =
        ui::Progress::start(&format!("Restoring data for {}", manifest.app_name), silent);
    progress.set_line("Closing running processes...");
    util::terminate_processes_in(&install_dir);
    std::thread::sleep(std::time::Duration::from_millis(300));

    progress.set_line("Restoring captured AppData...");
    let data_files = extract_data_only(zip_bytes, &progress)?;

    progress.set_line("Restoring per-user registry settings...");
    let original_dir = manifest.default_install_dir();
    let applied_keys = registry::apply_per_user(&manifest.reg_keys, &install_dir, &original_dir)?;
    progress.finish();
    trace::log(&format!(
        "data-only restore complete: {} AppData file(s), {} registry key(s); program files and uninstall entry untouched",
        data_files, applied_keys
    ));
    if data_files == 0 && applied_keys == 0 {
        return Err(
            "This setup contains no captured AppData or per-user registry settings to restore."
                .to_string(),
        );
    }
    if !silent {
        ui::info(&format!(
            "Restored captured app data and per-user settings for {}.\n\nExisting installation left unchanged:\n{}",
            manifest.app_name,
            install_dir.display()
        ));
    }
    Ok(())
}

/// Launch the freshly installed application again after an update. Only used
/// when PUSA's updater passes `--relaunch`; interactive installs and
/// uninstallers never start the application on their own.
fn relaunch_installed(manifest: &Manifest, dir: &Path) {
    let rel = manifest.exe_rel.trim().trim_start_matches(['\\', '/']);
    if rel.is_empty() {
        trace::log("relaunch skipped: manifest has no main executable");
        return;
    }
    let exe = dir.join(rel);
    if !exe.is_file() {
        trace::log(&format!(
            "relaunch skipped: {} does not exist",
            exe.display()
        ));
        return;
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const DETACHED_PROCESS: u32 = 0x0000_0008;
        match std::process::Command::new(&exe)
            .current_dir(dir)
            .creation_flags(DETACHED_PROCESS)
            .spawn()
        {
            Ok(_) => trace::log(&format!("relaunched {}", exe.display())),
            Err(e) => trace::log(&format!("relaunch failed for {}: {}", exe.display(), e)),
        }
    }
    #[cfg(not(windows))]
    {
        let _ = exe;
    }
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

    let confirm_text = if manifest.store.is_some() {
        format!(
            "Remove the PUSA setup for {}?\n\nCaptured app data and registry settings will be removed. The Microsoft Store app itself is left installed.",
            manifest.app_name
        )
    } else {
        format!("Uninstall {} from:\n{}?", manifest.app_name, dir.display())
    };
    if !silent && !ui::confirm(&confirm_text) {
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
    if let Some(store) = &manifest.store {
        progress.set_line("Removing restored app data...");
        store::remove_package_data(&store.package_family_name)?;
        progress.set_line("Removing restored registry settings...");
        registry::remove_captured_keys(&manifest.reg_keys);
    }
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
    let mut appdata_files = 0u64;

    for i in 0..archive.len() {
        let mut entry = archive
            .by_index(i)
            .map_err(|e| format!("Payload entry {} unreadable: {}", i, e))?;
        let rel = entry
            .enclosed_name()
            .ok_or_else(|| format!("Illegal payload path: {}", entry.name()))?;
        let appdata = appdata_parts(&rel);
        if entry.is_dir() && appdata.is_none() && is_internal_pusa_dir(&rel) {
            // Internal metadata folders (`_pusa`, `_pusa/tasks`, ...) are
            // created on demand when their files are extracted. Never leave
            // an empty `_pusa` folder in a Store setup's management folder or
            // the application's install folder.
            progress.set_done(i as u64 + 1, total);
            continue;
        }
        if appdata.is_none() && is_appdata_path(&rel) {
            // Folder entry for `_pusa/appdata` or one of its roots. Files
            // below it create the matching folders in the user profile, so
            // never recreate `_pusa` itself inside the install folder.
            progress.set_done(i as u64 + 1, total);
            continue;
        }
        let out = if let Some((kind, rest)) = &appdata {
            match appdata_target(kind, rest) {
                Some(target) => target,
                None => {
                    trace::log(&format!(
                        "skipping AppData entry {} (profile folder not available)",
                        rel.display()
                    ));
                    progress.set_done(i as u64 + 1, total);
                    continue;
                }
            }
        } else {
            dir.join(&rel)
        };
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
            if appdata.is_some() {
                appdata_files += 1;
            }
        }
        progress.set_done(i as u64 + 1, total);
    }
    if appdata_files > 0 {
        trace::log(&format!(
            "restored {} AppData file(s) into the user profile",
            appdata_files
        ));
    }
    Ok(())
}

/// Extract only `_pusa/appdata/...` entries into the current user's profile.
/// Used by data-only restores: program files and every other payload entry
/// (services, drivers, tasks, scripts, ...) are deliberately skipped.
fn extract_data_only(zip_bytes: &[u8], progress: &ui::Progress) -> Result<u64, String> {
    let mut archive = zip::ZipArchive::new(Cursor::new(zip_bytes))
        .map_err(|e| format!("Cannot read embedded payload: {}", e))?;
    let total = archive.len() as u64;
    progress.set_total(total);
    let mut files = 0u64;

    for i in 0..archive.len() {
        let mut entry = archive
            .by_index(i)
            .map_err(|e| format!("Payload entry {} unreadable: {}", i, e))?;
        let rel = entry
            .enclosed_name()
            .ok_or_else(|| format!("Illegal payload path: {}", entry.name()))?;
        if let Some((kind, rest)) = appdata_parts(&rel) {
            if let Some(target) = appdata_target(&kind, &rest) {
                if entry.is_dir() {
                    util::create_dir_all(&target)?;
                } else {
                    if let Some(parent) = target.parent() {
                        util::create_dir_all(parent)?;
                    }
                    let mut file = fs::File::create(&target)
                        .map_err(|e| format!("Cannot create {}: {}", target.display(), e))?;
                    std::io::copy(&mut entry, &mut file)
                        .map_err(|e| format!("Cannot write {}: {}", target.display(), e))?;
                    let _ = file.flush();
                    files += 1;
                }
            } else {
                trace::log(&format!(
                    "data-only: skipping AppData entry {} (profile folder not available)",
                    rel.display()
                ));
            }
        }
        progress.set_done(i as u64 + 1, total);
    }
    if files > 0 {
        trace::log(&format!(
            "data-only: restored {} AppData file(s) into the user profile",
            files
        ));
    }
    Ok(files)
}

fn is_internal_pusa_dir(rel: &Path) -> bool {
    rel.components()
        .next()
        .and_then(|c| c.as_os_str().to_str())
        .map_or(false, |first| first.eq_ignore_ascii_case("_pusa"))
}

/// True when the payload actually restores captured data for this Store
/// package. Setups built without AppData must not clear the user's existing
/// package data before extracting an empty payload.
fn zip_has_store_package_data(zip_bytes: &[u8], package_family_name: &str) -> bool {
    let pfn = package_family_name.trim();
    if pfn.is_empty() {
        return false;
    }
    let Ok(mut archive) = zip::ZipArchive::new(Cursor::new(zip_bytes)) else {
        return false;
    };
    for i in 0..archive.len() {
        let Ok(entry) = archive.by_index_raw(i) else {
            continue;
        };
        if entry.is_dir() {
            continue;
        }
        let Some(rel) = entry.enclosed_name() else {
            continue;
        };
        let Some((kind, rest)) = appdata_parts(&rel) else {
            continue;
        };
        if kind != "local" {
            continue;
        }
        let mut parts = rest.components();
        let first = parts.next().and_then(|c| c.as_os_str().to_str());
        let second = parts.next().and_then(|c| c.as_os_str().to_str());
        if first.map_or(false, |s| s.eq_ignore_ascii_case("Packages"))
            && second.map_or(false, |s| s.eq_ignore_ascii_case(pfn))
        {
            return true;
        }
    }
    false
}

fn is_appdata_path(rel: &Path) -> bool {
    let mut parts = rel.components();
    matches!(
        (
            parts.next().and_then(|c| c.as_os_str().to_str()),
            parts.next().and_then(|c| c.as_os_str().to_str()),
        ),
        (Some(first), Some(second))
            if first.eq_ignore_ascii_case("_pusa") && second.eq_ignore_ascii_case("appdata")
    )
}

/// Captured user data is stored under `_pusa/appdata/<Roaming|Local|LocalLow>`
/// and belongs in the installing user's profile, not in the install folder.
fn appdata_parts(rel: &Path) -> Option<(String, PathBuf)> {
    if !is_appdata_path(rel) {
        return None;
    }
    let mut parts = rel.components().skip(2);
    let kind = parts.next()?.as_os_str().to_str()?.to_lowercase();
    let rest: PathBuf = parts.collect();
    if rest.as_os_str().is_empty() {
        return None;
    }
    Some((kind, rest))
}

/// Profile folders captured AppData is restored into. Usually taken from the
/// process environment, but an elevated setup keeps the paths of the account
/// that launched it through hidden `--pusa-*` arguments.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct ProfileDirs {
    appdata: Option<PathBuf>,
    localappdata: Option<PathBuf>,
    locallow: Option<PathBuf>,
}

static PROFILE_DIRS: std::sync::OnceLock<ProfileDirs> = std::sync::OnceLock::new();

impl ProfileDirs {
    fn from_args(args: &[String]) -> Self {
        let value = |flag: &str| {
            args.iter()
                .find_map(|a| a.strip_prefix(flag))
                .map(str::trim)
                .filter(|v| !v.is_empty())
                .map(PathBuf::from)
        };
        let override_appdata = value("--pusa-appdata=");
        let override_local = value("--pusa-localappdata=");
        let override_profile = value("--pusa-userprofile=");
        let env_dir = |var: &str| {
            std::env::var(var)
                .ok()
                .filter(|v| !v.trim().is_empty())
                .map(PathBuf::from)
        };
        Self {
            appdata: override_appdata.or_else(|| env_dir("APPDATA")),
            localappdata: override_local.or_else(|| env_dir("LOCALAPPDATA")),
            locallow: override_profile
                .or_else(|| env_dir("USERPROFILE"))
                .map(|profile| profile.join("AppData").join("LocalLow")),
        }
    }

    fn current() -> Self {
        Self::from_args(&[])
    }

    fn target(&self, kind: &str, rest: &Path) -> Option<PathBuf> {
        let base = match kind {
            "roaming" => self.appdata.as_ref()?,
            "local" => self.localappdata.as_ref()?,
            "locallow" => self.locallow.as_ref()?,
            _ => return None,
        };
        Some(base.join(rest))
    }
}

fn appdata_target(kind: &str, rest: &Path) -> Option<PathBuf> {
    PROFILE_DIRS
        .get_or_init(ProfileDirs::current)
        .target(kind, rest)
}

/// Manifest embedded in the generated uninstaller. Classic uninstallers drop
/// the captured registry keys (they must not delete user settings); Store
/// setups keep them so uninstall can remove the restored package keys.
fn uninstaller_manifest(manifest: &Manifest, dir: &Path) -> Manifest {
    let mut un = manifest.clone();
    un.mode = InstallMode::Uninstall;
    un.install_dir_override = Some(dir.to_string_lossy().to_string());
    if un.store.is_none() {
        un.reg_keys.clear();
    }
    un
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

    let un = uninstaller_manifest(manifest, dir);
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
    use super::{
        app_subfolder, appdata_parts, is_appdata_path, is_internal_pusa_dir, uninstaller_manifest,
        zip_has_store_package_data, ProfileDirs,
    };
    use pusa_shared::{InstallMode, Manifest, RegKeyData, RegRoot, StoreData};
    use std::path::{Path, PathBuf};

    #[test]
    fn store_uninstaller_keeps_registry_keys_but_classic_does_not() {
        let key = RegKeyData {
            root: RegRoot::Hkcu,
            path: r"Software\Classes\Local Settings\Test".to_string(),
            values: Vec::new(),
        };
        let store_manifest = Manifest {
            app_name: "Store App".to_string(),
            reg_keys: vec![key.clone()],
            store: Some(StoreData {
                package_family_name: "Publisher.App_abc".to_string(),
                ..Default::default()
            }),
            ..Default::default()
        };
        let un = uninstaller_manifest(
            &store_manifest,
            Path::new(r"C:\Users\Amin\AppData\Local\Programs\PUSA\Store App"),
        );
        assert_eq!(un.mode, InstallMode::Uninstall);
        assert_eq!(un.reg_keys.len(), 1);
        assert_eq!(un.reg_keys[0].path, key.path);
        assert!(un.store.is_some());
        assert_eq!(
            un.install_dir_override.as_deref(),
            Some(r"C:\Users\Amin\AppData\Local\Programs\PUSA\Store App")
        );

        let classic_manifest = Manifest {
            app_name: "Classic".to_string(),
            reg_keys: vec![key],
            ..Default::default()
        };
        let un = uninstaller_manifest(&classic_manifest, Path::new(r"C:\Apps\Classic"));
        assert!(un.reg_keys.is_empty());
        assert!(un.store.is_none());
    }

    #[test]
    fn store_package_data_maps_into_localappdata_packages() {
        let (kind, rest) = appdata_parts(Path::new(
            "_pusa/appdata/Local/Packages/Publisher.App_abc/LocalState/settings.json",
        ))
        .unwrap();
        assert_eq!(kind, "local");
        assert_eq!(
            rest,
            Path::new("Packages/Publisher.App_abc/LocalState/settings.json")
        );
        let dirs = ProfileDirs {
            localappdata: Some(PathBuf::from(r"C:\Users\Amin\AppData\Local")),
            ..Default::default()
        };
        assert_eq!(
            dirs.target(&kind, &rest),
            Some(PathBuf::from(
                r"C:\Users\Amin\AppData\Local\Packages\Publisher.App_abc\LocalState\settings.json"
            ))
        );
    }

    #[test]
    fn app_folder_is_sanitized() {
        assert_eq!(app_subfolder("FileZilla 3.71.1"), "FileZilla 3.71.1");
        assert_eq!(app_subfolder(r"My/App: X"), "MyApp X");
        assert_eq!(app_subfolder("..."), "Application");
        assert_eq!(app_subfolder("  .hidden. "), "hidden");
    }

    #[test]
    fn recognises_captured_appdata_entries() {
        let (kind, rest) =
            appdata_parts(Path::new("_pusa/appdata/Roaming/electron-mail/config.json")).unwrap();
        assert_eq!(kind, "roaming");
        assert_eq!(rest, Path::new("electron-mail/config.json"));

        let (kind, rest) = appdata_parts(Path::new("_pusa/appdata/LocalLow/App/data.bin")).unwrap();
        assert_eq!(kind, "locallow");
        assert_eq!(rest, Path::new("App/data.bin"));

        assert!(appdata_parts(Path::new("AppData/Roaming/App/config.json")).is_none());
        assert!(appdata_parts(Path::new("_pusa/appdata/Roaming")).is_none());
        assert!(appdata_parts(Path::new("_pusa/tasks/task.xml")).is_none());
        assert!(is_appdata_path(Path::new("_pusa/appdata")));
        assert!(is_appdata_path(Path::new("_pusa/appdata/Roaming")));
        assert!(!is_appdata_path(Path::new("_pusa/tasks")));
    }

    #[test]
    fn elevated_setup_uses_the_launching_users_profile_folders() {
        let args: Vec<String> = [
            "setup.exe",
            "/S",
            "--pusa-appdata=C:\\Users\\Amin\\AppData\\Roaming",
            "--pusa-localappdata=C:\\Users\\Amin\\AppData\\Local",
            "--pusa-userprofile=C:\\Users\\Amin",
            "--elevated",
        ]
        .iter()
        .map(|s| s.to_string())
        .collect();
        let dirs = ProfileDirs::from_args(&args);
        assert_eq!(
            dirs.target("roaming", Path::new("electron-mail/config.json")),
            Some(PathBuf::from(
                r"C:\Users\Amin\AppData\Roaming\electron-mail\config.json"
            ))
        );
        assert_eq!(
            dirs.target("local", Path::new("electron-mail/Cache/data_0")),
            Some(PathBuf::from(
                r"C:\Users\Amin\AppData\Local\electron-mail\Cache\data_0"
            ))
        );
        assert_eq!(
            dirs.target("locallow", Path::new("App/data.bin")),
            Some(PathBuf::from(
                r"C:\Users\Amin\AppData\LocalLow\App\data.bin"
            ))
        );
        assert!(dirs.target("unknown", Path::new("App/data.bin")).is_none());
    }

    #[test]
    fn internal_pusa_directories_are_recognised() {
        assert!(is_internal_pusa_dir(Path::new("_pusa")));
        assert!(is_internal_pusa_dir(Path::new("_pusa/tasks")));
        assert!(is_internal_pusa_dir(Path::new("_PUSA/appdata")));
        assert!(!is_internal_pusa_dir(Path::new("App/_pusa")));
    }

    #[test]
    fn detects_store_package_data_in_payload() {
        use std::io::Write;
        let mut bytes = Vec::new();
        {
            let mut writer = zip::ZipWriter::new(std::io::Cursor::new(&mut bytes));
            let options = zip::write::SimpleFileOptions::default();
            writer
                .add_directory("_pusa/appdata/Local/Packages/Publisher.App_abc/", options)
                .unwrap();
            writer
                .start_file(
                    "_pusa/appdata/Local/Packages/Publisher.App_abc/LocalState/settings.json",
                    options,
                )
                .unwrap();
            writer.write_all(b"{}").unwrap();
            writer.finish().unwrap();
        }
        assert!(zip_has_store_package_data(&bytes, "Publisher.App_abc"));
        assert!(!zip_has_store_package_data(&bytes, "Publisher.Other_abc"));
        assert!(!zip_has_store_package_data(&bytes, ""));
    }
}
