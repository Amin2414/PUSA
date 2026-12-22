//! One-file backups of installed applications.
//!
//! A backup is a plain ZIP file with a `.psbu` extension:
//!
//! ```text
//! [ pusa-backup.json ][ apps/app-0001.exe ][ apps/app-0002.exe ] ...
//! ```
//!
//! Every `apps/*.exe` entry is an ordinary PUSA setup produced by
//! [`capture::capture_app`], so restoring an application is exactly the same
//! offline operation as running a captured setup. The JSON manifest lists the
//! applications (and the optional AppData/registry payloads) so the GUI can
//! show what the backup contains before anything is installed.

use std::fs::{self, File, OpenOptions};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use zip::write::SimpleFileOptions;
use zip::{CompressionMethod, ZipArchive, ZipWriter};

use crate::capture::{self, AppInfo};
use crate::core::{self, Log};
use crate::progress;

pub const BACKUP_EXT: &str = "psbu";
/// Backups created before the extension was shortened are still readable.
pub const LEGACY_EXT: &str = "pusabackup";
pub const MANIFEST_ENTRY: &str = "pusa-backup.json";
pub const FORMAT_VERSION: u32 = 1;

/// One application inside a backup.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct BackupApp {
    pub name: String,
    #[serde(default)]
    pub publisher: String,
    #[serde(default)]
    pub version: String,
    #[serde(default)]
    pub scope: String,
    #[serde(default)]
    pub include_appdata: bool,
    #[serde(default)]
    pub include_registry: bool,
    /// ZIP entry holding the standalone setup for this application.
    pub entry: String,
}

impl BackupApp {
    pub fn is_admin(&self) -> bool {
        self.scope.eq_ignore_ascii_case("admin")
    }
}

/// Contents of `pusa-backup.json`.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct BackupManifest {
    pub format: u32,
    #[serde(default)]
    pub created: String,
    #[serde(default)]
    pub apps: Vec<BackupApp>,
}

impl BackupManifest {
    /// Whether this build understands the backup file.
    pub fn is_compatible(&self) -> bool {
        self.format <= FORMAT_VERSION
    }
}

/// Package `apps` into a single backup file at `out_file`.
///
/// Every application is captured with the normal offline capture pipeline
/// (files, services, tasks, shortcuts, ...) and embedded as its own setup
/// executable. Applications that cannot be captured are logged and skipped so
/// one protected app does not lose the rest of the backup.
pub fn create_backup(
    apps: &[AppInfo],
    out_file: &Path,
    include_appdata: bool,
    include_registry: bool,
    include_tasks: bool,
    confirm_task: Option<&capture::TaskConfirm<'_>>,
    log: &Log,
) -> Result<String, String> {
    if apps.is_empty() {
        return Err("No applications selected for backup.".to_string());
    }
    if let Err(e) = progress::check() {
        return Err(e);
    }
    progress::set(0.01, "Preparing the backup file");

    let work = core::workflow_dir("backup");
    let exe_dir = work.join("apps");
    let _ = fs::remove_dir_all(&exe_dir);
    core::ensure_dir(&exe_dir);
    if let Some(parent) = out_file.parent() {
        if !parent.as_os_str().is_empty() {
            core::ensure_dir(parent);
        }
    }

    let (file, out_file) = create_backup_file(out_file)?;
    let mut zip = ZipWriter::new(file);
    let stored = SimpleFileOptions::default().compression_method(CompressionMethod::Stored);
    let packed = SimpleFileOptions::default().compression_method(CompressionMethod::Deflated);

    let mut manifest = BackupManifest {
        format: FORMAT_VERSION,
        created: chrono::Local::now().format("%Y-%m-%d %H:%M").to_string(),
        apps: Vec::new(),
    };
    let mut failed: Vec<String> = Vec::new();
    let total_apps = apps.len().max(1);

    for (index, app) in apps.iter().enumerate() {
        if progress::cancelled() {
            drop(zip);
            let _ = fs::remove_file(&out_file);
            let _ = fs::remove_dir_all(&exe_dir);
            return Err(progress::CANCELLED.to_string());
        }
        log(&format!("Backing up {}...", app.name));
        let base = index as f32 / total_apps as f32;
        let span = 1.0 / total_apps as f32;
        let folder = if app.is_store {
            String::new()
        } else {
            capture::guess_install_folder(app)
        };
        let install_folder = if folder.trim().is_empty() {
            None
        } else {
            Some(folder.clone())
        };
        let scope = if app.is_store {
            "user"
        } else {
            scope_for(&folder)
        };
        let out_exe = exe_dir.join(format!("app-{:04}.exe", index + 1));
        let keys = if include_registry {
            let mut keys = capture::candidate_registry_keys(app);
            keys.retain(|k| capture::key_exists(k));
            Some(keys)
        } else {
            Some(Vec::new())
        };

        let captured = progress::scope(format!("Backing up {}", app.name), base, span, || {
            capture::capture_app(
                app,
                &out_exe,
                &app.name,
                scope,
                include_appdata,
                true,
                keys,
                log,
                install_folder,
                include_registry,
                include_tasks,
                confirm_task,
            )
        });
        if let Err(e) = captured {
            let _ = fs::remove_file(&out_exe);
            if progress::cancelled() || e == progress::CANCELLED {
                drop(zip);
                let _ = fs::remove_file(&out_file);
                let _ = fs::remove_dir_all(&exe_dir);
                return Err(progress::CANCELLED.to_string());
            }
            log(&format!("WARNING: could not back up {}: {}", app.name, e));
            failed.push(format!("{}: {}", app.name, e));
            continue;
        }

        let entry = format!("apps/app-{:04}.exe", index + 1);
        progress::set(
            (index as f32 + 0.97) / total_apps as f32,
            format!("Adding {} to the backup file", app.name),
        );
        if let Err(e) = add_entry(&mut zip, &entry, &out_exe, stored) {
            let _ = fs::remove_file(&out_exe);
            if progress::cancelled() || e == progress::CANCELLED {
                drop(zip);
                let _ = fs::remove_file(&out_file);
                let _ = fs::remove_dir_all(&exe_dir);
                return Err(progress::CANCELLED.to_string());
            }
            log(&format!(
                "WARNING: could not add {} to backup: {}",
                app.name, e
            ));
            failed.push(format!("{}: {}", app.name, e));
            continue;
        }
        let _ = fs::remove_file(&out_exe);

        manifest.apps.push(BackupApp {
            name: app.name.clone(),
            publisher: app.publisher.clone(),
            version: app.version.clone(),
            scope: scope.to_string(),
            include_appdata,
            include_registry,
            entry,
        });
    }

    if manifest.apps.is_empty() {
        drop(zip);
        let _ = fs::remove_file(out_file);
        let mut message = "No applications could be backed up.".to_string();
        if !failed.is_empty() {
            message.push('\n');
            message.push_str(&failed.join("\n"));
        }
        return Err(message);
    }

    if progress::cancelled() {
        drop(zip);
        let _ = fs::remove_file(&out_file);
        let _ = fs::remove_dir_all(&exe_dir);
        return Err(progress::CANCELLED.to_string());
    }
    let json = serde_json::to_vec_pretty(&manifest)
        .map_err(|e| format!("Cannot serialise backup manifest: {}", e))?;
    progress::set(0.99, "Writing the backup manifest");
    if let Err(e) = write_manifest(&mut zip, &json, packed) {
        drop(zip);
        let _ = fs::remove_file(&out_file);
        let _ = fs::remove_dir_all(&exe_dir);
        return Err(e);
    }
    if let Err(e) = zip.finish() {
        let _ = fs::remove_file(&out_file);
        let _ = fs::remove_dir_all(&exe_dir);
        return Err(format!("Cannot finish backup: {}", e));
    }
    let _ = fs::remove_dir_all(&exe_dir);

    let size = fs::metadata(&out_file).map(|m| m.len()).unwrap_or(0);
    log(&format!(
        "Backup created: {} ({} application(s), {})",
        out_file.display(),
        manifest.apps.len(),
        core::human_size(size)
    ));
    if !failed.is_empty() {
        log(&format!(
            "Skipped {} application(s) that could not be captured.",
            failed.len()
        ));
    }
    Ok(format!(
        "Backed up {} application(s) to {}.",
        manifest.apps.len(),
        out_file.display()
    ))
}

fn write_manifest(
    zip: &mut ZipWriter<File>,
    json: &[u8],
    options: SimpleFileOptions,
) -> Result<(), String> {
    progress::check()?;
    zip.start_file(MANIFEST_ENTRY, options)
        .map_err(|e| format!("Cannot write backup manifest: {}", e))?;
    zip.write_all(json)
        .map_err(|e| format!("Cannot write backup manifest: {}", e))?;
    Ok(())
}

/// Copy `reader` to `writer` in chunks, bailing out at a cancellation
/// checkpoint so stopping a large backup or restore does not have to wait for
/// the whole payload to be copied.
fn copy_chunked<R: Read, W: Write>(reader: &mut R, writer: &mut W) -> Result<(), String> {
    let mut buffer = vec![0u8; 256 * 1024];
    loop {
        progress::check()?;
        let read = reader
            .read(&mut buffer)
            .map_err(|e| format!("cannot read data: {}", e))?;
        if read == 0 {
            return Ok(());
        }
        writer
            .write_all(&buffer[..read])
            .map_err(|e| format!("cannot write data: {}", e))?;
    }
}

fn add_entry(
    zip: &mut ZipWriter<File>,
    entry: &str,
    source: &Path,
    options: SimpleFileOptions,
) -> Result<(), String> {
    progress::check()?;
    zip.start_file(entry, options)
        .map_err(|e| format!("cannot start backup entry {}: {}", entry, e))?;
    let mut file = File::open(source)
        .map_err(|e| format!("cannot read captured setup {}: {}", source.display(), e))?;
    copy_chunked(&mut file, zip)?;
    Ok(())
}

/// Decide whether the captured application needs administrator rights.
fn scope_for(folder: &str) -> &'static str {
    let folder = folder.to_lowercase();
    let inside = |var: &str| -> bool {
        std::env::var(var)
            .map(|base| {
                let base = base.trim_end_matches(['\\', '/']).to_lowercase();
                !base.is_empty() && folder.starts_with(&(base + "\\"))
            })
            .unwrap_or(false)
    };
    if inside("ProgramW6432") || inside("ProgramFiles") || inside("ProgramFiles(x86)") {
        "admin"
    } else {
        "user"
    }
}

/// Read only the manifest of a backup file.
pub fn read_manifest(path: &Path) -> Result<BackupManifest, String> {
    let file = File::open(path).map_err(|e| format!("Cannot open {}: {}", path.display(), e))?;
    let mut archive = ZipArchive::new(file)
        .map_err(|e| format!("{} is not a PUSA backup file: {}", path.display(), e))?;
    let mut entry = archive.by_name(MANIFEST_ENTRY).map_err(|_| {
        format!(
            "{} does not contain a PUSA backup manifest.",
            path.display()
        )
    })?;
    let mut bytes = Vec::new();
    entry
        .read_to_end(&mut bytes)
        .map_err(|e| format!("Cannot read backup manifest: {}", e))?;
    let manifest: BackupManifest =
        serde_json::from_slice(&bytes).map_err(|e| format!("Invalid backup manifest: {}", e))?;
    if !manifest.is_compatible() {
        return Err(format!(
            "This backup uses format version {}; this PUSA understands up to version {}.",
            manifest.format, FORMAT_VERSION
        ));
    }
    Ok(manifest)
}

/// Extract and silently install the selected applications, one after another.
///
/// The embedded setups are ordinary PUSA installers, so they also restore
/// services, shortcuts, scheduled tasks, firewall rules and registry entries
/// exactly as they were captured. Setups that need administrator rights request
/// them themselves.
pub fn restore_apps(path: &Path, apps: &[BackupApp], log: &Log) -> Result<String, String> {
    if apps.is_empty() {
        return Err("No applications selected for restore.".to_string());
    }
    progress::check()?;
    let file = File::open(path).map_err(|e| format!("Cannot open {}: {}", path.display(), e))?;
    let mut archive = ZipArchive::new(file)
        .map_err(|e| format!("Cannot read backup {}: {}", path.display(), e))?;

    let temp = core::workflow_dir("restore");
    let _ = fs::remove_dir_all(&temp);
    core::ensure_dir(&temp);

    let mut installed: Vec<String> = Vec::new();
    let mut failed: Vec<String> = Vec::new();
    let total_apps = apps.len().max(1);

    for (index, app) in apps.iter().enumerate() {
        if let Err(e) = progress::check() {
            let _ = fs::remove_dir_all(&temp);
            return Err(e);
        }
        log(&format!("Installing {}...", app.name));
        let exe = temp.join(format!("app-{:04}.exe", index + 1));
        let base = index as f32 / total_apps as f32;
        let span = 1.0 / total_apps as f32;
        let outcome: Result<(), String> =
            progress::scope(format!("Restoring {}", app.name), base, span, || {
                progress::check()?;
                progress::set(0.1, "Extracting the embedded setup");
                extract_entry(&mut archive, &app.entry, &exe)?;
                progress::check()?;
                // Backups made by older PUSA versions carry setups whose
                // uninstaller cannot close a running app. Swap in the current
                // stub before the setup runs so the installed entry is fixed.
                match crate::maintenance::refresh_setup_file(&exe, &temp) {
                    Ok(true) => log(&format!("Updated the embedded setup for {}.", app.name)),
                    Ok(false) => {}
                    Err(e) => log(&format!(
                        "WARNING: cannot update the embedded setup for {}: {}",
                        app.name, e
                    )),
                }
                progress::check()?;
                progress::set(0.4, format!("Installing {}", app.name));
                run_setup(&exe)?;
                progress::set(0.95, "Cleaning up");
                Ok(())
            });
        let cancelled =
            progress::cancelled() || matches!(&outcome, Err(e) if e == progress::CANCELLED);
        match outcome {
            Ok(()) => {
                log(&format!("{} installed.", app.name));
                installed.push(app.name.clone());
            }
            Err(e) => {
                let _ = fs::remove_file(&exe);
                if cancelled {
                    let _ = fs::remove_dir_all(&temp);
                    return Err(progress::CANCELLED.to_string());
                }
                log(&format!("ERROR: {}: {}", app.name, e));
                failed.push(format!("{}: {}", app.name, e));
            }
        }
        let _ = fs::remove_file(&exe);
    }
    let _ = fs::remove_dir_all(&temp);

    if installed.is_empty() {
        let mut message = "None of the selected applications could be installed.".to_string();
        if !failed.is_empty() {
            message.push('\n');
            message.push_str(&failed.join("\n"));
        }
        return Err(message);
    }
    let mut message = format!("Installed {} application(s).", installed.len());
    if !failed.is_empty() {
        message.push_str(&format!(
            " {} failed - see the log for details.",
            failed.len()
        ));
    }
    Ok(message)
}

fn extract_entry(
    archive: &mut ZipArchive<File>,
    entry_name: &str,
    target: &Path,
) -> Result<(), String> {
    let mut entry = archive
        .by_name(entry_name)
        .map_err(|_| format!("backup entry {} is missing", entry_name))?;
    let mut out =
        File::create(target).map_err(|e| format!("cannot create {}: {}", target.display(), e))?;
    let result = copy_chunked(&mut entry, &mut out).and_then(|()| {
        out.flush()
            .map_err(|e| format!("cannot write {}: {}", target.display(), e))
    });
    if let Err(e) = result {
        drop(out);
        let _ = fs::remove_file(target);
        return Err(e);
    }
    Ok(())
}

fn run_setup(exe: &Path) -> Result<(), String> {
    progress::check()?;
    let mut command = std::process::Command::new(exe);
    command.arg("/S");
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        // CREATE_NO_WINDOW keeps the embedded setup from flashing a console.
        command.creation_flags(0x0800_0000);
    }
    let mut child = command
        .spawn()
        .map_err(|e| format!("cannot start {}: {}", exe.display(), e))?;
    let pid = child.id();
    let name = exe
        .file_name()
        .map(|n| n.to_string_lossy().to_string())
        .unwrap_or_else(|| "setup.exe".to_string());
    progress::register_process(pid, name);
    let status = child.wait();
    progress::unregister_process(pid);
    if progress::cancelled() {
        return Err(progress::CANCELLED.to_string());
    }
    let status = status.map_err(|e| format!("cannot wait for {}: {}", exe.display(), e))?;
    if status.success() {
        Ok(())
    } else {
        Err(format!("setup exited with code {:?}", status.code()))
    }
}

/// Append the backup extension when the user left it off.
pub fn ensure_extension(path: &Path) -> PathBuf {
    let has_ext = path
        .extension()
        .map(|e| e.eq_ignore_ascii_case(BACKUP_EXT) || e.eq_ignore_ascii_case(LEGACY_EXT))
        .unwrap_or(false);
    if has_ext {
        path.to_path_buf()
    } else {
        let mut name = path.as_os_str().to_os_string();
        name.push(".");
        name.push(BACKUP_EXT);
        PathBuf::from(name)
    }
}

/// Pick a path that does not overwrite an existing backup.
///
/// PUSA never replaces an earlier backup. If `name.psbu` already exists the
/// new file is saved as `name1.psbu`, then `name2.psbu`, `name3.psbu` and so
/// on, right next to the original.
pub fn unique_backup_path(path: &Path) -> PathBuf {
    for n in 0..10_000u32 {
        let candidate = backup_candidate(path, n);
        if !candidate.exists() {
            return candidate;
        }
    }
    backup_candidate(path, 10_000)
}

/// Candidate number `n` for a requested backup path: `0` is the path exactly
/// as the user typed it, `1` adds `1`, `2` adds `2`, and so on.
fn backup_candidate(path: &Path, n: u32) -> PathBuf {
    if n == 0 {
        return path.to_path_buf();
    }
    let parent = path.parent().unwrap_or_else(|| Path::new(""));
    let stem = path
        .file_stem()
        .map(|stem| stem.to_string_lossy().to_string())
        .unwrap_or_else(|| "PUSA-backup".to_string());
    let extension = path
        .extension()
        .map(|ext| ext.to_string_lossy().to_string())
        .unwrap_or_else(|| BACKUP_EXT.to_string());
    parent.join(format!("{}{}.{}", stem, n, extension))
}

/// Create the backup file without ever replacing an existing file, even if
/// another process creates the chosen name between the uniqueness check and
/// the write. Returns the open file and the path that was actually created.
fn create_backup_file(requested: &Path) -> Result<(File, PathBuf), String> {
    for n in 0..10_000u32 {
        let candidate = backup_candidate(requested, n);
        match OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&candidate)
        {
            Ok(file) => return Ok((file, candidate)),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => {
                return Err(format!(
                    "Cannot create backup {}: {}",
                    candidate.display(),
                    e
                ))
            }
        }
    }
    Err(format!(
        "Cannot create backup {}: no free file name.",
        requested.display()
    ))
}

/// Whether a path looks like a PUSA backup (current or legacy extension).
pub fn is_backup_path(path: &Path) -> bool {
    path.extension()
        .map(|e| e.eq_ignore_ascii_case(BACKUP_EXT) || e.eq_ignore_ascii_case(LEGACY_EXT))
        .unwrap_or(false)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_path(suffix: &str) -> PathBuf {
        std::env::temp_dir().join(format!(
            "pusa_backup_test_{}_{}{}",
            std::process::id(),
            suffix,
            BACKUP_EXT
        ))
    }

    #[test]
    fn manifest_roundtrips_through_a_backup_file() {
        let path = temp_path("roundtrip");
        let _ = fs::remove_file(&path);
        let file = File::create(&path).unwrap();
        let mut zip = ZipWriter::new(file);
        let manifest = BackupManifest {
            format: FORMAT_VERSION,
            created: "2026-01-02 03:04".to_string(),
            apps: vec![BackupApp {
                name: "Example".to_string(),
                publisher: "Amen".to_string(),
                version: "1.2.3".to_string(),
                scope: "user".to_string(),
                include_appdata: true,
                include_registry: false,
                entry: "apps/app-0001.exe".to_string(),
            }],
        };
        zip.start_file(
            MANIFEST_ENTRY,
            SimpleFileOptions::default().compression_method(CompressionMethod::Deflated),
        )
        .unwrap();
        zip.write_all(&serde_json::to_vec(&manifest).unwrap())
            .unwrap();
        zip.finish().unwrap();

        let loaded = read_manifest(&path).unwrap();
        assert_eq!(loaded.format, FORMAT_VERSION);
        assert_eq!(loaded.apps.len(), 1);
        assert_eq!(loaded.apps[0].name, "Example");
        assert!(!loaded.apps[0].include_registry);
        let _ = fs::remove_file(&path);
    }

    #[test]
    fn rejects_files_without_a_manifest() {
        let path = temp_path("no_manifest");
        let _ = fs::remove_file(&path);
        let file = File::create(&path).unwrap();
        let mut zip = ZipWriter::new(file);
        zip.start_file("other.txt", SimpleFileOptions::default())
            .unwrap();
        zip.write_all(b"not a backup").unwrap();
        zip.finish().unwrap();
        assert!(read_manifest(&path).is_err());
        let _ = fs::remove_file(&path);
    }

    #[test]
    fn adds_the_backup_extension_once() {
        assert_eq!(
            ensure_extension(Path::new(r"C:\Users\me\Desktop\apps")),
            PathBuf::from(r"C:\Users\me\Desktop\apps.psbu")
        );
        assert_eq!(
            ensure_extension(Path::new(r"C:\Users\me\Desktop\apps.psbu")),
            PathBuf::from(r"C:\Users\me\Desktop\apps.psbu")
        );
        assert_eq!(
            ensure_extension(Path::new(r"C:\Users\me\Desktop\apps.PSBU")),
            PathBuf::from(r"C:\Users\me\Desktop\apps.PSBU")
        );
        assert_eq!(
            ensure_extension(Path::new(r"C:\Users\me\Desktop\apps.pusabackup")),
            PathBuf::from(r"C:\Users\me\Desktop\apps.pusabackup")
        );
    }

    #[test]
    fn recognises_current_and_legacy_backup_paths() {
        assert!(is_backup_path(Path::new("C:/Users/me/Desktop/apps.psbu")));
        assert!(is_backup_path(Path::new("C:/Users/me/Desktop/apps.PSBU")));
        assert!(is_backup_path(Path::new(
            "C:/Users/me/Desktop/apps.pusabackup"
        )));
        assert!(!is_backup_path(Path::new("C:/Users/me/Desktop/apps.zip")));
    }

    #[test]
    fn keeps_existing_backups_instead_of_overwriting_them() {
        let dir = std::env::temp_dir().join(format!("pusa_backup_unique_{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let first = dir.join("PUSA-backup.psbu");
        assert_eq!(unique_backup_path(&first), first);
        fs::write(&first, b"first").unwrap();
        let second = dir.join("PUSA-backup1.psbu");
        assert_eq!(unique_backup_path(&first), second);
        fs::write(&second, b"second").unwrap();
        assert_eq!(unique_backup_path(&first), dir.join("PUSA-backup2.psbu"));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn creating_a_backup_never_replaces_an_existing_file() {
        let dir = std::env::temp_dir().join(format!("pusa_backup_create_{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let first = dir.join("apps.psbu");
        fs::write(&first, b"old backup").unwrap();
        let (file, path) = create_backup_file(&first).expect("create file");
        drop(file);
        assert_eq!(path, dir.join("apps1.psbu"));
        assert_eq!(fs::read(&first).unwrap(), b"old backup");
        let _ = fs::remove_dir_all(&dir);
    }
}
