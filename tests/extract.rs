use std::fs;
use std::sync::Arc;

use pusa::{core, extract};

/// The outer PickMeApp setup is an NSIS installer. Extraction must work
/// without 7-Zip or any other external tool.
#[test]
fn extracts_embedded_tap_from_nsis_setup() {
    let fixture = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests")
        .join("fixtures")
        .join("nsis-fixture.exe");
    assert!(
        fixture.is_file(),
        "missing test fixture: {}",
        fixture.display()
    );

    let out = std::env::temp_dir().join(format!("pusa_nsis_extract_{}", std::process::id()));
    let _ = fs::remove_dir_all(&out);
    let log: core::Log = Arc::new(|_| {});

    let count = extract::extract_setup(&fixture, &out, &log).expect("extraction failed");
    assert!(count >= 1, "no files were extracted");

    let tap = core::find_file_by_ext(&out, ".tap").expect("no .tap extracted");
    let bytes = fs::read(&tap).unwrap();
    assert!(
        bytes
            .windows(b"PUSA-NSIS-EXTRACT-TEST".len())
            .any(|w| w == b"PUSA-NSIS-EXTRACT-TEST"),
        "unexpected .tap contents: {:?}",
        String::from_utf8_lossy(&bytes)
    );

    let _ = fs::remove_dir_all(&out);
}

/// Non-NSIS self-extractors fall back to the `tar.exe` bundled with Windows.
#[test]
fn extracts_zip_with_windows_tar() {
    if extract::find_tar().is_none() {
        eprintln!("skipping: Windows tar.exe not available");
        return;
    }
    let fixture = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests")
        .join("fixtures")
        .join("sample.zip");
    let out = std::env::temp_dir().join(format!("pusa_zip_extract_{}", std::process::id()));
    let _ = fs::remove_dir_all(&out);
    let log: core::Log = Arc::new(|_| {});

    let count = extract::extract_setup(&fixture, &out, &log).expect("zip extraction failed");
    assert_eq!(count, 1);
    assert!(out.join("sample.tap").is_file());
    let _ = fs::remove_dir_all(&out);
}
