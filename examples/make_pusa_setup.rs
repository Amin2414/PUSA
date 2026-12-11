//! Build `PUSA_Setup.exe` from a release `pusa.exe`.
//!
//! ```text
//! cargo run --release --example make_pusa_setup
//! cargo run --release --example make_pusa_setup -- path\to\pusa.exe dist\PUSA_Setup.exe
//! ```
//!
//! The payload contains the application, the legacy PUSA icon and nothing
//! else. The setup installs per user when run silently (no `/D=`), registers
//! itself in Apps & features, and creates desktop plus Start Menu shortcuts.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use pusa::core;
use pusa::setup::{self, SetupOptions, Shortcut};

fn main() {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let mut args = std::env::args().skip(1);
    let exe = args
        .next()
        .map(PathBuf::from)
        .unwrap_or_else(|| root.join("target").join("release").join("pusa.exe"));
    let out = args
        .next()
        .map(PathBuf::from)
        .unwrap_or_else(|| root.join("dist").join("PUSA_Setup.exe"));

    if let Err(e) = run(&root, &exe, &out) {
        eprintln!("error: {e}");
        std::process::exit(1);
    }
}

fn run(root: &Path, exe: &Path, out: &Path) -> Result<(), String> {
    if !exe.is_file() {
        return Err(format!(
            "release binary not found: {}\nBuild it with `cargo build --release` first.",
            exe.display()
        ));
    }
    let icon = root.join("assets").join("PUSA.ico");
    if !icon.is_file() {
        return Err(format!("legacy icon not found: {}", icon.display()));
    }

    let payload = root.join("work").join("pusa_setup").join("payload");
    let _ = fs::remove_dir_all(&payload);
    core::ensure_dir(&payload);
    fs::copy(exe, payload.join("pusa.exe"))
        .map_err(|e| format!("cannot stage {}: {e}", exe.display()))?;
    fs::copy(&icon, payload.join("PUSA.ico"))
        .map_err(|e| format!("cannot stage {}: {e}", icon.display()))?;
    fs::write(
        payload.join("README.txt"),
        "PickUsSomeApp (PUSA) - Rust port\r\n\r\n\
         Run pusa.exe to unpack PickMeApp setups, capture installed apps, or\r\n\
         back up applications into one .pusabackup file and restore them on\r\n\
         another PC without an internet connection.\r\n\
         Work files and pusa.log are kept in %LOCALAPPDATA%\\PickUsSomeApp when\r\n\
         the application is installed in a read-only folder such as Program Files.\r\n",
    )
    .map_err(|e| format!("cannot write payload README: {e}"))?;

    let log: core::Log = Arc::new(|line: &str| println!("{line}"));
    let opts = SetupOptions {
        app_name: "PUSA".to_string(),
        publisher: "Amen".to_string(),
        version: env!("CARGO_PKG_VERSION").to_string(),
        scope: "user".to_string(),
        payload_dir: Some(payload),
        main_exe_rel: Some("pusa.exe".to_string()),
        icon_rel: Some("PUSA.ico".to_string()),
        icon_source: Some(icon),
        uninstall_key: Some("PUSA".to_string()),
        shortcuts: vec![
            Shortcut {
                kind: "desktop".to_string(),
                name: "PUSA".to_string(),
                target_rel: String::new(),
                args: String::new(),
            },
            Shortcut {
                kind: "startmenu".to_string(),
                name: "PUSA".to_string(),
                target_rel: String::new(),
                args: String::new(),
            },
        ],
        out_exe: out.to_path_buf(),
        ..Default::default()
    };
    setup::build_setup(opts, &log)?;
    println!("PUSA setup written to {}", out.display());
    Ok(())
}
