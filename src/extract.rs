//! Extraction of PickMeApp packed setups without third-party tools.
//!
//! A PickMeApp `*_packed_*.exe` is an NSIS installer that carries the `.tap`
//! payload as an embedded file. Windows has no built-in NSIS reader, so the
//! container is decoded in-process by the pure-Rust `nsis` parser: no 7-Zip,
//! no helper process, nothing to install.
//!
//! If the outer file turns out to be a different self-extracting archive
//! (RAR/ZIP/7z SFX, as used by some PickMeApp builds), the `tar.exe` that ships
//! with Windows 10 1803+ is used. 7-Zip is only consulted as a last resort when
//! it happens to be installed, never required.

use std::fs;
use std::io::Read;
use std::path::{Component, Path, PathBuf};

use crate::core::{self, Log};

/// Extract every file from `archive` into `outdir`. Returns the file count.
pub fn extract_setup(archive: &Path, outdir: &Path, log: &Log) -> Result<usize, String> {
    core::ensure_dir(outdir);

    let nsis_err = if has_nsis_signature(archive) {
        let data = fs::read(archive)
            .map_err(|e| format!("Could not read {}: {}", archive.display(), e))?;
        match extract_nsis(&data, outdir, log) {
            Ok(n) if n > 0 => {
                log(&format!(
                    "Extracted {} file(s) from the NSIS setup (built-in parser).",
                    n
                ));
                return Ok(n);
            }
            Ok(_) => "no embedded files".to_string(),
            Err(e) => e,
        }
    } else {
        "no NSIS signature".to_string()
    };
    log(&format!(
        "Not an NSIS payload ({}); trying the Windows tar extractor.",
        nsis_err
    ));

    // Windows' own bsdtar handles ZIP, RAR, RAR5, 7z and CAB self-extractors.
    if let Some(tar) = find_tar() {
        let cmd = vec![
            tar.to_string_lossy().to_string(),
            "-xf".to_string(),
            archive.to_string_lossy().to_string(),
            "-C".to_string(),
            outdir.to_string_lossy().to_string(),
        ];
        match core::run(&cmd, None, log, None) {
            Ok(0) => {
                let n = count_files(outdir);
                log(&format!(
                    "Extracted {} file(s) with the Windows tar extractor.",
                    n
                ));
                return Ok(n);
            }
            Ok(code) => log(&format!("Windows tar exited with code {}.", code)),
            Err(e) => log(&format!("Windows tar failed: {}", e)),
        }
    } else {
        log("Windows tar.exe was not found.");
    }

    // Optional legacy fallback; the app works without it.
    if core::find_7z().is_some() {
        log("Trying 7-Zip as an optional fallback.");
        match core::extract_with_7z(archive, outdir, log) {
            Ok(0) => return Ok(count_files(outdir)),
            Ok(code) => log(&format!("7-Zip exited with code {}.", code)),
            Err(e) => log(&format!("7-Zip failed: {}", e)),
        }
    }

    Err(format!(
        "Could not extract {}: not a supported setup file.",
        archive.display()
    ))
}

/// NSIS writes the `NullsoftInst` magic into the first header, right behind the
/// PE stub. Checking a small prefix avoids loading multi-gigabyte RAR/ZIP SFX
/// files into memory just to rule out NSIS.
fn has_nsis_signature(path: &Path) -> bool {
    const MAGIC: &[u8] = b"NullsoftInst";
    let Ok(mut file) = fs::File::open(path) else {
        return false;
    };
    let mut head = [0u8; 4096];
    let Ok(n) = file.read(&mut head) else {
        return false;
    };
    head[..n].windows(MAGIC.len()).any(|w| w == MAGIC)
}

fn extract_nsis(data: &[u8], outdir: &Path, log: &Log) -> Result<usize, String> {
    let installer = nsis::NsisInstaller::from_bytes(data).map_err(|e| e.to_string())?;
    log(&format!(
        "NSIS {:?}, {:?} {:?} compression.",
        installer.version(),
        installer.compression(),
        installer.compression_mode()
    ));

    let mut written = 0usize;
    for entry in installer.files() {
        let file = match entry {
            Ok(f) => f,
            Err(e) => {
                log(&format!("Skipping unreadable NSIS entry: {}", e));
                continue;
            }
        };
        let rel = match file.dest_path() {
            Ok(p) => p.to_path(),
            Err(e) => {
                log(&format!("Skipping NSIS entry without a name: {}", e));
                continue;
            }
        };
        let Some(rel) = safe_relative(&rel) else {
            log(&format!("Skipping unsafe NSIS path: {}", rel));
            continue;
        };
        let dest = outdir.join(&rel);
        if let Some(parent) = dest.parent() {
            core::ensure_dir(parent);
        }
        match file.decompress() {
            Ok(bytes) => match fs::write(&dest, &bytes) {
                Ok(()) => {
                    written += 1;
                    log(&format!(
                        "  {} ({} bytes)",
                        rel.to_string_lossy(),
                        bytes.len()
                    ));
                }
                Err(e) => log(&format!("  could not write {}: {}", dest.display(), e)),
            },
            Err(e) => log(&format!(
                "  could not decompress {}: {}",
                rel.to_string_lossy(),
                e
            )),
        }
    }
    Ok(written)
}

/// Build a relative path that stays inside the output directory.
fn safe_relative(name: &str) -> Option<PathBuf> {
    let mut out = PathBuf::new();
    for part in name.split(['\\', '/']) {
        let part = part.trim();
        if part.is_empty() || part == "." {
            continue;
        }
        if part == ".." {
            return None;
        }
        out.push(part);
    }
    if out.as_os_str().is_empty() {
        return None;
    }
    if out
        .components()
        .any(|c| !matches!(c, Component::Normal(_) | Component::CurDir))
    {
        return None;
    }
    Some(out)
}

/// Locate the `tar.exe` that ships with Windows.
pub fn find_tar() -> Option<PathBuf> {
    let mut cands: Vec<PathBuf> = Vec::new();
    if let Ok(root) = std::env::var("SystemRoot") {
        if !root.trim().is_empty() {
            cands.push(PathBuf::from(&root).join("System32").join("tar.exe"));
        }
    }
    cands.push(PathBuf::from(r"C:\Windows\System32\tar.exe"));
    if let Ok(path) = std::env::var("PATH") {
        for dir in path.split(';') {
            if !dir.trim().is_empty() {
                cands.push(PathBuf::from(dir).join("tar.exe"));
            }
        }
    }
    cands.into_iter().find(|p| p.is_file())
}

fn count_files(dir: &Path) -> usize {
    walkdir::WalkDir::new(dir)
        .into_iter()
        .flatten()
        .filter(|e| e.file_type().is_file())
        .count()
}

#[cfg(test)]
mod tests {
    use super::safe_relative;

    #[test]
    fn rejects_traversal_and_absolute_paths() {
        assert!(safe_relative(r"..\..\Windows\System32\evil.dll").is_none());
        assert!(safe_relative(r"C:\Windows\evil.dll").is_none());
        assert!(safe_relative("").is_none());
        assert_eq!(
            safe_relative(r"Data\Sub\file.txt")
                .unwrap()
                .to_string_lossy()
                .replace('\\', "/"),
            "Data/Sub/file.txt"
        );
    }
}
