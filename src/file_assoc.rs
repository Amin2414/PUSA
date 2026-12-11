//! `.psbu` file association and the icon Explorer shows for backup files.
//!
//! The association is (re)written at every start so it always points at the
//! running executable, which keeps it correct for both the installed build and
//! the portable build. The icon is generated from the embedded PNG and cached
//! in the data directory, where Windows can read it as a normal `.ico` file.

use std::fs;
use std::path::PathBuf;

use image::imageops::FilterType;
use image::RgbaImage;
use winreg::enums::HKEY_CURRENT_USER;
use winreg::RegKey;

use crate::core;

const ICON_PNG: &[u8] = include_bytes!("../assets/psbu.png");
const PROG_ID: &str = "PUSA.psbu";
const ICON_SIZES: &[u32] = &[16, 24, 32, 48, 64, 128, 256];

/// Register `.psbu` with the current executable and install the file icon.
pub fn register() -> Result<(), String> {
    let exe =
        std::env::current_exe().map_err(|e| format!("cannot locate the PUSA executable: {}", e))?;
    let ico = write_icon()?;

    let hkcu = RegKey::predef(HKEY_CURRENT_USER);
    let (ext, _) = hkcu
        .create_subkey(r"Software\Classes\.psbu")
        .map_err(|e| format!("cannot register the .psbu extension: {}", e))?;
    ext.set_value("", &PROG_ID)
        .map_err(|e| format!("cannot register the .psbu extension: {}", e))?;

    let (prog, _) = hkcu
        .create_subkey(format!(r"Software\Classes\{}", PROG_ID))
        .map_err(|e| format!("cannot register the .psbu file type: {}", e))?;
    prog.set_value("", &"PUSA application backup")
        .map_err(|e| format!("cannot register the .psbu file type: {}", e))?;

    let (icon, _) = hkcu
        .create_subkey(format!(r"Software\Classes\{}\DefaultIcon", PROG_ID))
        .map_err(|e| format!("cannot register the .psbu icon: {}", e))?;
    icon.set_value("", &format!("\"{}\",0", ico.display()))
        .map_err(|e| format!("cannot register the .psbu icon: {}", e))?;

    let (command, _) = hkcu
        .create_subkey(format!(r"Software\Classes\{}\shell\open\command", PROG_ID))
        .map_err(|e| format!("cannot register the .psbu open command: {}", e))?;
    command
        .set_value("", &format!("\"{}\" \"%1\"", exe.display()))
        .map_err(|e| format!("cannot register the .psbu open command: {}", e))?;

    notify_shell();
    Ok(())
}

fn write_icon() -> Result<PathBuf, String> {
    let path = core::workflow_dir("file-assoc").join("psbu.ico");
    let bytes = icon_bytes().ok_or_else(|| "cannot decode the .psbu icon".to_string())?;
    let current = fs::read(&path).unwrap_or_default();
    if current != bytes {
        fs::write(&path, &bytes).map_err(|e| format!("cannot write {}: {}", path.display(), e))?;
    }
    Ok(path)
}

/// Build a multi-size ICO from the embedded PNG.
pub fn icon_bytes() -> Option<Vec<u8>> {
    let source = image::load_from_memory(ICON_PNG).ok()?.to_rgba8();
    Some(encode_ico(&source))
}

fn encode_ico(source: &RgbaImage) -> Vec<u8> {
    let mut images: Vec<(u32, Vec<u8>, u32)> = Vec::new();
    for &size in ICON_SIZES {
        let resized = image::imageops::resize(source, size, size, FilterType::Lanczos3);
        let bytes = encode_bmp_entry(&resized);
        images.push((size, bytes, size));
    }

    let mut out = Vec::new();
    out.extend_from_slice(&0u16.to_le_bytes()); // reserved
    out.extend_from_slice(&1u16.to_le_bytes()); // type: icon
    out.extend_from_slice(&(images.len() as u16).to_le_bytes());

    let mut offset = 6 + images.len() * 16;
    for (size, bytes, _) in &images {
        let edge = if *size >= 256 { 0 } else { *size as u8 };
        out.push(edge);
        out.push(edge);
        out.push(0); // palette colours
        out.push(0); // reserved
        out.extend_from_slice(&1u16.to_le_bytes()); // colour planes
        out.extend_from_slice(&32u16.to_le_bytes()); // bits per pixel
        out.extend_from_slice(&(bytes.len() as u32).to_le_bytes());
        out.extend_from_slice(&(offset as u32).to_le_bytes());
        offset += bytes.len();
    }
    for (_, bytes, _) in &images {
        out.extend_from_slice(bytes);
    }
    out
}

fn encode_bmp_entry(image: &RgbaImage) -> Vec<u8> {
    let size = image.width();
    let mask_row = ((size + 31) / 32) * 4;
    let mask_len = mask_row * size;
    let pixel_len = size * size * 4;
    let mut out = Vec::with_capacity(40 + pixel_len as usize + mask_len as usize);

    out.extend_from_slice(&40u32.to_le_bytes()); // BITMAPINFOHEADER size
    out.extend_from_slice(&(size as i32).to_le_bytes());
    out.extend_from_slice(&((size * 2) as i32).to_le_bytes());
    out.extend_from_slice(&1u16.to_le_bytes()); // planes
    out.extend_from_slice(&32u16.to_le_bytes()); // 32-bit BGRA
    out.extend_from_slice(&0u32.to_le_bytes()); // BI_RGB
    out.extend_from_slice(&(pixel_len + mask_len).to_le_bytes());
    out.extend_from_slice(&0i32.to_le_bytes()); // x pixels/metre
    out.extend_from_slice(&0i32.to_le_bytes()); // y pixels/metre
    out.extend_from_slice(&0u32.to_le_bytes()); // colours used
    out.extend_from_slice(&0u32.to_le_bytes()); // important colours

    // XOR bitmap, bottom-up BGRA. The alpha channel carries transparency.
    for y in (0..size).rev() {
        for x in 0..size {
            let pixel = image.get_pixel(x, y).0;
            out.push(pixel[2]);
            out.push(pixel[1]);
            out.push(pixel[0]);
            out.push(pixel[3]);
        }
    }
    // AND mask: fully opaque, so all bits stay zero.
    out.resize(out.len() + mask_len as usize, 0);
    out
}

#[cfg(windows)]
fn notify_shell() {
    use windows::Win32::UI::Shell::{SHChangeNotify, SHCNE_ASSOCCHANGED, SHCNF_IDLIST};
    unsafe {
        SHChangeNotify(SHCNE_ASSOCCHANGED, SHCNF_IDLIST, None, None);
    }
}

#[cfg(not(windows))]
fn notify_shell() {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn generates_a_multi_size_icon() {
        let bytes = icon_bytes().expect("icon should decode");
        assert!(bytes.len() > 1000);
        assert_eq!(&bytes[0..6], &[0, 0, 1, 0, 7, 0]);
    }

    #[test]
    fn bmp_entry_has_a_header_and_alpha_pixels() {
        let image = RgbaImage::from_pixel(2, 2, image::Rgba([10, 20, 30, 200]));
        let entry = encode_bmp_entry(&image);
        assert_eq!(&entry[0..4], &40u32.to_le_bytes());
        assert_eq!(entry.len(), 40 + 2 * 2 * 4 + 4 * 2);
    }
}
