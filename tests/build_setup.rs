use std::fs;
use std::sync::Arc;

use pusa::core;
use pusa::setup::{self, SetupOptions, Shortcut};

#[test]
fn builds_a_real_rust_installer() {
    let root = std::env::temp_dir().join(format!("pusa_build_test_{}", std::process::id()));
    let _ = fs::remove_dir_all(&root);
    let payload = root.join("payload");
    fs::create_dir_all(&payload).unwrap();
    fs::write(payload.join("readme.txt"), "hello from pusa rust").unwrap();
    fs::write(payload.join("TestApp.exe"), b"MZ").unwrap();

    let out = root.join("TestApp_Setup.exe");
    let opts = SetupOptions {
        app_name: "Pusa Test".to_string(),
        publisher: "Pusa".to_string(),
        version: "1.2.3.4".to_string(),
        scope: "user".to_string(),
        payload_dir: Some(payload),
        reg_keys: Vec::new(),
        main_exe_rel: Some("TestApp.exe".to_string()),
        shortcuts: vec![
            Shortcut {
                kind: "startmenu".to_string(),
                name: "Pusa Test".to_string(),
                target_rel: String::new(),
                args: String::new(),
            },
            Shortcut {
                kind: "desktop".to_string(),
                name: "Pusa Test".to_string(),
                target_rel: String::new(),
                args: String::new(),
            },
        ],
        out_exe: out.clone(),
        ..Default::default()
    };
    let log: core::Log = Arc::new(|_| {});
    setup::build_setup(opts, &log).expect("build_setup failed");
    assert!(out.is_file(), "installer was not produced");
    assert!(
        fs::metadata(&out).unwrap().len() > 10_000,
        "installer suspiciously small"
    );

    let data = fs::read(&out).unwrap();
    assert_eq!(
        &data[data.len() - 8..],
        b"PUSAINST",
        "trailer magic missing"
    );
    let (trailer, manifest, zip) =
        pusa::pusa_shared::split_package(&data).expect("package sections are invalid");
    assert!(trailer.stub_len > 0 && trailer.manifest_len > 0 && !zip.is_empty());
    let text = String::from_utf8_lossy(manifest);
    assert!(text.contains("\"app_name\": \"Pusa Test\""));
    assert!(text.contains("\"exe_rel\": \"TestApp.exe\""));

    let staged = core::data_dir()
        .join("work")
        .join("capture")
        .join("last_setup.json");
    assert!(staged.is_file(), "last_setup.json was not kept");
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn silent_install_and_uninstall_roundtrip() {
    let root = std::env::temp_dir().join(format!("pusa_install_test_{}", std::process::id()));
    let _ = fs::remove_dir_all(&root);
    let payload = root.join("payload");
    fs::create_dir_all(&payload).unwrap();
    fs::write(payload.join("app.txt"), "installed by the rust stub").unwrap();
    fs::write(payload.join("Tool.exe"), b"MZ").unwrap();

    let out = root.join("Tool_Setup.exe");
    let install_dir = root.join("installed");
    let opts = SetupOptions {
        app_name: "Pusa Smoke Test".to_string(),
        publisher: "Pusa".to_string(),
        version: "1.0.0.0".to_string(),
        scope: "user".to_string(),
        payload_dir: Some(payload),
        main_exe_rel: Some("Tool.exe".to_string()),
        out_exe: out.clone(),
        ..Default::default()
    };
    let log: core::Log = Arc::new(|_| {});
    setup::build_setup(opts, &log).expect("build_setup failed");

    let status = std::process::Command::new(&out)
        .arg("/S")
        .arg(format!("/D={}", install_dir.display()))
        .status()
        .expect("cannot run the generated setup");
    assert!(status.success(), "silent install failed");

    assert_eq!(
        fs::read_to_string(install_dir.join("app.txt")).unwrap(),
        "installed by the rust stub"
    );
    let uninstaller = install_dir.join("Uninstall.exe");
    assert!(uninstaller.is_file(), "uninstaller was not written");

    let status = std::process::Command::new(&uninstaller)
        .arg("/S")
        .status()
        .expect("cannot run the uninstaller");
    assert!(status.success(), "silent uninstall failed");

    let mut removed = false;
    for _ in 0..120 {
        if !install_dir.exists() {
            removed = true;
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(250));
    }
    assert!(removed, "the uninstaller did not remove the install folder");

    let _ = fs::remove_dir_all(&root);
}

#[test]
fn restores_captured_appdata_into_the_user_profile() {
    let root =
        std::env::temp_dir().join(format!("pusa_appdata_install_test_{}", std::process::id()));
    let _ = fs::remove_dir_all(&root);
    let payload = root.join("payload");
    fs::create_dir_all(payload.join("_pusa/appdata/Roaming/TestMail")).unwrap();
    fs::create_dir_all(payload.join("_pusa/appdata/Local/TestMail")).unwrap();
    fs::create_dir_all(payload.join("_pusa/appdata/LocalLow/TestMail")).unwrap();
    fs::write(
        payload.join("_pusa/appdata/Roaming/TestMail/config.json"),
        "{\"account\":\"saved\"}",
    )
    .unwrap();
    fs::write(
        payload.join("_pusa/appdata/Local/TestMail/cache.bin"),
        "local",
    )
    .unwrap();
    fs::write(
        payload.join("_pusa/appdata/LocalLow/TestMail/low.txt"),
        "low",
    )
    .unwrap();
    fs::write(payload.join("TestMail.exe"), b"MZ").unwrap();

    let fake_profile = root.join("profile");
    let fake_roaming = fake_profile.join("AppData").join("Roaming");
    let fake_local = fake_profile.join("AppData").join("Local");
    let fake_locallow = fake_profile.join("AppData").join("LocalLow");
    for dir in [&fake_roaming, &fake_local, &fake_locallow] {
        fs::create_dir_all(dir).unwrap();
    }

    let out = root.join("TestMail_Setup.exe");
    let install_dir = root.join("installed");
    let opts = SetupOptions {
        app_name: "Pusa AppData Test".to_string(),
        publisher: "Pusa".to_string(),
        version: "1.0.0.0".to_string(),
        scope: "user".to_string(),
        payload_dir: Some(payload),
        main_exe_rel: Some("TestMail.exe".to_string()),
        out_exe: out.clone(),
        ..Default::default()
    };
    let log: core::Log = Arc::new(|_| {});
    setup::build_setup(opts, &log).expect("build_setup failed");

    let status = std::process::Command::new(&out)
        .env("APPDATA", &fake_roaming)
        .env("LOCALAPPDATA", &fake_local)
        .env("USERPROFILE", &fake_profile)
        .arg("/S")
        .arg(format!("/D={}", install_dir.display()))
        .status()
        .expect("cannot run the generated setup");
    assert!(status.success(), "silent install failed");

    assert_eq!(
        fs::read_to_string(fake_roaming.join("TestMail").join("config.json")).unwrap(),
        "{\"account\":\"saved\"}"
    );
    assert_eq!(
        fs::read_to_string(fake_local.join("TestMail").join("cache.bin")).unwrap(),
        "local"
    );
    assert_eq!(
        fs::read_to_string(fake_locallow.join("TestMail").join("low.txt")).unwrap(),
        "low"
    );
    assert!(
        !install_dir.join("_pusa").exists(),
        "internal metadata folders must not be extracted into the program folder"
    );

    let status = std::process::Command::new(install_dir.join("Uninstall.exe"))
        .env("APPDATA", &fake_roaming)
        .env("LOCALAPPDATA", &fake_local)
        .env("USERPROFILE", &fake_profile)
        .arg("/S")
        .status()
        .expect("cannot run the uninstaller");
    assert!(status.success(), "silent uninstall failed");
    let mut removed = false;
    for _ in 0..120 {
        if !install_dir.exists() {
            removed = true;
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(250));
    }
    assert!(removed, "the uninstaller did not remove the install folder");
    assert!(
        fake_roaming.join("TestMail").join("config.json").is_file(),
        "uninstall must keep the user's AppData"
    );

    let _ = fs::remove_dir_all(&root);
}

#[test]
fn builds_a_store_setup_manifest_without_copying_program_files() {
    use pusa::pusa_shared::StoreData;

    let root = std::env::temp_dir().join(format!("pusa_store_setup_test_{}", std::process::id()));
    let _ = fs::remove_dir_all(&root);
    let pfn = "Publisher.ExampleApp_abc123";
    let payload = root.join("payload");
    let state = payload
        .join("_pusa/appdata/Local/Packages")
        .join(pfn)
        .join("LocalState");
    fs::create_dir_all(&state).unwrap();
    fs::write(state.join("settings.json"), "{\"saved\":true}").unwrap();

    let out = root.join("StoreApp_Setup.exe");
    let opts = SetupOptions {
        app_name: "Store Example".to_string(),
        publisher: "Example Publisher".to_string(),
        version: "1.2.3.4".to_string(),
        scope: "user".to_string(),
        payload_dir: Some(payload),
        main_exe_rel: None,
        out_exe: out.clone(),
        store: Some(StoreData {
            package_family_name: pfn.to_string(),
            package_name: "Publisher.ExampleApp".to_string(),
            package_full_name: "Publisher.ExampleApp_1.2.3.4_x64__abc123".to_string(),
            product_id: "9NKSQGP7F2NH".to_string(),
            display_name: "Store Example".to_string(),
            publisher: "Example Publisher".to_string(),
            version: "1.2.3.4".to_string(),
        }),
        ..Default::default()
    };
    let log: core::Log = Arc::new(|_| {});
    setup::build_setup(opts, &log).expect("store build_setup failed");
    let data = fs::read(&out).unwrap();
    let (_, manifest_bytes, zip) =
        pusa::pusa_shared::split_package(&data).expect("store package invalid");
    let manifest: pusa::pusa_shared::Manifest =
        serde_json::from_slice(manifest_bytes).expect("store manifest is not JSON");
    assert!(manifest.is_store());
    assert!(!manifest.admin, "Store setups must not ask for admin");
    assert!(manifest.exe_rel.is_empty());
    assert_eq!(manifest.dir_kind, pusa::pusa_shared::DirKind::LocalAppData);
    assert_eq!(manifest.dir_suffix, r"Programs\PUSA\Store Example");
    let store = manifest.store.unwrap();
    assert_eq!(store.package_family_name, pfn);
    assert_eq!(store.product_id, "9NKSQGP7F2NH");
    assert!(!zip.is_empty());

    let mut archive = zip::ZipArchive::new(std::io::Cursor::new(zip)).unwrap();
    let entry = format!("_pusa/appdata/Local/Packages/{pfn}/LocalState/settings.json");
    let mut file = archive
        .by_name(&entry)
        .expect("package state missing from payload");
    let mut text = String::new();
    std::io::Read::read_to_string(&mut file, &mut text).unwrap();
    assert_eq!(text, "{\"saved\":true}");

    let _ = fs::remove_dir_all(&root);
}

#[test]
fn store_setup_replaces_stale_package_data_and_restores_captured_data() {
    use pusa::pusa_shared::StoreData;

    let installed = pusa::store::list_store_apps();
    let preferred = [
        "Microsoft.WindowsCalculator_8wekyb3d8bbwe",
        "Microsoft.WindowsNotepad_8wekyb3d8bbwe",
        "Microsoft.Paint_8wekyb3d8bbwe",
        "Microsoft.ScreenSketch_8wekyb3d8bbwe",
    ];
    let pfn = preferred
        .iter()
        .find(|wanted| {
            installed
                .iter()
                .any(|app| app.package_family_name.eq_ignore_ascii_case(wanted))
        })
        .map(|name| name.to_string())
        .or_else(|| {
            installed
                .iter()
                .find(|app| !app.package_family_name.trim().is_empty())
                .map(|app| app.package_family_name.clone())
        })
        .expect("no installed Microsoft Store package is available for this test");

    let root = std::env::temp_dir().join(format!("pusa_store_restore_test_{}", std::process::id()));
    let _ = fs::remove_dir_all(&root);
    let payload = root.join("payload");
    let captured = payload.join("_pusa/appdata/Local/Packages").join(&pfn);
    fs::create_dir_all(captured.join("LocalState/sessions/captured")).unwrap();
    fs::create_dir_all(captured.join("LocalCache/EBWebView/Default/Network")).unwrap();
    fs::write(
        captured.join("LocalState/sessions/captured/session.db"),
        "captured-session",
    )
    .unwrap();
    fs::write(
        captured.join("LocalCache/EBWebView/Default/Network/Cookies"),
        "captured-cookies",
    )
    .unwrap();

    let fake_profile = root.join("profile");
    let fake_roaming = fake_profile.join("AppData/Roaming");
    let fake_local = fake_profile.join("AppData/Local");
    let stale = fake_local.join("Packages").join(&pfn);
    fs::create_dir_all(stale.join("LocalState/sessions/fresh")).unwrap();
    fs::create_dir_all(stale.join("LocalCache/EBWebView/Default/Cache/Cache_Data")).unwrap();
    fs::write(
        stale.join("LocalState/sessions/fresh/fresh.db"),
        "fresh-session",
    )
    .unwrap();
    fs::write(
        stale.join("LocalCache/EBWebView/Default/Cache/Cache_Data/f_000001"),
        "stale-cache",
    )
    .unwrap();

    let app_name = format!("PUSA Store Restore Test {}", std::process::id());
    let out = root.join("StoreRestore_Setup.exe");
    let opts = SetupOptions {
        app_name: app_name.clone(),
        publisher: "Pusa".to_string(),
        version: "1.0.0.0".to_string(),
        scope: "user".to_string(),
        payload_dir: Some(payload),
        main_exe_rel: None,
        out_exe: out.clone(),
        store: Some(StoreData {
            package_family_name: pfn.clone(),
            package_name: pfn.split('_').next().unwrap_or(&pfn).to_string(),
            package_full_name: format!("{pfn}_1.0.0.0_x64__test"),
            product_id: "9NKSQGP7F2NH".to_string(),
            display_name: "Store Test App".to_string(),
            publisher: "Example".to_string(),
            version: "1.0.0.0".to_string(),
        }),
        ..Default::default()
    };
    let log: core::Log = Arc::new(|_| {});
    setup::build_setup(opts, &log).expect("store restore build_setup failed");

    let status = std::process::Command::new(&out)
        .env("APPDATA", &fake_roaming)
        .env("LOCALAPPDATA", &fake_local)
        .env("USERPROFILE", &fake_profile)
        .arg("/S")
        .status()
        .expect("cannot run the generated store setup");
    assert!(
        status.success(),
        "silent store restore failed (see PUSA_Setup.log)"
    );

    let install_dir = fake_local.join("Programs").join("PUSA").join(&app_name);
    assert!(!install_dir.join("_pusa").exists());
    assert_eq!(
        fs::read_to_string(stale.join("LocalState/sessions/captured/session.db")).unwrap(),
        "captured-session"
    );
    assert_eq!(
        fs::read_to_string(stale.join("LocalCache/EBWebView/Default/Network/Cookies")).unwrap(),
        "captured-cookies"
    );
    assert!(
        !stale.join("LocalState/sessions/fresh/fresh.db").exists(),
        "freshly created session must not survive the restore"
    );
    assert!(
        !stale.join("LocalCache/EBWebView/Default/Cache").exists(),
        "freshly created cache must not survive the restore"
    );

    let status = std::process::Command::new(install_dir.join("Uninstall.exe"))
        .env("APPDATA", &fake_roaming)
        .env("LOCALAPPDATA", &fake_local)
        .env("USERPROFILE", &fake_profile)
        .arg("/S")
        .status()
        .expect("cannot run the store uninstaller");
    assert!(status.success(), "silent store uninstall failed");

    let mut removed = false;
    for _ in 0..120 {
        if !install_dir.exists() {
            removed = true;
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(250));
    }
    assert!(
        removed,
        "store uninstaller did not remove the management folder"
    );
    assert!(
        !stale
            .join("LocalState/sessions/captured/session.db")
            .exists(),
        "store uninstaller must remove restored package data"
    );
    assert!(
        !stale
            .join("LocalCache/EBWebView/Default/Network/Cookies")
            .exists(),
        "store uninstaller must remove restored package data"
    );

    let _ = fs::remove_dir_all(&root);
}

#[test]
fn refuses_protected_install_folder() {
    let root = std::env::temp_dir().join(format!("pusa_guard_test_{}", std::process::id()));
    let _ = fs::remove_dir_all(&root);
    let payload = root.join("payload");
    fs::create_dir_all(&payload).unwrap();
    fs::write(payload.join("Tool.exe"), b"MZ").unwrap();

    let out = root.join("Guard_Setup.exe");
    let fake_profile = root.join("profile");
    let fake_desktop = fake_profile.join("Desktop");
    fs::create_dir_all(&fake_desktop).unwrap();
    fs::write(fake_desktop.join("keep.txt"), "do not delete me").unwrap();

    let opts = SetupOptions {
        app_name: "Pusa Guard Test".to_string(),
        publisher: "Pusa".to_string(),
        version: "1.0.0.0".to_string(),
        scope: "user".to_string(),
        payload_dir: Some(payload),
        main_exe_rel: Some("Tool.exe".to_string()),
        out_exe: out.clone(),
        ..Default::default()
    };
    let log: core::Log = Arc::new(|_| {});
    setup::build_setup(opts, &log).expect("build_setup failed");

    // Pretend this temp folder is the user's profile so `Desktop` is protected.
    let status = std::process::Command::new(&out)
        .env("USERPROFILE", &fake_profile)
        .arg("/S")
        .arg(format!("/D={}", fake_desktop.display()))
        .status()
        .expect("cannot run the generated setup");
    assert!(
        !status.success(),
        "setup must refuse a protected install folder"
    );
    assert!(
        fake_desktop.join("keep.txt").is_file(),
        "existing files in a protected folder must survive"
    );
    assert!(
        !fake_desktop.join("Uninstall.exe").exists(),
        "nothing should be installed into a protected folder"
    );
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn legacy_tap_parser_roundtrip() {
    use std::io::Write;

    let root = std::env::temp_dir().join(format!("pusa_tap_test_{}", std::process::id()));
    let _ = fs::remove_dir_all(&root);
    fs::create_dir_all(&root).unwrap();

    let name = r"Folder\Sub\hello.txt";
    let mut record = Vec::new();
    record.extend_from_slice(b"F\0o\0l\0d\0e\0r\0\\\0");
    for u in name.encode_utf16() {
        record.extend_from_slice(&u.to_le_bytes());
    }
    record.extend_from_slice(&[0u8; 20]);
    let mut z = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::default());
    z.write_all(b"payload contents").unwrap();
    let compressed = z.finish().unwrap();
    record.extend_from_slice(&(compressed.len() as u32).to_le_bytes());
    record.extend_from_slice(&compressed);

    let tap = root.join("x.tap");
    fs::write(&tap, &record).unwrap();
    let out = root.join("out");
    let log: core::Log = Arc::new(|_| {});
    let n = pusa::tap::reverse_tap(&tap, &out, &log).unwrap();
    assert_eq!(n, 1);
    assert_eq!(
        fs::read_to_string(out.join("Sub").join("hello.txt")).unwrap(),
        "payload contents"
    );
    let _ = fs::remove_dir_all(&root);
}
