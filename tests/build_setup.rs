use std::fs;
use std::path::PathBuf;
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

struct RegistryCleanup {
    keys: Vec<(winreg::HKEY, String)>,
    dir: PathBuf,
}

impl RegistryCleanup {
    fn new(dir: PathBuf) -> Self {
        Self {
            keys: Vec::new(),
            dir,
        }
    }

    fn key(&mut self, hive: winreg::HKEY, path: &str) {
        self.keys.push((hive, path.to_string()));
    }
}

impl Drop for RegistryCleanup {
    fn drop(&mut self) {
        for (hive, path) in &self.keys {
            let _ = winreg::RegKey::predef(*hive).delete_subkey_all(path);
        }
        let _ = fs::remove_dir_all(&self.dir);
    }
}

#[test]
fn data_only_restores_appdata_and_user_settings_without_touching_install() {
    use pusa::pusa_shared::{AppIdentity, RegKeyData, RegRoot, RegValueData, RegValueKind};
    use winreg::enums::{HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE};
    use winreg::RegKey;

    let pid = std::process::id();
    let root = std::env::temp_dir().join(format!("pusa_data_only_test_{pid}"));
    let _ = fs::remove_dir_all(&root);
    let mut cleanup = RegistryCleanup::new(root.clone());

    let app_name = format!("Pusa DataOnly Test {pid}");
    let existing_dir = root.join("existing");
    let captured_dir = root.join("captured");
    fs::create_dir_all(&existing_dir).unwrap();
    fs::write(existing_dir.join("App.exe"), b"official-binary").unwrap();
    fs::write(existing_dir.join("official.txt"), b"keep-official-file").unwrap();

    let official_uninstall =
        format!(r"Software\Microsoft\Windows\CurrentVersion\Uninstall\PusaOfficialDataOnly{pid}");
    let pusa_uninstall = format!(
        r"Software\Microsoft\Windows\CurrentVersion\Uninstall\PUSA {}",
        app_name
    );
    let settings_base = format!(r"Software\PusaDataOnlyTest{pid}");
    let settings_path = format!(r"{}\Settings", settings_base);
    let classes_path = format!(r"Software\Classes\PusaDataOnlyTest{pid}");
    let app_paths_path =
        format!(r"Software\Microsoft\Windows\CurrentVersion\App Paths\PusaDataOnlyFake{pid}.exe");
    let fake_uninstall =
        format!(r"Software\Microsoft\Windows\CurrentVersion\Uninstall\PusaCapturedDataOnly{pid}");
    let machine_path = format!(r"Software\PusaDataOnlyMachine{pid}");
    for path in [
        &official_uninstall,
        &pusa_uninstall,
        &settings_base,
        &classes_path,
        &app_paths_path,
        &fake_uninstall,
    ] {
        cleanup.key(HKEY_CURRENT_USER, path);
    }
    cleanup.key(HKEY_LOCAL_MACHINE, &machine_path);

    let hkcu = RegKey::predef(HKEY_CURRENT_USER);
    let (official_key, _) = hkcu.create_subkey(&official_uninstall).unwrap();
    let official_uninstall_string = format!("\"{}\\unins000.exe\"", existing_dir.display());
    official_key.set_value("DisplayName", &app_name).unwrap();
    official_key
        .set_value("DisplayVersion", &"3.0.0.0")
        .unwrap();
    official_key
        .set_value("Publisher", &"Official Publisher")
        .unwrap();
    official_key
        .set_value(
            "InstallLocation",
            &existing_dir.to_string_lossy().to_string(),
        )
        .unwrap();
    official_key
        .set_value("UninstallString", &official_uninstall_string)
        .unwrap();
    drop(official_key);

    let payload = root.join("payload");
    fs::create_dir_all(payload.join("_pusa/appdata/Roaming/DataOnlyProfile")).unwrap();
    fs::create_dir_all(payload.join("_pusa/appdata/Local/DataOnlyProfile")).unwrap();
    fs::write(
        payload.join("_pusa/appdata/Roaming/DataOnlyProfile/config.json"),
        "captured-roaming",
    )
    .unwrap();
    fs::write(
        payload.join("_pusa/appdata/Local/DataOnlyProfile/cache.bin"),
        "captured-local",
    )
    .unwrap();
    fs::write(payload.join("install-only.txt"), "must-not-be-copied").unwrap();
    fs::write(payload.join("App.exe"), b"setup-binary").unwrap();

    let sz = |name: &str, value: &str| RegValueData {
        name: name.to_string(),
        value: RegValueKind::Sz(value.to_string()),
    };
    let reg_keys = vec![
        RegKeyData {
            root: RegRoot::Hkcu,
            path: settings_path.clone(),
            values: vec![
                sz("Theme", "dark"),
                sz(
                    "ConfigPath",
                    &format!("{}\\settings.ini", captured_dir.display()),
                ),
            ],
        },
        RegKeyData {
            root: RegRoot::Hkcu,
            path: classes_path.clone(),
            values: vec![sz("", "captured-class")],
        },
        RegKeyData {
            root: RegRoot::Hkcu,
            path: app_paths_path.clone(),
            values: vec![sz("", r"C:\Captured\App.exe")],
        },
        RegKeyData {
            root: RegRoot::Hkcu,
            path: fake_uninstall.clone(),
            values: vec![sz("DisplayName", "Captured Uninstall")],
        },
        RegKeyData {
            root: RegRoot::Hklm,
            path: machine_path.clone(),
            values: vec![sz("Setting", "captured-machine")],
        },
    ];
    let out = root.join("DataOnly_Setup.exe");
    let opts = SetupOptions {
        app_name: app_name.clone(),
        publisher: "Official Publisher".to_string(),
        version: "3.0.0.0".to_string(),
        scope: "user".to_string(),
        payload_dir: Some(payload),
        reg_keys,
        main_exe_rel: Some("App.exe".to_string()),
        install_folder: Some(captured_dir.to_string_lossy().to_string()),
        out_exe: out.clone(),
        app_identity: Some(AppIdentity {
            hive: "HKCU".to_string(),
            uninstall_path: official_uninstall.clone(),
            uninstall_values: vec![
                sz("DisplayName", &app_name),
                sz("DisplayVersion", "3.0.0.0"),
                sz("Publisher", "Official Publisher"),
            ],
            ..Default::default()
        }),
        ..Default::default()
    };
    let log: core::Log = Arc::new(|_| {});
    setup::build_setup(opts, &log).expect("data-only setup build failed");

    let fake_profile = root.join("profile");
    let fake_roaming = fake_profile.join("AppData/Roaming");
    let fake_local = fake_profile.join("AppData/Local");
    fs::create_dir_all(&fake_roaming).unwrap();
    fs::create_dir_all(&fake_local).unwrap();
    let output = std::process::Command::new(&out)
        .env("APPDATA", &fake_roaming)
        .env("LOCALAPPDATA", &fake_local)
        .env("USERPROFILE", &fake_profile)
        .arg("/S")
        .arg("/DataOnly")
        .output()
        .expect("cannot run data-only setup");
    assert!(
        output.status.success(),
        "data-only restore failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );

    assert_eq!(
        fs::read(existing_dir.join("App.exe")).unwrap(),
        b"official-binary",
        "data-only must not overwrite program files"
    );
    assert_eq!(
        fs::read(existing_dir.join("official.txt")).unwrap(),
        b"keep-official-file"
    );
    assert!(!existing_dir.join("Uninstall.exe").exists());
    assert!(!existing_dir.join("install-only.txt").exists());
    assert!(!existing_dir.join("_pusa").exists());
    assert_eq!(
        fs::read_to_string(fake_roaming.join("DataOnlyProfile/config.json")).unwrap(),
        "captured-roaming"
    );
    assert_eq!(
        fs::read_to_string(fake_local.join("DataOnlyProfile/cache.bin")).unwrap(),
        "captured-local"
    );

    let settings = hkcu.open_subkey(&settings_path).unwrap();
    let theme: String = settings.get_value("Theme").unwrap();
    assert_eq!(theme, "dark");
    let config_path: String = settings.get_value("ConfigPath").unwrap();
    assert_eq!(
        config_path,
        format!("{}\\settings.ini", existing_dir.display()),
        "captured user settings must follow the existing install folder"
    );

    let key_exists = |hive: winreg::HKEY, path: &str| {
        RegKey::predef(hive)
            .open_subkey_with_flags(path, winreg::enums::KEY_READ)
            .is_ok()
    };
    assert!(
        !key_exists(HKEY_CURRENT_USER, &classes_path),
        "data-only must not restore file associations/classes"
    );
    assert!(
        !key_exists(HKEY_CURRENT_USER, &app_paths_path),
        "data-only must not restore App Paths registration"
    );
    assert!(
        !key_exists(HKEY_CURRENT_USER, &fake_uninstall),
        "data-only must not create captured uninstall entries"
    );
    assert!(
        !key_exists(HKEY_LOCAL_MACHINE, &machine_path),
        "data-only must not write machine-wide registry keys"
    );
    assert!(
        !key_exists(HKEY_CURRENT_USER, &pusa_uninstall),
        "data-only must not create a PUSA uninstall entry"
    );

    let official = hkcu.open_subkey(&official_uninstall).unwrap();
    let display_name: String = official.get_value("DisplayName").unwrap();
    let display_version: String = official.get_value("DisplayVersion").unwrap();
    let uninstall_string: String = official.get_value("UninstallString").unwrap();
    assert_eq!(display_name, app_name);
    assert_eq!(display_version, "3.0.0.0");
    assert_eq!(uninstall_string, official_uninstall_string);
    assert!(
        official.get_value::<u32, _>("PUSAUninstaller").is_err(),
        "data-only must not mark the official uninstall entry as PUSA-managed"
    );
}

#[test]
fn setup_refuses_existing_install_in_a_different_folder() {
    use pusa::pusa_shared::{RegKeyData, RegRoot, RegValueData, RegValueKind};
    use winreg::enums::HKEY_CURRENT_USER;
    use winreg::RegKey;

    let pid = std::process::id();
    let root = std::env::temp_dir().join(format!("pusa_conflict_test_{pid}"));
    let _ = fs::remove_dir_all(&root);
    let mut cleanup = RegistryCleanup::new(root.clone());

    let app_name = format!("Pusa Conflict Test {pid}");
    let existing_dir = root.join("official");
    fs::create_dir_all(&existing_dir).unwrap();
    fs::write(existing_dir.join("Tool.exe"), b"official-binary").unwrap();
    let official_uninstall =
        format!(r"Software\Microsoft\Windows\CurrentVersion\Uninstall\PusaConflictOfficial{pid}");
    cleanup.key(HKEY_CURRENT_USER, &official_uninstall);
    let hkcu = RegKey::predef(HKEY_CURRENT_USER);
    let (key, _) = hkcu.create_subkey(&official_uninstall).unwrap();
    key.set_value("DisplayName", &app_name).unwrap();
    key.set_value("DisplayVersion", &"1.0.0.0").unwrap();
    key.set_value("Publisher", &"Official Publisher").unwrap();
    key.set_value(
        "InstallLocation",
        &existing_dir.to_string_lossy().to_string(),
    )
    .unwrap();
    drop(key);

    let payload = root.join("payload");
    fs::create_dir_all(&payload).unwrap();
    fs::write(payload.join("Tool.exe"), b"setup-binary").unwrap();
    let out = root.join("Conflict_Setup.exe");
    let opts = SetupOptions {
        app_name: app_name.clone(),
        publisher: "Official Publisher".to_string(),
        version: "1.0.0.0".to_string(),
        scope: "user".to_string(),
        payload_dir: Some(payload),
        reg_keys: vec![RegKeyData {
            root: RegRoot::Hkcu,
            path: format!(r"Software\PusaConflictSettings{pid}"),
            values: vec![RegValueData {
                name: "Setting".to_string(),
                value: RegValueKind::Sz("captured".to_string()),
            }],
        }],
        main_exe_rel: Some("Tool.exe".to_string()),
        install_folder: Some(root.join("captured").to_string_lossy().to_string()),
        out_exe: out.clone(),
        ..Default::default()
    };
    let log: core::Log = Arc::new(|_| {});
    setup::build_setup(opts, &log).expect("conflict setup build failed");

    let target = root.join("second-copy");
    let output = std::process::Command::new(&out)
        .arg("/S")
        .arg(format!("/D={}", target.display()))
        .output()
        .expect("cannot run conflict setup");
    let stderr = String::from_utf8_lossy(&output.stderr).to_lowercase();
    assert!(
        !output.status.success(),
        "silent setup must fail when the app is installed in another folder"
    );
    assert!(
        stderr.contains("different folder"),
        "silent conflict error should explain the folder mismatch, got: {stderr}"
    );
    assert!(
        !target.exists(),
        "a refused conflicting install must not create its target folder"
    );
    assert_eq!(
        fs::read(existing_dir.join("Tool.exe")).unwrap(),
        b"official-binary"
    );
    let official = hkcu.open_subkey(&official_uninstall).unwrap();
    let display_version: String = official.get_value("DisplayVersion").unwrap();
    assert_eq!(display_version, "1.0.0.0");
    assert!(official.get_value::<u32, _>("PUSAUninstaller").is_err());
}

#[test]
fn downgrade_is_refused_by_default_and_allowed_with_flag() {
    use pusa::pusa_shared::{AppIdentity, RegValueData, RegValueKind};
    use winreg::enums::HKEY_CURRENT_USER;
    use winreg::RegKey;

    let pid = std::process::id();
    let root = std::env::temp_dir().join(format!("pusa_downgrade_test_{pid}"));
    let _ = fs::remove_dir_all(&root);
    let mut cleanup = RegistryCleanup::new(root.clone());

    let app_name = format!("Pusa Downgrade Test {pid}");
    let exe_name = format!("PusaDowngradeTool{pid}.exe");
    let existing_dir = root.join("existing");
    fs::create_dir_all(&existing_dir).unwrap();
    fs::write(existing_dir.join(&exe_name), b"newer-binary").unwrap();

    let official_uninstall =
        format!(r"Software\Microsoft\Windows\CurrentVersion\Uninstall\PusaDowngradeOfficial{pid}");
    let identity_app_paths = format!(
        r"Software\Microsoft\Windows\CurrentVersion\App Paths\{}",
        exe_name
    );
    cleanup.key(HKEY_CURRENT_USER, &official_uninstall);
    cleanup.key(HKEY_CURRENT_USER, &identity_app_paths);
    let hkcu = RegKey::predef(HKEY_CURRENT_USER);
    let (key, _) = hkcu.create_subkey(&official_uninstall).unwrap();
    key.set_value("DisplayName", &app_name).unwrap();
    key.set_value("DisplayVersion", &"2.0.0.0").unwrap();
    key.set_value("Publisher", &"Official Publisher").unwrap();
    key.set_value(
        "InstallLocation",
        &existing_dir.to_string_lossy().to_string(),
    )
    .unwrap();
    key.set_value(
        "UninstallString",
        &format!("\"{}\\unins000.exe\"", existing_dir.display()),
    )
    .unwrap();
    key.set_value("HelpLink", &"https://official.example/help")
        .unwrap();
    key.set_value("URLUpdateInfo", &"https://official.example/update")
        .unwrap();
    drop(key);

    let payload = root.join("payload");
    fs::create_dir_all(&payload).unwrap();
    fs::write(payload.join(&exe_name), b"older-binary").unwrap();
    let out = root.join("Downgrade_Setup.exe");
    let captured_values = vec![
        RegValueData {
            name: "DisplayName".to_string(),
            value: RegValueKind::Sz(app_name.clone()),
        },
        RegValueData {
            name: "DisplayVersion".to_string(),
            value: RegValueKind::Sz("1.0.0.0".to_string()),
        },
        RegValueData {
            name: "Publisher".to_string(),
            value: RegValueKind::Sz("Official Publisher".to_string()),
        },
        RegValueData {
            name: "HelpLink".to_string(),
            value: RegValueKind::Sz("https://captured.example/help".to_string()),
        },
        RegValueData {
            name: "URLInfoAbout".to_string(),
            value: RegValueKind::Sz("https://official.example/about".to_string()),
        },
    ];
    let opts = SetupOptions {
        app_name: app_name.clone(),
        publisher: "Official Publisher".to_string(),
        version: "1.0.0.0".to_string(),
        scope: "user".to_string(),
        payload_dir: Some(payload),
        main_exe_rel: Some(exe_name.clone()),
        install_folder: Some(existing_dir.to_string_lossy().to_string()),
        out_exe: out.clone(),
        app_identity: Some(AppIdentity {
            hive: "HKCU".to_string(),
            uninstall_path: official_uninstall.clone(),
            uninstall_values: captured_values,
            app_paths_hive: "HKCU".to_string(),
            app_paths_path: identity_app_paths.clone(),
            app_paths_exe: exe_name.clone(),
            app_paths_values: vec![RegValueData {
                name: "UseShortName".to_string(),
                value: RegValueKind::Dword(1),
            }],
        }),
        ..Default::default()
    };
    let log: core::Log = Arc::new(|_| {});
    setup::build_setup(opts, &log).expect("downgrade setup build failed");

    let output = std::process::Command::new(&out)
        .arg("/S")
        .arg(format!("/D={}", existing_dir.display()))
        .output()
        .expect("cannot run downgrade setup");
    let stderr = String::from_utf8_lossy(&output.stderr).to_lowercase();
    assert!(
        !output.status.success(),
        "silent setup must refuse a downgrade by default"
    );
    assert!(
        stderr.contains("downgrade"),
        "silent downgrade error should mention the downgrade, got: {stderr}"
    );
    assert_eq!(
        fs::read(existing_dir.join(&exe_name)).unwrap(),
        b"newer-binary",
        "refused downgrade must leave the newer program files untouched"
    );
    assert!(!existing_dir.join("Uninstall.exe").exists());
    let official = hkcu.open_subkey(&official_uninstall).unwrap();
    let display_version: String = official.get_value("DisplayVersion").unwrap();
    assert_eq!(display_version, "2.0.0.0");
    assert!(official.get_value::<u32, _>("PUSAUninstaller").is_err());
    drop(official);

    let status = std::process::Command::new(&out)
        .arg("/S")
        .arg(format!("/D={}", existing_dir.display()))
        .arg("--allow-downgrade")
        .status()
        .expect("cannot run downgrade setup with override");
    assert!(status.success(), "explicitly allowed downgrade failed");
    assert_eq!(
        fs::read(existing_dir.join(&exe_name)).unwrap(),
        b"older-binary"
    );
    assert!(existing_dir.join("Uninstall.exe").is_file());

    let official = hkcu.open_subkey(&official_uninstall).unwrap();
    let display_name: String = official.get_value("DisplayName").unwrap();
    let display_version: String = official.get_value("DisplayVersion").unwrap();
    let publisher: String = official.get_value("Publisher").unwrap();
    let install_location: String = official.get_value("InstallLocation").unwrap();
    let uninstall_string: String = official.get_value("UninstallString").unwrap();
    let quiet: String = official.get_value("QuietUninstallString").unwrap();
    let help_link: String = official.get_value("HelpLink").unwrap();
    let update_info: String = official.get_value("URLUpdateInfo").unwrap();
    let about: String = official.get_value("URLInfoAbout").unwrap();
    let no_modify: u32 = official.get_value("NoModify").unwrap();
    let no_repair: u32 = official.get_value("NoRepair").unwrap();
    let pusa_marker: u32 = official.get_value("PUSAUninstaller").unwrap();
    assert_eq!(display_name, app_name);
    assert_eq!(display_version, "1.0.0.0");
    assert_eq!(publisher, "Official Publisher");
    assert_eq!(install_location, existing_dir.to_string_lossy());
    assert_eq!(
        uninstall_string,
        format!("\"{}\\Uninstall.exe\"", existing_dir.display())
    );
    assert_eq!(
        quiet,
        format!("\"{}\\Uninstall.exe\" /S", existing_dir.display())
    );
    assert_eq!(
        help_link, "https://official.example/help",
        "compatible values already present in the official entry must be kept"
    );
    assert_eq!(update_info, "https://official.example/update");
    assert_eq!(about, "https://official.example/about");
    assert_eq!(no_modify, 1);
    assert_eq!(no_repair, 1);
    assert_eq!(pusa_marker, 1);
    drop(official);

    let app_paths = hkcu.open_subkey(&identity_app_paths).unwrap();
    let app_path: String = app_paths.get_value("Path").unwrap();
    let default_exe: String = app_paths.get_value("").unwrap();
    let use_short: u32 = app_paths.get_value("UseShortName").unwrap();
    assert_eq!(app_path, existing_dir.to_string_lossy());
    assert_eq!(default_exe, existing_dir.join(&exe_name).to_string_lossy());
    assert_eq!(use_short, 1);
    drop(app_paths);

    let status = std::process::Command::new(existing_dir.join("Uninstall.exe"))
        .arg("/S")
        .status()
        .expect("cannot run generated uninstaller");
    assert!(status.success(), "silent uninstall failed");
    let mut removed = false;
    for _ in 0..120 {
        if !existing_dir.exists() {
            removed = true;
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(250));
    }
    assert!(
        removed,
        "generated uninstaller did not remove install folder"
    );
    assert!(
        hkcu.open_subkey(&official_uninstall).is_err(),
        "uninstaller must clean up the identity-named uninstall entry"
    );
    assert!(
        hkcu.open_subkey(&identity_app_paths).is_err(),
        "uninstaller must clean up the identity App Paths entry"
    );
}
