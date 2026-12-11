//! Unpack a PickMeApp setup and repack its payload as a standalone setup.

use std::fs;
use std::path::{Path, PathBuf};

use crate::core::{self, Log};
use crate::progress;
use crate::setup;
use crate::tap;

fn unpack_packed_installer(
    packed_exe: &Path,
    work_dir: &Path,
    log: &Log,
) -> Result<(PathBuf, PathBuf), String> {
    let extract_dir = work_dir.join("outer");
    let _ = fs::remove_dir_all(&extract_dir);
    core::ensure_dir(&extract_dir);
    crate::extract::extract_setup(packed_exe, &extract_dir, log)?;
    let tap = core::find_file_by_ext(&extract_dir, ".tap")
        .ok_or_else(|| "No .tap payload found in the setup file.".to_string())?;
    log(&format!("Found .tap payload: {}", tap.display()));
    Ok((tap, extract_dir))
}

fn pick_main_exe(payload_root: &Path, app: &str) -> Option<PathBuf> {
    let mut cands: Vec<PathBuf> = Vec::new();
    for entry in walkdir::WalkDir::new(payload_root).into_iter().flatten() {
        if entry.file_type().is_file()
            && entry
                .file_name()
                .to_string_lossy()
                .to_lowercase()
                .ends_with(".exe")
        {
            cands.push(entry.path().to_path_buf());
        }
    }
    if cands.is_empty() {
        return None;
    }
    let appl: String = app
        .chars()
        .filter(|c| c.is_alphanumeric())
        .flat_map(char::to_lowercase)
        .collect();
    let score = |fp: &Path| -> i64 {
        let base = fp
            .file_stem()
            .map(|s| s.to_string_lossy().to_string())
            .unwrap_or_default();
        let bl: String = base
            .chars()
            .filter(|c| c.is_alphanumeric())
            .flat_map(char::to_lowercase)
            .collect();
        let mut s: i64 = if !appl.is_empty() && bl == appl {
            100
        } else if !appl.is_empty() && bl.contains(&appl) {
            60
        } else {
            0
        };
        let low = base.to_lowercase();
        if ["update", "unins", "setup", "reinstall"]
            .iter()
            .any(|t| low.contains(t))
        {
            s -= 40;
        }
        if let Ok(meta) = fs::metadata(fp) {
            s += (meta.len() / 1_048_576) as i64;
        }
        s
    };
    cands.into_iter().max_by_key(|p| score(p))
}

/// Skill 1 end-to-end: unpack a PickMeApp setup and emit a standalone installer.
pub fn repack_packed_installer(
    packed_exe: &Path,
    out_exe: &Path,
    app_name: Option<&str>,
    scope: &str,
    log: &Log,
) -> Result<String, String> {
    if !packed_exe.is_file() {
        return Err(format!("File not found: {}", packed_exe.display()));
    }

    let work = core::workflow_dir("unpack");
    progress::set(0.05, "Extracting the PickMeApp container");
    let (tap_path, _extract_dir) = unpack_packed_installer(packed_exe, &work, log)?;
    let payload_root = core::ensure_dir(&work.join("payload_root"));
    progress::set(0.30, "Decoding the .tap payload");
    tap::reverse_tap(&tap_path, &payload_root, log)?;
    progress::set(0.50, "Staging payload files");

    let app = app_name
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .unwrap_or_else(|| core::app_name_from_file(packed_exe));
    let main_exe = pick_main_exe(&payload_root, &app);

    let payload = work.join("payload");
    let _ = fs::remove_dir_all(&payload);
    core::ensure_dir(&payload);
    let mut entries: Vec<PathBuf> = fs::read_dir(&payload_root)
        .map(|rd| rd.flatten().map(|e| e.path()).collect())
        .unwrap_or_default();
    entries.sort();
    for src in entries {
        let name = match src.file_name() {
            Some(n) => n,
            None => continue,
        };
        let dst = payload.join(name);
        if src.is_dir() {
            setup::stage_payload(&src, &dst, Some(log))?;
        } else if let Err(e) = fs::copy(&src, &dst) {
            log(&format!(
                "WARNING: could not copy {} ({})",
                src.display(),
                e
            ));
        }
    }

    let main_rel = main_exe.as_deref().and_then(|exe| {
        core::rel_if_inside(&payload, exe)
            .or_else(|| core::rel_if_inside(&payload_root, exe))
            .map(|p| p.to_string_lossy().replace('\\', "/"))
    });
    log(&format!(
        "Main executable in payload: {}",
        main_rel.as_deref().unwrap_or("not detected")
    ));

    let mut shortcuts = Vec::new();
    if main_rel.is_some() {
        shortcuts.push(setup::Shortcut {
            kind: "startmenu".to_string(),
            name: app.clone(),
            target_rel: String::new(),
            args: String::new(),
        });
        shortcuts.push(setup::Shortcut {
            kind: "desktop".to_string(),
            name: app.clone(),
            target_rel: String::new(),
            args: String::new(),
        });
    }

    let opts = setup::SetupOptions {
        app_name: app.clone(),
        publisher: app.clone(),
        version: "1.0.0.0".to_string(),
        scope: if scope.is_empty() { "user" } else { scope }.to_string(),
        payload_dir: Some(payload),
        reg_keys: Vec::new(),
        main_exe_rel: main_rel,
        shortcuts,
        out_exe: out_exe.to_path_buf(),
        ..Default::default()
    };
    progress::scope("Packing the new setup", 0.65, 0.33, || {
        setup::build_setup(opts, log)
    })?;
    progress::set(0.99, "Finishing the setup");
    Ok(out_exe.to_string_lossy().to_string())
}
