//! Extract an application icon to a cached PNG without external image tools.

use std::collections::hash_map::DefaultHasher;
use std::ffi::OsStr;
use std::fs;
use std::hash::{Hash, Hasher};
use std::os::windows::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::ptr;

use winapi::shared::minwindef::UINT;
use winapi::shared::windef::{HBITMAP, HDC, HGDIOBJ, HICON};
use winapi::um::shellapi::{ExtractAssociatedIconW, ExtractIconExW};
use winapi::um::wingdi::{
    CreateCompatibleDC, DeleteDC, DeleteObject, GetBitmapBits, GetDIBits, GetObjectW, SelectObject,
    BITMAP, BITMAPINFO, BITMAPINFOHEADER, BI_RGB, DIB_RGB_COLORS,
};
use winapi::um::winuser::{DestroyIcon, GetDC, GetIconInfo, ReleaseDC, ICONINFO};

use crate::capture;
use crate::core::Log;

fn wide(s: &str) -> Vec<u16> {
    OsStr::new(s).encode_wide().chain(Some(0)).collect()
}

fn parse_display_icon(value: &str) -> (String, i32) {
    let s = value.trim().trim_matches('"').trim();
    if s.is_empty() {
        return (String::new(), 0);
    }
    if let Some(pos) = s.rfind(',') {
        let path = s[..pos].trim().trim_matches('"').to_string();
        let idx = s[pos + 1..].trim().parse::<i32>().unwrap_or(0);
        (path, idx.max(0))
    } else {
        (s.to_string(), 0)
    }
}

fn hicon_for(path: &str, index: i32) -> HICON {
    let w = wide(path);
    let mut large: HICON = ptr::null_mut();
    unsafe {
        let n = ExtractIconExW(w.as_ptr(), index, &mut large, ptr::null_mut(), 1);
        if n > 0 && !large.is_null() {
            return large;
        }
    }
    let mut w = wide(path);
    let mut idx: u16 = 0;
    unsafe {
        let h = ExtractAssociatedIconW(ptr::null_mut(), w.as_mut_ptr(), &mut idx);
        if !h.is_null() {
            return h;
        }
    }
    ptr::null_mut()
}

const ICON_CACHE_DIR: &str = "pusa_icons_v2";

fn save_bgra_as_png(
    buf: &[u8],
    mask: Option<(&[u8], usize)>,
    width: usize,
    height: usize,
    out: &Path,
) -> Option<()> {
    if width == 0 || height == 0 || buf.len() < width * height * 4 {
        return None;
    }
    let has_alpha = buf.chunks_exact(4).any(|pixel| pixel[3] != 0);
    let mut rgba = vec![0u8; width * height * 4];
    for y in 0..height {
        let src_row = height - 1 - y;
        for x in 0..width {
            let si = (src_row * width + x) * 4;
            let di = (y * width + x) * 4;
            let b = buf[si];
            let g = buf[si + 1];
            let r = buf[si + 2];
            // Keep the icon's alpha channel instead of compositing it onto
            // white. Colour-less 32-bit icons fall back to their AND mask so
            // legacy icons still get transparent backgrounds.
            let alpha = if has_alpha {
                buf[si + 3]
            } else {
                match mask {
                    Some((bits, stride)) => {
                        let byte = bits.get(src_row * stride + x / 8).copied().unwrap_or(0);
                        if byte & (0x80u8 >> (x % 8)) != 0 {
                            0
                        } else {
                            255
                        }
                    }
                    None => 255,
                }
            };
            let (rr, gg, bb) = if alpha == 0 { (0, 0, 0) } else { (r, g, b) };
            rgba[di] = rr;
            rgba[di + 1] = gg;
            rgba[di + 2] = bb;
            rgba[di + 3] = alpha;
        }
    }
    let img = image::RgbaImage::from_raw(width as u32, height as u32, rgba)?;
    img.save(out).ok()?;
    Some(())
}

fn hicon_to_png(hicon: HICON, base: &str) -> Option<PathBuf> {
    unsafe {
        let mut info: ICONINFO = std::mem::zeroed();
        if GetIconInfo(hicon, &mut info) == 0 {
            return None;
        }
        let color: HBITMAP = info.hbmColor;
        let mask: HBITMAP = info.hbmMask;
        if color.is_null() {
            if !mask.is_null() {
                DeleteObject(mask as HGDIOBJ);
            }
            return None;
        }
        let mut bm: BITMAP = std::mem::zeroed();
        let got = GetObjectW(
            color as HGDIOBJ,
            std::mem::size_of::<BITMAP>() as i32,
            &mut bm as *mut _ as *mut _,
        );
        if got == 0 || bm.bmWidth <= 0 || bm.bmHeight <= 0 {
            DeleteObject(color as HGDIOBJ);
            if !mask.is_null() {
                DeleteObject(mask as HGDIOBJ);
            }
            return None;
        }
        let width = bm.bmWidth as usize;
        let height = bm.bmHeight as usize;

        let hdc: HDC = GetDC(ptr::null_mut());
        let mem: HDC = CreateCompatibleDC(hdc);
        let old: HGDIOBJ = SelectObject(mem, color as HGDIOBJ);

        let mut bih: BITMAPINFOHEADER = std::mem::zeroed();
        bih.biSize = std::mem::size_of::<BITMAPINFOHEADER>() as u32;
        bih.biWidth = width as i32;
        bih.biHeight = height as i32; // bottom-up
        bih.biPlanes = 1;
        bih.biBitCount = 32;
        bih.biCompression = BI_RGB;
        bih.biSizeImage = (width * height * 4) as u32;
        let mut bmi: BITMAPINFO = std::mem::zeroed();
        bmi.bmiHeader = bih;

        let mut buf = vec![0u8; width * height * 4];
        let lines = GetDIBits(
            mem,
            color,
            0,
            height as UINT,
            buf.as_mut_ptr() as *mut _,
            &mut bmi,
            DIB_RGB_COLORS,
        );

        // The colour bitmap may have no usable alpha channel; read the AND
        // mask as a fallback so legacy icons keep transparent backgrounds.
        let mut mask_storage: Option<(Vec<u8>, usize)> = None;
        if !mask.is_null() {
            let mut mbm: BITMAP = std::mem::zeroed();
            let got_mask = GetObjectW(
                mask as HGDIOBJ,
                std::mem::size_of::<BITMAP>() as i32,
                &mut mbm as *mut _ as *mut _,
            );
            if got_mask != 0 && mbm.bmWidthBytes > 0 {
                let len = mbm.bmWidthBytes as usize * height;
                let mut bits = vec![0u8; len];
                if GetBitmapBits(mask, len as i32, bits.as_mut_ptr() as *mut _) > 0 {
                    mask_storage = Some((bits, mbm.bmWidthBytes as usize));
                }
            }
        }

        SelectObject(mem, old);
        DeleteDC(mem);
        ReleaseDC(ptr::null_mut(), hdc);
        DeleteObject(color as HGDIOBJ);
        if !mask.is_null() {
            DeleteObject(mask as HGDIOBJ);
        }

        if lines == 0 {
            return None;
        }
        let dir = std::env::temp_dir().join(ICON_CACHE_DIR);
        let _ = fs::create_dir_all(&dir);
        let out = dir.join(format!("{}.png", base));
        let mask_ref = mask_storage
            .as_ref()
            .map(|(bits, stride)| (bits.as_slice(), *stride));
        save_bgra_as_png(&buf, mask_ref, width, height, &out)?;
        Some(out)
    }
}

fn cache_key(text: &str) -> String {
    let mut hasher = DefaultHasher::new();
    text.hash(&mut hasher);
    format!("app_{:08x}", hasher.finish() as u32)
}

/// Microsoft Store packages declare PNG logos instead of executable icons.
/// Decode the logo directly and store a small cached copy for the icon worker.
fn image_file_to_png(path: &str, base: &str) -> Option<PathBuf> {
    let dir = std::env::temp_dir().join(ICON_CACHE_DIR);
    let _ = fs::create_dir_all(&dir);
    let out = dir.join(format!("{}.png", base));
    if out.is_file() {
        return Some(out);
    }
    let img = image::open(path).ok()?;
    let img = if img.width() > 256 || img.height() > 256 {
        img.thumbnail(256, 256)
    } else {
        img
    };
    img.save(&out).ok()?;
    Some(out)
}

fn is_image_file(path: &str) -> bool {
    Path::new(path)
        .extension()
        .and_then(|ext| ext.to_str())
        .map(|ext| {
            matches!(
                ext.to_ascii_lowercase().as_str(),
                "png" | "jpg" | "jpeg" | "bmp" | "gif" | "webp" | "ico"
            )
        })
        .unwrap_or(false)
}

/// Return a cached PNG path for an app's icon.
///
/// Tries the DisplayIcon value first, then the app's detected main executable.
pub fn extract_app_icon(
    display_icon: &str,
    app: Option<&capture::AppInfo>,
    _log: &Log,
) -> Option<PathBuf> {
    let (path, index) = parse_display_icon(display_icon);
    if !path.is_empty() && Path::new(&path).is_file() {
        let base = cache_key(&format!("{}#{}", path, index));
        let out = std::env::temp_dir()
            .join(ICON_CACHE_DIR)
            .join(format!("{}.png", base));
        if out.is_file() {
            return Some(out);
        }
        // Store app logos are plain image files (for example `AppList.png`);
        // ExtractIconEx only understands PE/ICO resources.
        if is_image_file(&path) {
            if let Some(png) = image_file_to_png(&path, &base) {
                return Some(png);
            }
        }
        let h = hicon_for(&path, index);
        if !h.is_null() {
            let png = hicon_to_png(h, &base);
            unsafe {
                DestroyIcon(h);
            }
            if png.is_some() {
                return png;
            }
        }
    }

    if let Some(info) = app {
        let mut exe = capture::detect_main_exe(info, None);
        if exe
            .as_deref()
            .map(|p| !Path::new(p).is_file())
            .unwrap_or(true)
        {
            let folder = capture::guess_install_folder(info);
            if !folder.is_empty() && Path::new(&folder).is_dir() {
                let (pic, _) = parse_display_icon(display_icon);
                let stem = Path::new(&pic)
                    .file_stem()
                    .map(|s| s.to_string_lossy().to_lowercase())
                    .unwrap_or_default();
                let mut found = None;
                if !stem.is_empty() {
                    for entry in walkdir::WalkDir::new(&folder).into_iter().flatten() {
                        if entry.file_type().is_file()
                            && entry.file_name().to_string_lossy().to_lowercase()
                                == format!("{}.exe", stem)
                        {
                            found = Some(entry.path().to_string_lossy().to_string());
                            break;
                        }
                    }
                }
                exe = found.or_else(|| capture::best_exe(info, &folder));
            }
        }
        if let Some(exe) = exe {
            if Path::new(&exe).is_file() {
                let base = cache_key(&format!("{}#0", exe));
                let out = std::env::temp_dir()
                    .join(ICON_CACHE_DIR)
                    .join(format!("{}.png", base));
                if out.is_file() {
                    return Some(out);
                }
                let h = hicon_for(&exe, 0);
                if !h.is_null() {
                    let png = hicon_to_png(h, &base);
                    unsafe {
                        DestroyIcon(h);
                    }
                    if png.is_some() {
                        return png;
                    }
                }
            }
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn store_png_logos_are_loaded_directly() {
        let root =
            std::env::temp_dir().join(format!("pusa_store_icon_test_{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).unwrap();
        let logo = root.join("AppList.png");
        let img = image::RgbaImage::from_pixel(8, 8, image::Rgba([12, 34, 56, 255]));
        img.save(&logo).unwrap();
        let base = cache_key(&format!("{}#0", logo.to_string_lossy()));
        let cached = image_file_to_png(&logo.to_string_lossy(), &base)
            .expect("PNG store logo should decode");
        assert!(cached.is_file());
        let decoded = image::open(&cached).unwrap();
        assert_eq!((decoded.width(), decoded.height()), (8, 8));

        let app = capture::AppInfo {
            display_icon: logo.to_string_lossy().to_string(),
            ..Default::default()
        };
        let log: Log = std::sync::Arc::new(|_| {});
        let icon = extract_app_icon(&app.display_icon, Some(&app), &log);
        assert!(icon.is_some(), "Store package logo should produce an icon");
        let _ = fs::remove_dir_all(&root);
    }
}
