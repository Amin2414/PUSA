//! Rendering backend selection for the portable Windows 10/11 chain.
//!
//! `PUSA_GPU_BACKEND` can force one backend; otherwise PUSA tries DirectX 12
//! hardware, Vulkan hardware, DirectX 12 WARP and finally OpenGL. Ranking
//! helpers live here so unit tests cover them without touching a window.

/// User-selectable rendering backend (`PUSA_GPU_BACKEND`). `Auto` keeps the
/// default chain that works on both Windows 10 and Windows 11, including
/// machines without DirectX 12 hardware or with an old OpenGL driver.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GpuChoice {
    Auto,
    Dx12,
    Vulkan,
    Gl,
    Warp,
}

pub fn parse_gpu_backend(value: Option<&str>) -> GpuChoice {
    match value.map(|v| v.trim().to_ascii_lowercase()).as_deref() {
        Some("gl") | Some("opengl") | Some("gles") => GpuChoice::Gl,
        Some("vulkan") => GpuChoice::Vulkan,
        Some("dx12") => GpuChoice::Dx12,
        Some("warp") | Some("software") => GpuChoice::Warp,
        _ => GpuChoice::Auto,
    }
}

pub fn device_bonus(device_type: eframe::wgpu::DeviceType) -> u32 {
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
pub fn hardware_rank(
    info: &eframe::wgpu::AdapterInfo,
    backend: eframe::wgpu::Backend,
    base: u32,
) -> Option<u32> {
    (info.backend == backend && info.device_type != eframe::wgpu::DeviceType::Cpu)
        .then(|| base + device_bonus(info.device_type))
}

pub fn warp_rank(info: &eframe::wgpu::AdapterInfo) -> Option<u32> {
    use eframe::wgpu::{Backend, DeviceType};
    (info.backend == Backend::Dx12 && info.device_type == DeviceType::Cpu).then_some(1)
}

pub fn gl_rank(info: &eframe::wgpu::AdapterInfo) -> Option<u32> {
    use eframe::wgpu::{Backend, DeviceType};
    (info.backend == Backend::Gl).then_some(match info.device_type {
        DeviceType::DiscreteGpu => 3,
        DeviceType::Cpu => 1,
        _ => 2,
    })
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
