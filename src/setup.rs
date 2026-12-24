//! Rust-native setup builder. Replaces the NSIS compiler: the payload is
//! zipped, a JSON manifest is generated and both are appended to the embedded
//! `pusa-installer` stub (see `pusa-shared` for the container format).

use std::fs::{self, File};
use std::io::{BufWriter, Read, Write};
use std::path::{Path, PathBuf};

use pusa_shared::{
    write_trailer, DirKind, DriverData, EnvData, FirewallData, Manifest, MsiData, RegRoot,
    ServiceData, ShortcutData, TaskData, Trailer, FORMAT_VERSION,
};

use crate::capture::{DriverInfo, EnvVar, FirewallRule, MsiProduct, ServiceInfo, TaskInfo};
use crate::core::{self, Log};
use crate::icon_embed;
use crate::progress;

pub type Shortcut = ShortcutData;

const STUB: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/pusa-installer.exe"));

#[derive(Clone, Debug, Default)]
pub struct SetupOptions {
    pub app_name: String,
    pub publisher: String,
    pub version: String,
    pub scope: String,
    pub payload_dir: Option<PathBuf>,
    pub reg_keys: Vec<pusa_shared::RegKeyData>,
    pub main_exe_rel: Option<String>,
    /// Icon file inside the payload, used for shortcuts and Apps & features.
    pub icon_rel: Option<String>,
    pub icon_source: Option<PathBuf>,
    /// Explicit Control Panel subkey. Defaults to `PUSA <app name>`.
    pub uninstall_key: Option<String>,
    pub shortcuts: Vec<Shortcut>,
    pub out_exe: PathBuf,
    pub services: Vec<ServiceInfo>,
    pub install_folder: Option<String>,
    pub drivers: Vec<DriverInfo>,
    pub tasks: Vec<TaskInfo>,
    pub firewall: Vec<FirewallRule>,
    pub env: Vec<EnvVar>,
    pub msi: Option<MsiProduct>,
    /// Microsoft Store package metadata for Store captures.
    pub store: Option<pusa_shared::StoreData>,
    /// Original uninstall/App Paths identity captured from Windows.
    pub app_identity: Option<pusa_shared::AppIdentity>,
}

pub fn stub_bytes() -> &'static [u8] {
    STUB
}

fn sanitize_component(text: &str) -> String {
    let cleaned: String = text
        .trim()
        .chars()
        .filter(|c| !matches!(c, '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*'))
        .collect();
    let cleaned = cleaned.trim().trim_matches([' ', '.']).to_string();
    if cleaned.is_empty() {
        "Application".to_string()
    } else {
        cleaned
    }
}

fn display_name(opts: &SetupOptions) -> String {
    let name = sanitize_component(&opts.app_name);
    if name == "Application"
        && !opts
            .msi
            .as_ref()
            .map(|m| m.display_name.as_str())
            .unwrap_or("")
            .trim()
            .is_empty()
    {
        sanitize_component(&opts.msi.as_ref().unwrap().display_name)
    } else {
        name
    }
}

fn publisher(opts: &SetupOptions, app: &str) -> String {
    if opts.publisher.trim().is_empty() {
        app.to_string()
    } else {
        opts.publisher.trim().to_string()
    }
}

/// Decide where the installer should put files by default.
fn directory_plan(opts: &SetupOptions, app: &str, admin: bool) -> (DirKind, String, String) {
    if opts.store.is_some() {
        // Store setups only keep the generated uninstaller and Apps & features
        // entry in a small per-user management folder; the application itself
        // is installed by Microsoft Store.
        return (
            DirKind::LocalAppData,
            format!(r"Programs\PUSA\{}", app),
            String::new(),
        );
    }
    let loc = opts
        .install_folder
        .as_deref()
        .map(|s| core::normalize_path(Path::new(s)))
        .filter(|p| !p.as_os_str().is_empty());

    if let Some(loc) = loc {
        let text = loc.to_string_lossy().to_string();
        let mut kind = DirKind::ProgramFiles64;
        let mut suffix = String::new();
        let mut matched = false;
        for (var, candidate) in [
            ("ProgramW6432", DirKind::ProgramFiles64),
            ("ProgramFiles", DirKind::ProgramFiles64),
            ("ProgramFiles(x86)", DirKind::ProgramFiles32),
            ("LOCALAPPDATA", DirKind::LocalAppData),
            ("ProgramData", DirKind::ProgramData),
        ] {
            if let Ok(base) = std::env::var(var) {
                if base.trim().is_empty() {
                    continue;
                }
                if let Some(rel) = core::strip_prefix_ci(&text, &base) {
                    kind = candidate;
                    suffix = if rel == "." {
                        String::new()
                    } else {
                        rel.replace('/', "\\")
                    };
                    matched = true;
                    break;
                }
            }
        }
        if !matched {
            kind = DirKind::ProgramFiles64;
            suffix = sanitize_component(
                loc.file_name()
                    .map(|s| s.to_string_lossy().to_string())
                    .unwrap_or_default()
                    .as_str(),
            );
        }
        return (kind, suffix, text);
    }

    if opts.msi.is_some() {
        (
            DirKind::ProgramData,
            format!(r"PUSA\{}", app),
            String::new(),
        )
    } else if admin {
        (DirKind::ProgramFiles64, app.to_string(), String::new())
    } else {
        (
            DirKind::LocalAppData,
            format!(r"Programs\{}", app),
            String::new(),
        )
    }
}

fn manifest_from(opts: &SetupOptions, admin: bool) -> Manifest {
    let app = display_name(opts);
    let (dir_kind, dir_suffix, dir_abs) = directory_plan(opts, &app, admin);

    let msi = opts.msi.as_ref().map(|msi| MsiData {
        product_code: msi.product_code.clone(),
        package_entry: "msi/app.msi".to_string(),
        transform_entry: if msi.transforms.is_empty() {
            None
        } else {
            Some("msi/app.mst".to_string())
        },
    });

    let services = opts
        .services
        .iter()
        .map(|s| ServiceData {
            name: s.name.clone(),
            image_rel: s.image_rel.clone(),
            args: s.args.clone(),
            display_name: s.display_name.clone(),
            object_name: s.object_name.clone(),
            description: s.description.clone(),
            group: s.group.clone(),
            service_type: s.service_type,
            start: s.start,
            error_control: s.error_control,
            delayed: s.delayed,
            sid_type: s.sid_type,
            failure_flag: s.failure_flag,
            failure_actions: s.failure_actions.clone(),
            depend: s.depend.clone(),
            privileges: s.privileges.clone(),
            driver: s.driver,
            file: s.file.clone(),
        })
        .collect();

    let drivers = opts
        .drivers
        .iter()
        .map(|d| DriverData {
            name: d.name.clone(),
            file: d.file.clone(),
        })
        .collect();

    let tasks = opts
        .tasks
        .iter()
        .map(|t| TaskData {
            name: t.name.clone(),
            path: t.path.clone(),
            file: t.file.clone(),
        })
        .collect();

    let firewall = opts
        .firewall
        .iter()
        .map(|r| FirewallData {
            name: r.name.clone(),
            direction: r.direction.clone(),
            action: r.action.clone(),
            enabled: r.enabled.clone(),
            profile: r.profile.clone(),
            protocol: r.protocol.clone(),
            local_port: r.localport.clone(),
            remote_port: r.remoteport.clone(),
            program_rel: r.program.clone(),
        })
        .collect();

    let env = opts
        .env
        .iter()
        .map(|e| EnvData {
            kind: e.kind.clone(),
            scope: e.scope.clone(),
            name: e.name.clone(),
            value: e.value.clone(),
            original: e.original.clone(),
            entries: e.entries.clone(),
        })
        .collect();

    Manifest {
        app_name: app.clone(),
        publisher: publisher(opts, &app),
        version: if opts.version.trim().is_empty() {
            "1.0.0.0".to_string()
        } else {
            opts.version.trim().to_string()
        },
        mode: pusa_shared::InstallMode::Install,
        admin,
        dir_kind,
        dir_suffix,
        dir_abs,
        exe_rel: opts.main_exe_rel.clone().unwrap_or_default(),
        icon_rel: opts
            .icon_rel
            .as_deref()
            .map(str::trim)
            .unwrap_or("")
            .replace('/', "\\"),
        uninstall_key: opts.uninstall_key.clone().unwrap_or_default(),
        install_dir_override: None,
        reg_keys: opts.reg_keys.clone(),
        shortcuts: opts.shortcuts.clone(),
        services,
        drivers,
        tasks,
        firewall,
        env,
        msi,
        store: opts.store.clone(),
        app_identity: opts.app_identity.clone(),
    }
}

fn zip_dir(src: &Path, dst: &Path) -> Result<u64, String> {
    let result = zip_dir_inner(src, dst);
    if result.is_err() {
        // Never leave a truncated archive behind when packing fails or is
        // cancelled.
        let _ = fs::remove_file(dst);
    }
    result
}

fn zip_dir_inner(src: &Path, dst: &Path) -> Result<u64, String> {
    progress::check()?;
    let file = File::create(dst).map_err(|e| format!("Cannot create {}: {}", dst.display(), e))?;
    let mut writer = zip::ZipWriter::new(BufWriter::new(file));
    let options = zip::write::SimpleFileOptions::default()
        .compression_method(zip::CompressionMethod::Deflated);

    let mut entries: Vec<PathBuf> = walkdir::WalkDir::new(src)
        .sort_by_file_name()
        .into_iter()
        .flatten()
        .map(|e| e.path().to_path_buf())
        .collect();
    entries.sort();

    let total_files = entries.iter().filter(|p| p.is_file()).count().max(1);
    let mut done = 0usize;
    let mut buffer = Vec::new();
    for path in entries {
        progress::check()?;
        let rel = match path.strip_prefix(src) {
            Ok(r) if !r.as_os_str().is_empty() => r,
            _ => continue,
        };
        let name = rel.to_string_lossy().replace('\\', "/");
        if path.is_dir() {
            let dir_name = format!("{}/", name.trim_end_matches('/'));
            writer
                .add_directory(dir_name, options)
                .map_err(|e| format!("Cannot add folder to payload: {}", e))?;
        } else if path.is_file() {
            let mut input =
                File::open(&path).map_err(|e| format!("Cannot read {}: {}", path.display(), e))?;
            writer
                .start_file(name, options)
                .map_err(|e| format!("Cannot add {} to payload: {}", path.display(), e))?;
            buffer.clear();
            input
                .read_to_end(&mut buffer)
                .map_err(|e| format!("Cannot read {}: {}", path.display(), e))?;
            progress::check()?;
            writer
                .write_all(&buffer)
                .map_err(|e| format!("Cannot write {} to payload: {}", path.display(), e))?;
            done += 1;
            progress::set(done as f32 / total_files as f32, "Packing files");
        }
    }

    let mut out = writer
        .finish()
        .map_err(|e| format!("Cannot finish payload archive: {}", e))?;
    out.flush()
        .map_err(|e| format!("Cannot flush payload archive: {}", e))?;
    fs::metadata(dst)
        .map(|m| m.len())
        .map_err(|e| format!("Cannot stat {}: {}", dst.display(), e))
}

fn scratch_name(tag: &str) -> String {
    use std::sync::atomic::{AtomicU64, Ordering};
    static SEQ: AtomicU64 = AtomicU64::new(0);
    let n = SEQ.fetch_add(1, Ordering::Relaxed);
    format!("{}-{}-{}", tag, std::process::id(), n)
}

fn stage_msi(msi: &MsiProduct, log: &Log) -> Result<PathBuf, String> {
    let src = PathBuf::from(&msi.msi);
    if !src.is_file() {
        return Err(format!("cached MSI missing: {}", src.display()));
    }
    let stage = core::workflow_dir("capture").join(scratch_name("_msi_payload"));
    let _ = fs::remove_dir_all(&stage);
    progress::check()?;
    let msi_dir = stage.join("msi");
    core::ensure_dir(&msi_dir);
    fs::copy(&src, msi_dir.join("app.msi")).map_err(|e| format!("copy MSI: {}", e))?;
    if let Some(transform) = msi.transforms.first() {
        if Path::new(transform).is_file() {
            fs::copy(transform, msi_dir.join("app.mst"))
                .map_err(|e| format!("copy MSI transform: {}", e))?;
        } else {
            log("WARNING: captured MSI transform is missing, installing without it.");
        }
    }
    log(&format!(
        "Staged Windows Installer package ({:.1} MB).",
        fs::metadata(&src).map(|m| m.len()).unwrap_or(0) as f64 / 1_048_576.0
    ));
    Ok(stage)
}

fn needs_admin(opts: &SetupOptions) -> bool {
    if opts.scope.eq_ignore_ascii_case("admin")
        || opts.msi.is_some()
        || !opts.services.is_empty()
        || !opts.drivers.is_empty()
        || !opts.tasks.is_empty()
        || !opts.firewall.is_empty()
        || opts
            .env
            .iter()
            .any(|e| !e.scope.eq_ignore_ascii_case("user"))
    {
        return true;
    }
    if opts.reg_keys.iter().any(|k| k.root == RegRoot::Hklm) {
        return true;
    }
    opts.app_identity.as_ref().map_or(false, |identity| {
        identity.hive.eq_ignore_ascii_case("HKLM")
            || identity.app_paths_hive.eq_ignore_ascii_case("HKLM")
    })
}

/// Replace the stub's default icon with the grayscale PUSA icon. Every
/// captured setup uses the same monochrome PUSA mark, regardless of which
/// application it installs.
fn stub_with_icon(work: &Path, log: &Log) -> Vec<u8> {
    match icon_embed::with_pusa_icon(STUB, work) {
        Ok(patched) => {
            log("Embedded the grayscale PUSA icon.");
            patched
        }
        Err(e) => {
            log(&format!(
                "WARNING: the grayscale PUSA icon could not be embedded: {}",
                e
            ));
            STUB.to_vec()
        }
    }
}

/// Build a self-contained setup executable from the supplied options.
pub fn build_setup(opts: SetupOptions, log: &Log) -> Result<String, String> {
    let out_exe = opts.out_exe.clone();
    if out_exe.as_os_str().is_empty() {
        return Err("output installer path is empty".to_string());
    }
    let work = core::workflow_dir("capture");
    let zip_path = work.join(format!("{}.zip", scratch_name("_payload")));
    let mut created_out = false;
    let result = build_setup_inner(opts, log, &out_exe, &work, &zip_path, &mut created_out);
    let _ = fs::remove_file(&zip_path);
    if result.is_err() {
        if created_out {
            let _ = fs::remove_file(&out_exe);
        }
        if progress::cancelled() {
            return Err(progress::CANCELLED.to_string());
        }
    }
    result
}

fn build_setup_inner(
    opts: SetupOptions,
    log: &Log,
    out_exe: &Path,
    work: &Path,
    zip_path: &Path,
    created_out: &mut bool,
) -> Result<String, String> {
    progress::check()?;
    let out_exe = out_exe.to_path_buf();
    let admin = needs_admin(&opts);
    if admin && !opts.scope.eq_ignore_ascii_case("admin") {
        log("Installer will request administrator rights for OS integration.");
    }

    let stub = stub_with_icon(work, log);
    progress::check()?;
    let zip_len = if let Some(msi) = &opts.msi {
        let stage = stage_msi(msi, log)?;
        let packed = zip_dir(&stage, zip_path);
        let _ = fs::remove_dir_all(&stage);
        packed?
    } else {
        let payload = opts
            .payload_dir
            .as_ref()
            .ok_or_else(|| "payload dir not found".to_string())?;
        if !payload.is_dir() {
            return Err(format!("payload dir not found: {}", payload.display()));
        }
        log(&format!(
            "Packing payload ({} files)...",
            core::file_count(payload)
        ));
        zip_dir(payload, zip_path)?
    };
    progress::check()?;

    let manifest = manifest_from(&opts, admin);
    let json = serde_json::to_vec_pretty(&manifest)
        .map_err(|e| format!("Cannot serialise setup manifest: {}", e))?;
    let _ = fs::write(work.join("last_setup.json"), &json);

    if let Some(parent) = out_exe.parent() {
        if !parent.as_os_str().is_empty() {
            core::ensure_dir(parent);
        }
    }
    let mut out = BufWriter::new(
        File::create(&out_exe)
            .map_err(|e| format!("Cannot create {}: {}", out_exe.display(), e))?,
    );
    *created_out = true;
    out.write_all(&stub)
        .and_then(|_| out.write_all(&json))
        .map_err(|e| format!("Cannot write installer: {}", e))?;
    let mut payload =
        File::open(zip_path).map_err(|e| format!("Cannot reopen staged payload: {}", e))?;
    let mut buffer = vec![0u8; 256 * 1024];
    loop {
        progress::check()?;
        let read = payload
            .read(&mut buffer)
            .map_err(|e| format!("Cannot read staged payload: {}", e))?;
        if read == 0 {
            break;
        }
        out.write_all(&buffer[..read])
            .map_err(|e| format!("Cannot append payload to installer: {}", e))?;
    }
    let trailer = Trailer {
        stub_len: stub.len() as u64,
        manifest_len: json.len() as u64,
        zip_len,
        version: FORMAT_VERSION,
        flags: 0,
    };
    let mut tail = Vec::with_capacity(pusa_shared::FOOTER_LEN);
    write_trailer(&mut tail, &trailer);
    out.write_all(&tail)
        .map_err(|e| format!("Cannot write installer trailer: {}", e))?;
    out.flush()
        .map_err(|e| format!("Cannot finish installer: {}", e))?;

    let _ = fs::remove_file(zip_path);
    log(&format!(
        "Installer created: {} ({})",
        out_exe.display(),
        core::human_size(fs::metadata(&out_exe).map(|m| m.len()).unwrap_or(0))
    ));
    Ok(out_exe.to_string_lossy().to_string())
}

/// Copy a source app folder into a payload dir, dropping stale installer remnants.
pub fn stage_payload(src: &Path, dst: &Path, log: Option<&Log>) -> Result<(), String> {
    let _ = fs::remove_dir_all(dst);
    core::ensure_dir(dst);
    for entry in walkdir::WalkDir::new(src).into_iter().flatten() {
        progress::check()?;
        let rel = match entry.path().strip_prefix(src) {
            Ok(r) => r,
            Err(_) => continue,
        };
        let target = dst.join(rel);
        if entry.file_type().is_dir() {
            let _ = fs::create_dir_all(&target);
            continue;
        }
        if let Some(parent) = target.parent() {
            let _ = fs::create_dir_all(parent);
        }
        if let Some(name) = target.file_name() {
            let low = name.to_string_lossy().to_lowercase();
            if low.starts_with("unins000") || low.starts_with("uninstall") {
                continue;
            }
        }
        if let Err(e) = fs::copy(entry.path(), &target) {
            if let Some(log) = log {
                log(&format!(
                    "WARNING: could not copy {} ({})",
                    entry.path().display(),
                    e
                ));
            }
        }
    }
    Ok(())
}
