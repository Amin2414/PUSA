use std::fs;
use std::path::Path;

/// A one-image 16x16 32-bit ICO. Its resources are much smaller than the
/// default PUSA icon in the installer stub, which used to make the patched
/// stub fail the old size check.
fn tiny_ico() -> Vec<u8> {
    let mut image = Vec::new();
    image.extend_from_slice(&40u32.to_le_bytes()); // BITMAPINFOHEADER size
    image.extend_from_slice(&16i32.to_le_bytes()); // width
    image.extend_from_slice(&32i32.to_le_bytes()); // height (XOR + AND)
    image.extend_from_slice(&1u16.to_le_bytes()); // planes
    image.extend_from_slice(&32u16.to_le_bytes()); // bit count
    image.extend_from_slice(&0u32.to_le_bytes()); // BI_RGB
    image.extend_from_slice(&0u32.to_le_bytes()); // image size
    image.extend_from_slice(&[0u8; 16]); // rest of the header
    image.extend(std::iter::repeat_n(0x80u8, 16 * 16 * 4)); // pixels
    image.extend(std::iter::repeat_n(0u8, 16 * 4)); // AND mask

    let mut ico = vec![0u8, 0, 1, 0, 1, 0];
    ico.extend_from_slice(&[16, 16, 0, 0]);
    ico.extend_from_slice(&1u16.to_le_bytes());
    ico.extend_from_slice(&32u16.to_le_bytes());
    ico.extend_from_slice(&(image.len() as u32).to_le_bytes());
    ico.extend_from_slice(&22u32.to_le_bytes());
    ico.extend_from_slice(&image);
    ico
}

#[test]
fn embeds_a_smaller_icon_into_the_installer_stub() {
    let root = std::env::temp_dir().join(format!("pusa_icon_small_{}", std::process::id()));
    let _ = fs::remove_dir_all(&root);
    fs::create_dir_all(&root).unwrap();
    let ico = root.join("tiny.ico");
    fs::write(&ico, tiny_ico()).unwrap();

    let stub = pusa::setup::stub_bytes();
    let patched = pusa::icon_embed::with_application_icon(stub, Path::new(&ico), &root)
        .expect("a smaller replacement icon must still be accepted");
    assert_eq!(&patched[..2], b"MZ");
    assert!(
        patched.len() < stub.len(),
        "the test icon should shrink the resource section (stub {}, patched {})",
        stub.len(),
        patched.len()
    );

    let _ = fs::remove_dir_all(&root);
}

#[test]
fn installer_with_a_smaller_icon_installs_and_uninstalls() {
    let root = std::env::temp_dir().join(format!("pusa_icon_install_{}", std::process::id()));
    let _ = fs::remove_dir_all(&root);
    let payload = root.join("payload");
    fs::create_dir_all(&payload).unwrap();
    fs::write(
        payload.join("app.txt"),
        "installed with a custom small icon",
    )
    .unwrap();
    fs::write(payload.join("Tiny.exe"), b"MZ").unwrap();
    let ico = root.join("tiny.ico");
    fs::write(&ico, tiny_ico()).unwrap();

    let out = root.join("Tiny_Setup.exe");
    let opts = pusa::setup::SetupOptions {
        app_name: "Pusa Tiny Icon Test".to_string(),
        publisher: "Pusa".to_string(),
        version: "1.0.0.0".to_string(),
        scope: "user".to_string(),
        payload_dir: Some(payload),
        main_exe_rel: Some("Tiny.exe".to_string()),
        icon_source: Some(ico),
        out_exe: out.clone(),
        ..Default::default()
    };
    let messages = std::sync::Arc::new(std::sync::Mutex::new(Vec::<String>::new()));
    let captured = messages.clone();
    let log: pusa::core::Log = std::sync::Arc::new(move |line: &str| {
        captured.lock().unwrap().push(line.to_string());
    });
    pusa::setup::build_setup(opts, &log).expect("build_setup failed");
    let messages = messages.lock().unwrap().clone();
    assert!(
        messages
            .iter()
            .any(|line| line.starts_with("Embedded the application icon")),
        "setup icon was not embedded: {messages:?}"
    );
    assert!(
        !messages.iter().any(|line| line.contains("WARNING")),
        "unexpected warning while the icon was embedded: {messages:?}"
    );

    let install_dir = root.join("installed");
    let status = std::process::Command::new(&out)
        .arg("/S")
        .arg(format!("/D={}", install_dir.display()))
        .status()
        .expect("cannot run the generated setup");
    assert!(status.success(), "silent install with a custom icon failed");
    assert_eq!(
        fs::read_to_string(install_dir.join("app.txt")).unwrap(),
        "installed with a custom small icon"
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
