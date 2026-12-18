//! Builds the Rust installer runtime (`pusa-installer`) and embeds it into the
//! GUI executable, so `setup.rs` can append a manifest and payload to it.

use std::env;
use std::fs;
use std::path::PathBuf;
use std::process::Command;

mod windows_resources {
    include!("assets/build/windows_resources.rs");
}

use windows_resources::{embed_windows_identity, WinIdentity};

fn main() {
    embed_windows_identity(WinIdentity {
        manifest: "assets/windows/pusa.manifest",
        description: "PickUsSomeApp",
        internal_name: "pusa",
        original_filename: "pusa.exe",
        product: "PickUsSomeApp",
        company: "Amen",
        icon: Some("assets/PUSA.ico"),
        bin: Some("pusa"),
    });

    let manifest_dir = PathBuf::from(env::var("CARGO_MANIFEST_DIR").unwrap());
    let out_dir = PathBuf::from(env::var("OUT_DIR").unwrap());
    let cargo = env::var("CARGO").unwrap_or_else(|_| "cargo".to_string());

    for path in [
        manifest_dir.join("installer").join("src"),
        manifest_dir.join("installer").join("build.rs"),
        manifest_dir.join("shared").join("src"),
        manifest_dir.join("installer").join("Cargo.toml"),
        manifest_dir.join("shared").join("Cargo.toml"),
        manifest_dir.join("assets").join("windows"),
        manifest_dir.join("assets").join("build"),
    ] {
        println!("cargo:rerun-if-changed={}", path.display());
    }

    let target_dir = out_dir.join("installer-target");
    let status = Command::new(&cargo)
        .arg("build")
        .arg("-p")
        .arg("pusa-installer")
        .arg("--release")
        .arg("--manifest-path")
        .arg(manifest_dir.join("Cargo.toml"))
        .env("CARGO_TARGET_DIR", &target_dir)
        .status();

    let status = match status {
        Ok(s) => s,
        Err(e) => fail(&format!(
            "could not run cargo to build the installer stub: {e}"
        )),
    };
    if !status.success() {
        fail("the installer stub failed to compile");
    }

    let built = target_dir.join("release").join("pusa-installer.exe");
    if !built.is_file() {
        fail(&format!(
            "installer stub was not produced at {}",
            built.display()
        ));
    }
    let dest = out_dir.join("pusa-installer.exe");
    fs::copy(&built, &dest)
        .unwrap_or_else(|e| fail(&format!("could not copy installer stub into OUT_DIR: {e}")));
    println!("cargo:rerun-if-changed={}", built.display());
}

fn fail(message: &str) -> ! {
    eprintln!("error: {message}");
    std::process::exit(1);
}
