// Always a GUI-subsystem executable: `--selftest` attaches/allocates its own
// console, so debug builds no longer flash a console window when double-clicked.
#![windows_subsystem = "windows"]

use std::path::PathBuf;
use std::sync::Arc;

use pusa::{app, capture, core, extract, icon};

fn main() -> eframe::Result<()> {
    if std::env::args().any(|a| a == "--selftest") {
        attach_console();
        selftest();
        return Ok(());
    }

    // Windows passes the clicked `.psbu` file (or any file dragged onto
    // pusa.exe) as the first argument. The UI opens it in the restore tab.
    let startup_file: Option<PathBuf> = std::env::args_os()
        .skip(1)
        .map(PathBuf::from)
        .find(|path| path.is_file());

    let mut options = eframe::NativeOptions {
        viewport: eframe::egui::ViewportBuilder::default()
            .with_inner_size([860.0, 700.0])
            .with_min_inner_size([720.0, 560.0])
            .with_title("PickUsSomeApp")
            .with_icon(window_icon()),
        ..Default::default()
    };
    // PUSA renders through wgpu/egui. eframe enables the OpenGL (GLES) backend
    // as a fallback, but old Intel OpenGL drivers (ig9icd64.dll, e.g. the 2019
    // UHD 630 driver) crash with an access violation inside that DLL during
    // startup. Restrict the default to DirectX 12, which every Windows 10/11
    // GPU driver supports, and let `PUSA_GPU_BACKEND` / `WGPU_BACKEND` opt in
    // to GL or Vulkan when needed.
    if let eframe::egui_wgpu::WgpuSetup::CreateNew(setup) = &mut options.wgpu_options.wgpu_setup {
        setup.instance_descriptor.backends = gpu_backends();
    }

    let result = eframe::run_native(
        "PickUsSomeApp",
        options,
        Box::new(move |cc| Ok(Box::new(app::PusaApp::new(cc, startup_file.clone())))),
    );
    if let Err(error) = &result {
        report_startup_error(&error.to_string());
    }
    result
}

/// Graphics backends wgpu may use. `WGPU_BACKEND` (read by wgpu itself) wins;
/// otherwise `PUSA_GPU_BACKEND`; otherwise DirectX 12 only.
fn gpu_backends() -> eframe::wgpu::Backends {
    if let Some(backends) = eframe::wgpu::Backends::from_env() {
        return backends;
    }
    parse_gpu_backend(std::env::var("PUSA_GPU_BACKEND").ok().as_deref())
}

fn parse_gpu_backend(value: Option<&str>) -> eframe::wgpu::Backends {
    match value.map(|v| v.trim().to_ascii_lowercase()).as_deref() {
        Some("gl") | Some("opengl") | Some("gles") => eframe::wgpu::Backends::GL,
        Some("vulkan") => eframe::wgpu::Backends::VULKAN,
        _ => eframe::wgpu::Backends::DX12,
    }
}

/// A GUI-subsystem app that fails before its window exists looks like "nothing
/// happens" when double-clicked, so show the error and save it next to the
/// log for troubleshooting.
fn report_startup_error(message: &str) {
    let dir = core::data_dir();
    let _ = std::fs::create_dir_all(&dir);
    let _ = std::fs::write(dir.join("startup-error.txt"), message);
    #[cfg(windows)]
    unsafe {
        use winapi::um::winuser::{MessageBoxW, MB_ICONERROR, MB_OK};
        let text: Vec<u16> = format!(
            "PUSA could not start its window.\n\n{}\n\nIf this keeps happening, set the environment variable PUSA_GPU_BACKEND to gl or vulkan and start PUSA again.",
            message
        )
        .encode_utf16()
        .chain(Some(0))
        .collect();
        let caption: Vec<u16> = "PickUsSomeApp".encode_utf16().chain(Some(0)).collect();
        MessageBoxW(
            std::ptr::null_mut(),
            text.as_ptr(),
            caption.as_ptr(),
            MB_OK | MB_ICONERROR,
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_to_directx_12_and_honours_override() {
        let dx12 = eframe::wgpu::Backends::DX12;
        assert_eq!(parse_gpu_backend(None), dx12);
        assert_eq!(parse_gpu_backend(Some("")), dx12);
        assert_eq!(parse_gpu_backend(Some("dx12")), dx12);
        assert_eq!(parse_gpu_backend(Some("GL")), eframe::wgpu::Backends::GL);
        assert_eq!(
            parse_gpu_backend(Some("opengl")),
            eframe::wgpu::Backends::GL
        );
        assert_eq!(
            parse_gpu_backend(Some("vulkan")),
            eframe::wgpu::Backends::VULKAN
        );
        assert_eq!(parse_gpu_backend(Some("unknown")), dx12);
    }
}

fn window_icon() -> eframe::egui::IconData {
    let bytes = include_bytes!("../assets/PUSA.png");
    match image::load_from_memory(bytes) {
        Ok(img) => {
            let rgba = img.to_rgba8();
            eframe::egui::IconData {
                width: rgba.width(),
                height: rgba.height(),
                rgba: rgba.into_raw(),
            }
        }
        Err(_) => eframe::egui::IconData {
            width: 1,
            height: 1,
            rgba: vec![0, 0, 0, 0],
        },
    }
}

fn selftest() {
    let mut out = String::new();
    let line = |out: &mut String, text: String| {
        println!("{}", text);
        out.push_str(&text);
        out.push_str("\r\n");
    };
    line(&mut out, "PUSA Rust selftest".to_string());
    line(
        &mut out,
        format!("data dir: {}", core::data_dir().display()),
    );
    line(&mut out, format!("tools dir: {:?}", core::tools_dir()));
    line(
        &mut out,
        format!(
            "native extractor: NSIS parser + {}",
            extract::find_tar()
                .map(|p| p.display().to_string())
                .unwrap_or_else(|| "tar.exe not found".to_string())
        ),
    );
    line(
        &mut out,
        format!("7-Zip (optional fallback): {:?}", core::find_7z()),
    );
    line(
        &mut out,
        format!("installer stub: {} bytes", pusa::setup::stub_bytes().len()),
    );
    line(&mut out, format!("log: {}", core::log_file().display()));
    match capture::list_installed_apps() {
        Ok(apps) => {
            line(&mut out, format!("installed apps: {}", apps.len()));
            for a in apps.iter().take(5) {
                line(
                    &mut out,
                    format!(
                        "  {} {} [{}]",
                        a.name,
                        if a.version.is_empty() {
                            "-"
                        } else {
                            &a.version
                        },
                        if a.install_location.is_empty() {
                            "-"
                        } else {
                            &a.install_location
                        }
                    ),
                );
            }
            if let Some(first) = apps.first() {
                let folder = capture::guess_install_folder(first);
                line(&mut out, format!("first app folder: {}", folder));
                line(
                    &mut out,
                    format!("main exe: {:?}", capture::detect_main_exe(first, None)),
                );
                let log: core::Log = Arc::new(|m: &str| println!("  log: {}", m));
                let icon = icon::extract_app_icon(&first.display_icon, Some(first), &log);
                line(&mut out, format!("icon: {:?}", icon));
            }
        }
        Err(e) => line(&mut out, format!("app enumeration failed: {}", e)),
    }
    let report = core::data_dir().join("selftest.txt");
    let _ = std::fs::write(report, out);
}

#[cfg(windows)]
fn attach_console() {
    use winapi::um::wincon::{AttachConsole, ATTACH_PARENT_PROCESS};
    unsafe {
        AttachConsole(ATTACH_PARENT_PROCESS);
    }
}

#[cfg(not(windows))]
fn attach_console() {}
