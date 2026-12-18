// Embeds the setup stub's identity: application manifest, VERSIONINFO and a
// default icon. The icon is replaced per captured application later, but a
// stub that already looks like a described Windows program is what antivirus
// and SmartScreen expect before that happens.

mod windows_resources {
    include!("../assets/build/windows_resources.rs");
}

use windows_resources::{embed_windows_identity, WinIdentity};

fn main() {
    embed_windows_identity(WinIdentity {
        manifest: "../assets/windows/setup.manifest",
        description: "PickUsSomeApp Setup",
        internal_name: "pusa-installer",
        original_filename: "setup.exe",
        product: "PickUsSomeApp",
        company: "Amen",
        icon: Some("../assets/PUSA.ico"),
        bin: Some("pusa-installer"),
    });
}
