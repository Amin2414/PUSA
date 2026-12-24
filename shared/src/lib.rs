//! Manifest types and the appended-payload format shared by the PUSA GUI and
//! the Rust installer runtime (`pusa-installer`).
//!
//! A setup executable is laid out as:
//!
//! ```text
//! [ installer stub ][ manifest JSON ][ payload ZIP ][ 48-byte trailer ]
//! ```
//!
//! The trailer stores the three section lengths so the stub can read itself
//! and locate the manifest and payload without any external tool.

use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

pub const FOOTER_MAGIC: &[u8; 8] = b"PUSAINST";
pub const FORMAT_VERSION: u32 = 1;
pub const FOOTER_LEN: usize = 48;

/// Marker embedded in the installer stub. PUSA searches for it when refreshing
/// uninstallers written by older PUSA versions, so an up-to-date uninstaller is
/// not rewritten on every launch. Bump it whenever the cleanup logic changes.
pub const STUB_CLEANUP_MARKER: &[u8; 16] = b"PUSA-STUB-REV-05";

/// Where the default installation directory lives.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum DirKind {
    #[default]
    ProgramFiles64,
    ProgramFiles32,
    LocalAppData,
    ProgramData,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum InstallMode {
    #[default]
    Install,
    Uninstall,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Manifest {
    pub app_name: String,
    pub publisher: String,
    pub version: String,
    #[serde(default)]
    pub mode: InstallMode,
    /// Ask for administrator rights before installing.
    #[serde(default)]
    pub admin: bool,
    #[serde(default)]
    pub dir_kind: DirKind,
    /// Path below the base directory, using `\` separators.
    #[serde(default)]
    pub dir_suffix: String,
    /// Main executable, relative to the install directory.
    #[serde(default)]
    pub exe_rel: String,
    /// Optional icon file, relative to the install directory, used for the
    /// shortcuts and the Apps & features entry.
    #[serde(default)]
    pub icon_rel: String,
    /// Subkey below `Software\Microsoft\Windows\CurrentVersion\Uninstall`.
    #[serde(default)]
    pub uninstall_key: String,
    /// Absolute default install directory. Overrides `dir_kind`/`dir_suffix`.
    #[serde(default)]
    pub dir_abs: String,
    /// Absolute install directory recorded by the installer for its uninstaller.
    #[serde(default)]
    pub install_dir_override: Option<String>,
    #[serde(default)]
    pub reg_keys: Vec<RegKeyData>,
    #[serde(default)]
    pub shortcuts: Vec<ShortcutData>,
    #[serde(default)]
    pub services: Vec<ServiceData>,
    #[serde(default)]
    pub drivers: Vec<DriverData>,
    #[serde(default)]
    pub tasks: Vec<TaskData>,
    #[serde(default)]
    pub firewall: Vec<FirewallData>,
    #[serde(default)]
    pub env: Vec<EnvData>,
    #[serde(default)]
    pub msi: Option<MsiData>,
    /// Microsoft Store package metadata. When present the setup installs the
    /// app from the Store and restores captured user data/registry instead of
    /// copying application files.
    #[serde(default)]
    pub store: Option<StoreData>,
    /// Original classic-app uninstall/update identity captured from Windows.
    /// Setups use it to keep the app's own updater/installer aware of the
    /// restored installation instead of creating only a `PUSA <App>` entry.
    #[serde(default)]
    pub app_identity: Option<AppIdentity>,
}

impl Manifest {
    /// Resolve the default install directory on the current machine.
    pub fn default_install_dir(&self) -> PathBuf {
        if !self.dir_abs.trim().is_empty() {
            return PathBuf::from(self.dir_abs.trim());
        }
        let base = match self.dir_kind {
            DirKind::ProgramFiles64 => std::env::var("ProgramW6432")
                .or_else(|_| std::env::var("ProgramFiles"))
                .unwrap_or_else(|_| r"C:\Program Files".to_string()),
            DirKind::ProgramFiles32 => std::env::var("ProgramFiles(x86)")
                .or_else(|_| std::env::var("ProgramFiles"))
                .unwrap_or_else(|_| r"C:\Program Files (x86)".to_string()),
            DirKind::LocalAppData => std::env::var("LOCALAPPDATA")
                .unwrap_or_else(|_| r"C:\Users\Public\AppData\Local".to_string()),
            DirKind::ProgramData => {
                std::env::var("ProgramData").unwrap_or_else(|_| r"C:\ProgramData".to_string())
            }
        };
        let mut dir = PathBuf::from(base);
        for part in self.dir_suffix.split(['\\', '/']) {
            if !part.is_empty() && part != "." && part != ".." {
                dir.push(part);
            }
        }
        dir
    }

    pub fn display_icon_rel(&self) -> &str {
        if self.exe_rel.is_empty() {
            ""
        } else {
            &self.exe_rel
        }
    }

    /// Resolve the icon file inside an install directory. Prefers the explicit
    /// icon (`icon_rel`), then the main executable.
    pub fn display_icon_path(&self, dir: &Path) -> Option<PathBuf> {
        for rel in [self.icon_rel.trim(), self.exe_rel.trim()] {
            if rel.is_empty() {
                continue;
            }
            let path = dir.join(rel.replace('/', "\\"));
            if path.is_file() {
                return Some(path);
            }
        }
        None
    }

    pub fn is_store(&self) -> bool {
        self.store.is_some()
    }

    pub fn sanitized_uninstall_key(&self) -> String {
        let cleaned: String = self
            .app_name
            .chars()
            .map(|c| {
                if c.is_alphanumeric() || matches!(c, ' ' | '.' | '-' | '_') {
                    c
                } else {
                    ' '
                }
            })
            .collect();
        let cleaned = cleaned.split_whitespace().collect::<Vec<_>>().join(" ");
        let cleaned: String = cleaned.trim().chars().take(60).collect();
        if self.uninstall_key.is_empty() {
            format!("PUSA {}", cleaned)
        } else {
            self.uninstall_key.clone()
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum RegRoot {
    Hklm,
    Hkcu,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct RegKeyData {
    pub root: RegRoot,
    /// Path below the root hive, without a leading backslash.
    pub path: String,
    #[serde(default)]
    pub values: Vec<RegValueData>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct RegValueData {
    pub name: String,
    #[serde(flatten)]
    pub value: RegValueKind,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "kind", content = "data")]
pub enum RegValueKind {
    Sz(String),
    ExpandSz(String),
    MultiSz(Vec<String>),
    Dword(u32),
    Qword(u64),
    Binary(Vec<u8>),
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct ShortcutData {
    /// `desktop` or `startmenu`.
    pub kind: String,
    pub name: String,
    /// Target relative to the install directory; empty means the main exe.
    #[serde(default)]
    pub target_rel: String,
    #[serde(default)]
    pub args: String,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct ServiceData {
    pub name: String,
    pub image_rel: String,
    #[serde(default)]
    pub args: String,
    #[serde(default)]
    pub display_name: String,
    #[serde(default)]
    pub object_name: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub group: String,
    #[serde(default)]
    pub service_type: Option<u32>,
    #[serde(default)]
    pub start: Option<u32>,
    #[serde(default)]
    pub error_control: Option<u32>,
    #[serde(default)]
    pub delayed: Option<u32>,
    #[serde(default)]
    pub sid_type: Option<u32>,
    #[serde(default)]
    pub failure_flag: Option<u32>,
    #[serde(default)]
    pub failure_actions: Vec<u8>,
    #[serde(default)]
    pub depend: Vec<String>,
    #[serde(default)]
    pub privileges: Vec<String>,
    #[serde(default)]
    pub driver: bool,
    #[serde(default)]
    pub file: String,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct DriverData {
    pub name: String,
    pub file: String,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct TaskData {
    pub name: String,
    #[serde(default)]
    pub path: String,
    /// File name under `_pusa\tasks` in the payload.
    pub file: String,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct FirewallData {
    pub name: String,
    #[serde(default)]
    pub direction: String,
    #[serde(default)]
    pub action: String,
    #[serde(default)]
    pub enabled: String,
    #[serde(default)]
    pub profile: String,
    #[serde(default)]
    pub protocol: String,
    #[serde(default)]
    pub local_port: String,
    #[serde(default)]
    pub remote_port: String,
    /// Program path relative to the install directory (may start with `\`).
    #[serde(default)]
    pub program_rel: String,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct EnvData {
    /// `path` or `value`.
    #[serde(default)]
    pub kind: String,
    /// `machine` or `user`.
    #[serde(default)]
    pub scope: String,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub value: Option<String>,
    #[serde(default)]
    pub original: Option<String>,
    #[serde(default)]
    pub entries: Option<Vec<String>>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct MsiData {
    pub product_code: String,
    /// Zip entry of the package, usually `msi/app.msi`.
    pub package_entry: String,
    #[serde(default)]
    pub transform_entry: Option<String>,
}

/// Microsoft Store package identity used by a Store setup. The setup installs
/// the package through `winget` (or opens the Store page) and restores the
/// captured payload into `%LOCALAPPDATA%\Packages\<package_family_name>`.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct StoreData {
    /// Package family name, e.g. `5319275A.WhatsAppDesktop_cv1g1gvanyjgm`.
    pub package_family_name: String,
    /// Package name, e.g. `5319275A.WhatsAppDesktop`.
    #[serde(default)]
    pub package_name: String,
    /// Package full name including version and architecture.
    #[serde(default)]
    pub package_full_name: String,
    /// Microsoft Store product id (e.g. `9NKSQGP7F2NH`) when resolved.
    #[serde(default)]
    pub product_id: String,
    /// Store display name used to resolve the product id at install time.
    #[serde(default)]
    pub display_name: String,
    #[serde(default)]
    pub publisher: String,
    #[serde(default)]
    pub version: String,
}

/// Original classic-app uninstall and App Paths registration captured from
/// Windows. The setup merges compatible fields into this identity when it
/// installs, so the app's own updater or installer can still recognise the
/// installation, while PUSA keeps its managed uninstaller for cleanup.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct AppIdentity {
    /// Hive of the original Uninstall entry: `HKLM` or `HKCU`.
    #[serde(default)]
    pub hive: String,
    /// Subkey below the hive, e.g.
    /// `SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall\{GUID}`.
    #[serde(default)]
    pub uninstall_path: String,
    /// Values stored in the original Uninstall entry.
    #[serde(default)]
    pub uninstall_values: Vec<RegValueData>,
    /// Hive of the original App Paths registration: `HKLM` or `HKCU`.
    #[serde(default)]
    pub app_paths_hive: String,
    /// Subkey below the hive, e.g.
    /// `SOFTWARE\Microsoft\Windows\CurrentVersion\App Paths\app.exe`.
    #[serde(default)]
    pub app_paths_path: String,
    /// Executable file name the original App Paths key was registered for.
    #[serde(default)]
    pub app_paths_exe: String,
    /// Values stored in the original App Paths key.
    #[serde(default)]
    pub app_paths_values: Vec<RegValueData>,
}

impl AppIdentity {
    pub fn is_empty(&self) -> bool {
        self.uninstall_path.trim().is_empty() && self.app_paths_path.trim().is_empty()
    }
}

#[derive(Clone, Copy, Debug, Default)]
pub struct Trailer {
    pub stub_len: u64,
    pub manifest_len: u64,
    pub zip_len: u64,
    pub version: u32,
    pub flags: u32,
}

impl Trailer {
    pub fn total_len(&self) -> u64 {
        self.stub_len + self.manifest_len + self.zip_len
    }
}

pub fn write_trailer(out: &mut Vec<u8>, t: &Trailer) {
    out.extend_from_slice(&t.stub_len.to_le_bytes());
    out.extend_from_slice(&t.manifest_len.to_le_bytes());
    out.extend_from_slice(&t.zip_len.to_le_bytes());
    out.extend_from_slice(&t.version.to_le_bytes());
    out.extend_from_slice(&t.flags.to_le_bytes());
    // Reserved for future use; keeps the footer at `FOOTER_LEN` bytes.
    out.extend_from_slice(&[0u8; 8]);
    out.extend_from_slice(FOOTER_MAGIC);
}

pub fn read_trailer(data: &[u8]) -> Option<Trailer> {
    if data.len() < FOOTER_LEN {
        return None;
    }
    let f = &data[data.len() - FOOTER_LEN..];
    if &f[40..48] != FOOTER_MAGIC {
        return None;
    }
    let u64_at = |i: usize| -> u64 {
        let mut buf = [0u8; 8];
        buf.copy_from_slice(&f[i..i + 8]);
        u64::from_le_bytes(buf)
    };
    let u32_at = |i: usize| -> u32 {
        let mut buf = [0u8; 4];
        buf.copy_from_slice(&f[i..i + 4]);
        u32::from_le_bytes(buf)
    };
    Some(Trailer {
        stub_len: u64_at(0),
        manifest_len: u64_at(8),
        zip_len: u64_at(16),
        version: u32_at(24),
        flags: u32_at(28),
    })
}

/// Assemble `<stub><manifest><zip><trailer>`.
pub fn build_package(stub: &[u8], manifest_json: &[u8], zip: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(stub.len() + manifest_json.len() + zip.len() + FOOTER_LEN);
    out.extend_from_slice(stub);
    out.extend_from_slice(manifest_json);
    out.extend_from_slice(zip);
    let trailer = Trailer {
        stub_len: stub.len() as u64,
        manifest_len: manifest_json.len() as u64,
        zip_len: zip.len() as u64,
        version: FORMAT_VERSION,
        flags: 0,
    };
    write_trailer(&mut out, &trailer);
    out
}

/// Split a setup executable into its three sections.
pub fn split_package(data: &[u8]) -> Result<(Trailer, &[u8], &[u8]), String> {
    let t = read_trailer(data).ok_or_else(|| "not a PUSA setup (trailer missing)".to_string())?;
    if t.version > FORMAT_VERSION {
        return Err(format!("unsupported setup format version {}", t.version));
    }
    let total = t
        .stub_len
        .checked_add(t.manifest_len)
        .and_then(|v| v.checked_add(t.zip_len))
        .ok_or_else(|| "corrupt setup sizes".to_string())?;
    let body_end = data
        .len()
        .checked_sub(FOOTER_LEN)
        .ok_or_else(|| "corrupt setup".to_string())?;
    if total != body_end as u64 {
        return Err("corrupt setup: section sizes do not match".to_string());
    }
    let m0 = t.stub_len as usize;
    let m1 = m0 + t.manifest_len as usize;
    let z1 = m1 + t.zip_len as usize;
    Ok((t, &data[m0..m1], &data[m1..z1]))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn trailer_roundtrip() {
        let manifest = br#"{"app_name":"X"}"#;
        let zip = b"PK\x05\x06\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0";
        let pkg = build_package(b"STUB", manifest, zip);
        let (t, m, z) = split_package(&pkg).unwrap();
        assert_eq!(t.stub_len, 4);
        assert_eq!(m, manifest);
        assert_eq!(z, zip);
    }

    #[test]
    fn store_manifest_roundtrips_and_old_manifests_stay_readable() {
        let store = StoreData {
            package_family_name: "5319275A.WhatsAppDesktop_cv1g1gvanyjgm".to_string(),
            package_name: "5319275A.WhatsAppDesktop".to_string(),
            package_full_name: "5319275A.WhatsAppDesktop_2.0_arm64__cv1g1gvanyjgm".to_string(),
            product_id: "9NKSQGP7F2NH".to_string(),
            display_name: "WhatsApp".to_string(),
            publisher: "WhatsApp Inc.".to_string(),
            version: "2.0.0.0".to_string(),
        };
        let manifest = Manifest {
            app_name: "WhatsApp".to_string(),
            store: Some(store),
            ..Default::default()
        };
        assert!(manifest.is_store());
        let json = serde_json::to_vec(&manifest).unwrap();
        let parsed: Manifest = serde_json::from_slice(&json).unwrap();
        let parsed_store = parsed.store.expect("store metadata missing");
        assert_eq!(
            parsed_store.package_family_name,
            manifest.store.as_ref().unwrap().package_family_name
        );
        assert_eq!(parsed_store.product_id, "9NKSQGP7F2NH");

        let legacy = br#"{"app_name":"Legacy","publisher":"Old","version":"1.0","mode":"Install","admin":false,"dir_kind":"ProgramFiles64","dir_suffix":""}"#;
        let old: Manifest = serde_json::from_slice(legacy).unwrap();
        assert!(!old.is_store());
        assert!(old.store.is_none());
        assert!(old.app_identity.is_none());

        let identity_manifest = Manifest {
            app_name: "Classic".to_string(),
            app_identity: Some(AppIdentity {
                hive: "HKLM".to_string(),
                uninstall_path: r"SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall\Classic"
                    .to_string(),
                uninstall_values: vec![RegValueData {
                    name: "DisplayVersion".to_string(),
                    value: RegValueKind::Sz("3.2.1".to_string()),
                }],
                app_paths_hive: "HKLM".to_string(),
                app_paths_path: r"SOFTWARE\Microsoft\Windows\CurrentVersion\App Paths\classic.exe"
                    .to_string(),
                app_paths_exe: "classic.exe".to_string(),
                app_paths_values: vec![RegValueData {
                    name: "Path".to_string(),
                    value: RegValueKind::Sz(r"C:\Program Files\Classic".to_string()),
                }],
            }),
            ..Default::default()
        };
        let identity_json = serde_json::to_vec(&identity_manifest).unwrap();
        let parsed_identity: Manifest = serde_json::from_slice(&identity_json).unwrap();
        let identity = parsed_identity.app_identity.expect("app identity missing");
        assert_eq!(identity.hive, "HKLM");
        assert_eq!(identity.app_paths_exe, "classic.exe");
        assert_eq!(identity.uninstall_values.len(), 1);
        assert_eq!(identity.app_paths_values.len(), 1);
    }

    #[test]
    fn icon_prefers_the_explicit_file_then_the_executable() {
        let dir = std::env::temp_dir().join(format!("pusa_icon_test_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("pusa.exe"), b"MZ").unwrap();
        std::fs::write(dir.join("PUSA.ico"), b"icon").unwrap();

        let manifest = Manifest {
            icon_rel: "PUSA.ico".to_string(),
            exe_rel: "pusa.exe".to_string(),
            ..Default::default()
        };
        assert_eq!(manifest.display_icon_path(&dir), Some(dir.join("PUSA.ico")));
        std::fs::remove_file(dir.join("PUSA.ico")).unwrap();
        assert_eq!(manifest.display_icon_path(&dir), Some(dir.join("pusa.exe")));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn explicit_uninstall_key_is_used_verbatim() {
        let mut manifest = Manifest {
            app_name: "PUSA".to_string(),
            ..Default::default()
        };
        assert_eq!(manifest.sanitized_uninstall_key(), "PUSA PUSA");
        manifest.uninstall_key = "PUSA".to_string();
        assert_eq!(manifest.sanitized_uninstall_key(), "PUSA");
    }
}
