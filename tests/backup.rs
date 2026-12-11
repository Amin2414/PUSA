use std::fs;
use std::sync::Arc;
use std::time::Duration;

use pusa::backup;
use pusa::capture::AppInfo;
use pusa::core;

/// Capture a throwaway application into a backup, delete the source files, and
/// restore it from the backup alone. This exercises the same code path the
/// Backup & restore tab uses for real applications.
#[test]
fn backup_roundtrip_restores_an_application_offline() {
    let root = std::env::temp_dir().join(format!("pusa_backup_roundtrip_{}", std::process::id()));
    let _ = fs::remove_dir_all(&root);
    let source = root.join("source");
    fs::create_dir_all(&source).unwrap();
    fs::write(source.join("probe.txt"), "restored from a PUSA backup").unwrap();
    fs::write(source.join("Probe.exe"), b"MZ").unwrap();

    let app = AppInfo {
        name: "Pusa Backup Probe".to_string(),
        version: "1.0.0".to_string(),
        publisher: "Amen".to_string(),
        install_location: source.to_string_lossy().to_string(),
        ..Default::default()
    };

    let out = root.join("probe.pusabackup");
    let log: core::Log = Arc::new(|_| {});
    backup::create_backup(&[app], &out, false, false, &log).expect("backup failed");
    assert!(out.is_file(), "backup file was not created");

    let manifest = backup::read_manifest(&out).expect("backup manifest is unreadable");
    assert_eq!(manifest.apps.len(), 1);
    assert_eq!(manifest.apps[0].name, "Pusa Backup Probe");
    assert!(!manifest.apps[0].include_appdata);
    assert!(!manifest.apps[0].include_registry);
    assert_eq!(manifest.apps[0].entry, "apps/app-0001.exe");

    // Remove the source folder: the restore must recreate it from the backup.
    fs::remove_dir_all(&source).unwrap();

    let summary =
        backup::restore_apps(&out, &manifest.apps, &log).expect("restore failed unexpectedly");
    assert!(
        summary.contains("Installed 1"),
        "unexpected summary: {summary}"
    );
    assert_eq!(
        fs::read_to_string(source.join("probe.txt")).unwrap(),
        "restored from a PUSA backup"
    );
    let uninstaller = source.join("Uninstall.exe");
    assert!(uninstaller.is_file(), "uninstaller was not written");

    let status = std::process::Command::new(&uninstaller)
        .arg("/S")
        .status()
        .expect("cannot run the uninstaller");
    assert!(status.success(), "silent uninstall failed");

    for _ in 0..120 {
        if !source.exists() {
            break;
        }
        std::thread::sleep(Duration::from_millis(250));
    }
    assert!(!source.exists(), "the uninstaller did not remove the app");
    let _ = fs::remove_dir_all(&root);
}
