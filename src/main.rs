// Always a GUI-subsystem executable: `--selftest` attaches/allocates its own
// console, so debug builds no longer flash a console window when double-clicked.
#![windows_subsystem = "windows"]

use std::path::PathBuf;
use std::sync::Arc;

use pusa::{app, capture, core, extract, icon};

/// User-selectable rendering backend (`PUSA_GPU_BACKEND`). `Auto` keeps the
/// default chain that works on both Windows 10 and Windows 11, including
/// machines without DirectX 12 hardware or with an old OpenGL driver.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum GpuChoice {
    Auto,
    Dx12,
    Vulkan,
    Gl,
    Warp,
}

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

    // `WGPU_BACKEND` is read by wgpu/eframe itself; when it is set we leave the
    // configuration untouched. Otherwise PUSA picks a safe backend chain.
    let wgpu_env = eframe::wgpu::Backends::from_env().is_some();
    let choice = if wgpu_env {
        None
    } else {
        Some(parse_gpu_backend(
            std::env::var("PUSA_GPU_BACKEND").ok().as_deref(),
        ))
    };

    let result = match choice {
        // Explicit `WGPU_BACKEND`: single attempt, wgpu handles the setup.
        None => run_pusa(base_options(), startup_file.clone()),
        // Default: try the portable chain and only give up if every attempt
        // failed to create a window/renderer.
        Some(GpuChoice::Auto) => {
            let mut last_error = None;
            let mut outcome = None;
            for attempt in 0..4u8 {
                match run_pusa(
                    native_options(GpuChoice::Auto, attempt),
                    startup_file.clone(),
                ) {
                    Ok(()) => {
                        outcome = Some(Ok(()));
                        break;
                    }
                    Err(error) => last_error = Some(error),
                }
            }
            outcome.unwrap_or_else(|| Err(last_error.expect("at least one attempt ran")))
        }
        // Explicit `PUSA_GPU_BACKEND`: single attempt as requested.
        Some(choice) => run_pusa(native_options(choice, 0), startup_file.clone()),
    };
    if let Err(error) = &result {
        report_startup_error(&error.to_string());
    }
    result
}

fn run_pusa(options: eframe::NativeOptions, startup_file: Option<PathBuf>) -> eframe::Result<()> {
    eframe::run_native(
        "PickUsSomeApp",
        options,
        Box::new(move |cc| Ok(Box::new(app::PusaApp::new(cc, startup_file.clone())))),
    )
}

/// Base window options, shared by every rendering attempt.
fn base_options() -> eframe::NativeOptions {
    eframe::NativeOptions {
        viewport: eframe::egui::ViewportBuilder::default()
            .with_inner_size([860.0, 700.0])
            .with_min_inner_size([720.0, 560.0])
            .with_title("PickUsSomeApp")
            .with_icon(window_icon()),
        ..Default::default()
    }
}

/// Rendering options for one attempt of the portable graphics chain.
///
/// PUSA has to run on Windows 10 and Windows 11 alike, with any GPU vendor, in
/// VMs/RDP sessions, and on machines with no DirectX 12 hardware. At the same
/// time old Intel OpenGL drivers (for example the 2019 UHD 630 driver,
/// `ig9icd64.dll`) crash with an access violation when wgpu selects the
/// OpenGL backend. The default chain therefore never picks OpenGL while a
/// DirectX 12 or Vulkan adapter is usable:
///
/// 0. DirectX 12 hardware (discrete before integrated).
/// 1. Vulkan hardware (discrete before integrated).
/// 2. DirectX 12 WARP software renderer (CPU, no GPU driver involved).
/// 3. Last resort: OpenGL only.
///
/// Each attempt maps to one backend, so on the common Windows 10/11 machines
/// with DirectX 12 support neither Vulkan nor the OpenGL driver is loaded.
fn native_options(choice: GpuChoice, attempt: u8) -> eframe::NativeOptions {
    use eframe::wgpu::Backends;
    let mut options = base_options();
    if let eframe::egui_wgpu::WgpuSetup::CreateNew(setup) = &mut options.wgpu_options.wgpu_setup {
        match choice {
            GpuChoice::Auto => match attempt {
                0 => {
                    setup.instance_descriptor.backends = Backends::DX12;
                    setup.native_adapter_selector = Some(Arc::new(select_dx12_adapter));
                }
                1 => {
                    setup.instance_descriptor.backends = Backends::VULKAN;
                    setup.native_adapter_selector = Some(Arc::new(select_vulkan_adapter));
                }
                2 => {
                    setup.instance_descriptor.backends = Backends::DX12;
                    setup.native_adapter_selector = Some(Arc::new(select_warp_adapter));
                }
                _ => {
                    setup.instance_descriptor.backends = Backends::GL;
                    setup.native_adapter_selector = Some(Arc::new(select_gl_adapter));
                }
            },
            GpuChoice::Dx12 => {
                setup.instance_descriptor.backends = Backends::DX12;
            }
            GpuChoice::Vulkan => {
                setup.instance_descriptor.backends = Backends::VULKAN;
            }
            GpuChoice::Gl => {
                setup.instance_descriptor.backends = Backends::GL;
            }
            GpuChoice::Warp => {
                setup.instance_descriptor.backends = Backends::DX12;
                setup.native_adapter_selector = Some(Arc::new(select_warp_adapter));
            }
        }
    }
    options
}

fn parse_gpu_backend(value: Option<&str>) -> GpuChoice {
    match value.map(|v| v.trim().to_ascii_lowercase()).as_deref() {
        Some("gl") | Some("opengl") | Some("gles") => GpuChoice::Gl,
        Some("vulkan") => GpuChoice::Vulkan,
        Some("dx12") => GpuChoice::Dx12,
        Some("warp") | Some("software") => GpuChoice::Warp,
        _ => GpuChoice::Auto,
    }
}

fn select_dx12_adapter(
    adapters: &[eframe::wgpu::Adapter],
    surface: Option<&eframe::wgpu::Surface<'_>>,
) -> Result<eframe::wgpu::Adapter, String> {
    choose_adapter(adapters, surface, |info| {
        hardware_rank(info, eframe::wgpu::Backend::Dx12, 400)
    })
    .ok_or_else(|| "no DirectX 12 hardware adapter was found".to_string())
}

fn select_vulkan_adapter(
    adapters: &[eframe::wgpu::Adapter],
    surface: Option<&eframe::wgpu::Surface<'_>>,
) -> Result<eframe::wgpu::Adapter, String> {
    choose_adapter(adapters, surface, |info| {
        hardware_rank(info, eframe::wgpu::Backend::Vulkan, 300)
    })
    .ok_or_else(|| "no Vulkan hardware adapter was found".to_string())
}

fn select_warp_adapter(
    adapters: &[eframe::wgpu::Adapter],
    surface: Option<&eframe::wgpu::Surface<'_>>,
) -> Result<eframe::wgpu::Adapter, String> {
    choose_adapter(adapters, surface, warp_rank)
        .ok_or_else(|| "no DirectX 12 software renderer is available".to_string())
}

fn select_gl_adapter(
    adapters: &[eframe::wgpu::Adapter],
    surface: Option<&eframe::wgpu::Surface<'_>>,
) -> Result<eframe::wgpu::Adapter, String> {
    choose_adapter(adapters, surface, gl_rank)
        .ok_or_else(|| "no OpenGL adapter is available".to_string())
}

fn choose_adapter(
    adapters: &[eframe::wgpu::Adapter],
    surface: Option<&eframe::wgpu::Surface<'_>>,
    rank: impl Fn(&eframe::wgpu::AdapterInfo) -> Option<u32>,
) -> Option<eframe::wgpu::Adapter> {
    adapters
        .iter()
        .filter(|adapter| match surface {
            Some(surface) => adapter.is_surface_supported(surface),
            None => true,
        })
        .filter_map(|adapter| rank(&adapter.get_info()).map(|score| (score, adapter)))
        .max_by_key(|(score, _)| *score)
        .map(|(_, adapter)| adapter.clone())
}

fn device_bonus(device_type: eframe::wgpu::DeviceType) -> u32 {
    use eframe::wgpu::DeviceType;
    match device_type {
        DeviceType::DiscreteGpu => 30,
        DeviceType::IntegratedGpu => 20,
        DeviceType::VirtualGpu => 10,
        DeviceType::Other => 5,
        DeviceType::Cpu => 0,
    }
}

/// Rank hardware adapters of one backend. Software/CPU adapters are excluded
/// here so WARP is only used by its dedicated fallback attempt. Discrete GPUs
/// beat integrated ones: on laptops with an Intel iGPU and an NVIDIA/AMD dGPU
/// this picks the discrete driver instead of the older integrated one.
fn hardware_rank(
    info: &eframe::wgpu::AdapterInfo,
    backend: eframe::wgpu::Backend,
    base: u32,
) -> Option<u32> {
    (info.backend == backend && info.device_type != eframe::wgpu::DeviceType::Cpu)
        .then(|| base + device_bonus(info.device_type))
}

fn warp_rank(info: &eframe::wgpu::AdapterInfo) -> Option<u32> {
    use eframe::wgpu::{Backend, DeviceType};
    (info.backend == Backend::Dx12 && info.device_type == DeviceType::Cpu).then_some(1)
}

fn gl_rank(info: &eframe::wgpu::AdapterInfo) -> Option<u32> {
    use eframe::wgpu::{Backend, DeviceType};
    (info.backend == Backend::Gl).then_some(match info.device_type {
        DeviceType::DiscreteGpu => 3,
        DeviceType::Cpu => 1,
        _ => 2,
    })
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
            "PUSA could not start its window.\n\n{}\n\nIf this keeps happening, set the environment variable PUSA_GPU_BACKEND to dx12, vulkan, gl or warp and start PUSA again.",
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
    fn defaults_to_auto_and_honours_overrides() {
        assert_eq!(parse_gpu_backend(None), GpuChoice::Auto);
        assert_eq!(parse_gpu_backend(Some("")), GpuChoice::Auto);
        assert_eq!(parse_gpu_backend(Some("auto")), GpuChoice::Auto);
        assert_eq!(parse_gpu_backend(Some("dx12")), GpuChoice::Dx12);
        assert_eq!(parse_gpu_backend(Some("GL")), GpuChoice::Gl);
        assert_eq!(parse_gpu_backend(Some("opengl")), GpuChoice::Gl);
        assert_eq!(parse_gpu_backend(Some("vulkan")), GpuChoice::Vulkan);
        assert_eq!(parse_gpu_backend(Some("warp")), GpuChoice::Warp);
        assert_eq!(parse_gpu_backend(Some("unknown")), GpuChoice::Auto);
    }

    fn info(
        backend: eframe::wgpu::Backend,
        device_type: eframe::wgpu::DeviceType,
    ) -> eframe::wgpu::AdapterInfo {
        eframe::wgpu::AdapterInfo::new(device_type, backend)
    }

    #[test]
    fn auto_chain_prefers_dx12_hardware_then_vulkan_then_warp_then_gl() {
        use eframe::wgpu::{Backend, DeviceType};
        let dx12_discrete = info(Backend::Dx12, DeviceType::DiscreteGpu);
        let dx12_integrated = info(Backend::Dx12, DeviceType::IntegratedGpu);
        let vulkan_discrete = info(Backend::Vulkan, DeviceType::DiscreteGpu);
        let vulkan_integrated = info(Backend::Vulkan, DeviceType::IntegratedGpu);
        let warp = info(Backend::Dx12, DeviceType::Cpu);
        let gl_integrated = info(Backend::Gl, DeviceType::IntegratedGpu);
        let gl_software = info(Backend::Gl, DeviceType::Cpu);

        let ordered = [
            &dx12_discrete,
            &dx12_integrated,
            &vulkan_discrete,
            &vulkan_integrated,
            &warp,
            &gl_integrated,
            &gl_software,
        ];
        let rank = |info: &eframe::wgpu::AdapterInfo| -> Option<u32> {
            hardware_rank(info, Backend::Dx12, 400)
                .or_else(|| hardware_rank(info, Backend::Vulkan, 300))
                .or_else(|| warp_rank(info).map(|_| 200))
                .or_else(|| gl_rank(info).map(|value| 100 + value))
        };
        let ranks: Vec<u32> = ordered.iter().filter_map(|info| rank(info)).collect();
        assert_eq!(ranks.len(), ordered.len());
        for pair in ranks.windows(2) {
            assert!(
                pair[0] > pair[1],
                "ranks not strictly descending: {ranks:?}"
            );
        }
        // Old Intel iGPU + NVIDIA dGPU on Windows 10: DX12 discrete wins.
        assert!(rank(&dx12_discrete) > rank(&dx12_integrated));
        // WARP is selected when no hardware DX12/Vulkan adapter exists, so the
        // crash-prone OpenGL path is never used while WARP is available.
        assert!(rank(&warp) > rank(&gl_integrated));
        assert_eq!(warp_rank(&warp), Some(1));
        assert_eq!(warp_rank(&dx12_integrated), None);
        assert_eq!(hardware_rank(&warp, Backend::Dx12, 400), None);
        assert_eq!(
            hardware_rank(
                &info(Backend::Vulkan, DeviceType::Cpu),
                Backend::Vulkan,
                300
            ),
            None
        );
        assert_eq!(gl_rank(&gl_integrated), Some(2));
        assert_eq!(gl_rank(&warp), None);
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
