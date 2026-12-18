//! Embed the grayscale PUSA icon into the installer stub.
//!
//! A generated `setup.exe` is the embedded Rust stub followed by a manifest
//! and the payload ZIP. The stub is copied to a scratch file, its icon
//! resources are replaced with a grayscale PUSA icon drawn from the GUI's
//! `assets/PUSA.png`, and the patched bytes are used as the prefix of the
//! final package. Every captured setup and uninstaller therefore shows the
//! PUSA mark instead of the captured application's icon.

use std::ffi::{OsStr, OsString};
use std::fs;
use std::io::Cursor;
use std::os::windows::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::ptr;

use winapi::shared::basetsd::LONG_PTR;
use winapi::shared::minwindef::{BOOL, DWORD, FALSE, HMODULE, LPVOID, TRUE, WORD};
use winapi::shared::ntdef::{LPCWSTR, LPWSTR};
use winapi::um::libloaderapi::{
    EnumResourceNamesW, FreeLibrary, LoadLibraryExW, LOAD_LIBRARY_AS_DATAFILE,
};
use winapi::um::winbase::{
    BeginUpdateResourceW, EndUpdateResourceW, EnumResourceLanguagesW, UpdateResourceW,
};
use winapi::um::winuser::{MAKEINTRESOURCEW, RT_GROUP_ICON, RT_ICON};

#[cfg(test)]
use winapi::um::libloaderapi::{FindResourceW, LoadResource, LockResource, SizeofResource};

fn wide(text: &OsStr) -> Vec<u16> {
    text.encode_wide().chain(Some(0)).collect()
}

fn last_error() -> String {
    std::io::Error::last_os_error().to_string()
}

unsafe extern "system" fn collect_name(
    _module: HMODULE,
    _kind: LPCWSTR,
    name: LPWSTR,
    data: LONG_PTR,
) -> BOOL {
    let names = &mut *(data as *mut Vec<usize>);
    names.push(name as usize);
    TRUE
}

unsafe extern "system" fn collect_language(
    _module: HMODULE,
    _kind: LPCWSTR,
    _name: LPCWSTR,
    language: WORD,
    data: LONG_PTR,
) -> BOOL {
    let languages = &mut *(data as *mut Vec<u16>);
    languages.push(language);
    TRUE
}

unsafe fn resource_names(module: HMODULE, kind: LPCWSTR) -> Vec<usize> {
    let mut names: Vec<usize> = Vec::new();
    EnumResourceNamesW(
        module,
        kind,
        Some(collect_name),
        &mut names as *mut _ as LONG_PTR,
    );
    names
}

unsafe fn resource_languages(module: HMODULE, kind: LPCWSTR, name: usize) -> Vec<u16> {
    let mut languages: Vec<u16> = Vec::new();
    EnumResourceLanguagesW(
        module,
        kind,
        name as LPCWSTR,
        Some(collect_language),
        &mut languages as *mut _ as LONG_PTR,
    );
    if languages.is_empty() {
        languages.push(0);
    }
    languages
}

/// An owned copy of a resource name. Ordinal names are kept as the encoded
/// pointer value; string names are copied while the module is still loaded so
/// they remain valid when passed to `UpdateResourceW` later.
#[derive(Clone)]
enum ResourceName {
    Ordinal(usize),
    Text(Vec<u16>),
}

impl ResourceName {
    fn as_ptr(&self) -> LPCWSTR {
        match self {
            ResourceName::Ordinal(value) => *value as LPCWSTR,
            ResourceName::Text(text) => text.as_ptr(),
        }
    }
}

unsafe fn copy_resource_name(name: usize) -> ResourceName {
    if (name >> 16) == 0 {
        return ResourceName::Ordinal(name);
    }
    let mut out: Vec<u16> = Vec::new();
    let mut cursor = name as *const u16;
    for _ in 0..1024 {
        let ch = *cursor;
        out.push(ch);
        if ch == 0 {
            break;
        }
        cursor = cursor.add(1);
    }
    ResourceName::Text(out)
}

#[cfg(test)]
unsafe fn resource_bytes(module: HMODULE, name: usize, kind: LPCWSTR) -> Option<Vec<u8>> {
    let info = FindResourceW(module, name as LPCWSTR, kind);
    if info.is_null() {
        return None;
    }
    let size = SizeofResource(module, info) as usize;
    if size == 0 {
        return None;
    }
    let handle = LoadResource(module, info);
    if handle.is_null() {
        return None;
    }
    let data = LockResource(handle) as *const u8;
    if data.is_null() {
        return None;
    }
    Some(std::slice::from_raw_parts(data, size).to_vec())
}

struct GroupEntry {
    width: u8,
    height: u8,
    colors: u8,
    reserved: u8,
    planes: u16,
    bit_count: u16,
    image: Vec<u8>,
}

struct IconGroup {
    /// Header bytes (reserved + type) copied from the source group.
    header: [u8; 4],
    entries: Vec<GroupEntry>,
}

impl IconGroup {
    fn serialise(&self) -> Vec<u8> {
        let mut out = Vec::with_capacity(6 + self.entries.len() * 14);
        out.extend_from_slice(&self.header);
        out.extend_from_slice(&(self.entries.len() as u16).to_le_bytes());
        for (index, entry) in self.entries.iter().enumerate() {
            out.push(entry.width);
            out.push(entry.height);
            out.push(entry.colors);
            out.push(entry.reserved);
            out.extend_from_slice(&entry.planes.to_le_bytes());
            out.extend_from_slice(&entry.bit_count.to_le_bytes());
            out.extend_from_slice(&(entry.image.len() as u32).to_le_bytes());
            out.extend_from_slice(&((index + 1) as u16).to_le_bytes());
        }
        out
    }
}

#[cfg(test)]
unsafe fn read_icon_group(module: HMODULE) -> Result<IconGroup, String> {
    let mut groups = resource_names(module, RT_GROUP_ICON);
    if groups.is_empty() {
        return Err("the executable has no icon resources".to_string());
    }
    // Prefer the lowest numeric group: that is the icon Explorer and the shell
    // pick for the executable.
    groups.sort_by_key(|name| {
        let ordinal = (*name >> 16) == 0;
        (!ordinal, *name)
    });
    let group_name = groups[0];

    let data = resource_bytes(module, group_name, RT_GROUP_ICON)
        .ok_or_else(|| "cannot read the application icon group".to_string())?;
    if data.len() < 6 {
        return Err("the application icon group is truncated".to_string());
    }
    let count = u16::from_le_bytes([data[4], data[5]]) as usize;
    if count == 0 || count > 64 || data.len() < 6 + count * 14 {
        return Err("the application icon group is malformed".to_string());
    }

    let mut entries = Vec::with_capacity(count);
    for index in 0..count {
        let offset = 6 + index * 14;
        let entry = &data[offset..offset + 14];
        let icon_id = u16::from_le_bytes([entry[12], entry[13]]);
        if icon_id == 0 {
            continue;
        }
        let image = match resource_bytes(module, icon_id as usize, RT_ICON) {
            Some(bytes) if !bytes.is_empty() => bytes,
            _ => continue,
        };
        entries.push(GroupEntry {
            width: entry[0],
            height: entry[1],
            colors: entry[2],
            reserved: entry[3],
            planes: u16::from_le_bytes([entry[4], entry[5]]),
            bit_count: u16::from_le_bytes([entry[6], entry[7]]),
            image,
        });
    }
    if entries.is_empty() {
        return Err("the application icon group has no usable images".to_string());
    }
    let header = [data[0], data[1], data[2], data[3]];
    Ok(IconGroup { header, entries })
}

/// Replace every icon group in `target` with `group`.
unsafe fn write_icon_group(target: &Path, group: &IconGroup) -> Result<(), String> {
    let target_w = wide(target.as_os_str());

    // Enumerate the existing icon resources (if any) so they can be deleted
    // before the new ones are written. A fresh stub normally has none, but
    // deleting makes repeated patching deterministic.
    let mut deletions: Vec<(bool, ResourceName, u16)> = Vec::new();
    let existing = LoadLibraryExW(target_w.as_ptr(), ptr::null_mut(), LOAD_LIBRARY_AS_DATAFILE);
    if !existing.is_null() {
        for (is_group, kind) in [(true, RT_GROUP_ICON), (false, RT_ICON)] {
            for name in resource_names(existing, kind) {
                let owned = copy_resource_name(name);
                for language in resource_languages(existing, kind, name) {
                    deletions.push((is_group, owned.clone(), language));
                }
            }
        }
        FreeLibrary(existing);
    }

    let update = BeginUpdateResourceW(target_w.as_ptr(), FALSE);
    if update.is_null() {
        return Err(format!(
            "cannot begin updating {}: {}",
            target.display(),
            last_error()
        ));
    }

    for (is_group, name, language) in deletions {
        let kind = if is_group { RT_GROUP_ICON } else { RT_ICON };
        UpdateResourceW(update, kind, name.as_ptr(), language, ptr::null_mut(), 0);
    }

    let serialised = group.serialise();
    let mut ok = UpdateResourceW(
        update,
        RT_GROUP_ICON,
        MAKEINTRESOURCEW(1),
        0,
        serialised.as_ptr() as LPVOID,
        serialised.len() as DWORD,
    ) != 0;

    for (index, entry) in group.entries.iter().enumerate() {
        ok = UpdateResourceW(
            update,
            RT_ICON,
            MAKEINTRESOURCEW((index + 1) as WORD),
            0,
            entry.image.as_ptr() as LPVOID,
            entry.image.len() as DWORD,
        ) != 0
            && ok;
    }

    let ended = EndUpdateResourceW(update, if ok { FALSE } else { TRUE }) != 0;
    if !ok || !ended {
        return Err(format!(
            "cannot write the application icon into the installer: {}",
            last_error()
        ));
    }
    Ok(())
}

/// Check the minimum a patched prefix must satisfy to stay runnable: an MZ
/// header and a PE signature at the offset it points to. The patched file may
/// legitimately be smaller than the pristine stub because replacing a large
/// default icon with a smaller application icon shrinks the resource section
/// when Windows rewrites it, so the size is not a validity criterion.
fn looks_like_pe(bytes: &[u8]) -> bool {
    if bytes.len() < 0x40 || &bytes[..2] != b"MZ" {
        return false;
    }
    let pe_offset =
        u32::from_le_bytes([bytes[0x3c], bytes[0x3d], bytes[0x3e], bytes[0x3f]]) as usize;
    match pe_offset.checked_add(4) {
        Some(end) if end <= bytes.len() => &bytes[pe_offset..end] == b"PE\0\0",
        _ => false,
    }
}

/// Write an icon group into a scratch copy of the installer stub and return
/// the patched bytes.
fn write_group_to_stub(
    stub: &[u8],
    group: &IconGroup,
    scratch_dir: &Path,
) -> Result<Vec<u8>, String> {
    let mut name = OsString::from(format!("pusa-stub-icon-{}", std::process::id()));
    let n = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    name.push(format!("-{}.exe", n));
    let temp: PathBuf = scratch_dir.join(name);

    fs::write(&temp, stub).map_err(|e| format!("cannot stage installer stub: {}", e))?;
    let result = unsafe { write_icon_group(&temp, group) };
    let patched = fs::read(&temp).map_err(|e| format!("cannot read patched stub: {}", e));
    let _ = fs::remove_file(&temp);

    result?;
    let patched = patched?;
    if !looks_like_pe(&patched) {
        return Err("patched installer stub is not a valid executable".to_string());
    }
    Ok(patched)
}

/// The colour PUSA icon shipped with the GUI.
const PUSA_ICON_PNG: &[u8] = include_bytes!("../assets/PUSA.png");

/// Build the grayscale PUSA icon used on every captured setup. Sizes match
/// the usual Explorer/Alt-Tab range, and the 256 px entry is stored as PNG so
/// the setup stays reasonably small.
fn monochrome_pusa_group() -> Result<IconGroup, String> {
    let source = image::load_from_memory(PUSA_ICON_PNG)
        .map_err(|e| format!("cannot decode the PUSA icon: {}", e))?
        .to_rgba8();
    let mut entries = Vec::new();
    for &size in &[16u32, 24, 32, 48, 64, 128, 256] {
        let resized =
            image::imageops::resize(&source, size, size, image::imageops::FilterType::Lanczos3);
        let mut gray = image::RgbaImage::new(size, size);
        for (x, y, pixel) in resized.enumerate_pixels() {
            let [r, g, b, a] = pixel.0;
            let luma = ((299u32 * r as u32 + 587u32 * g as u32 + 114u32 * b as u32) / 1000) as u8;
            gray.put_pixel(x, y, image::Rgba([luma, luma, luma, a]));
        }
        let mut png = Vec::new();
        image::DynamicImage::ImageRgba8(gray)
            .write_to(&mut Cursor::new(&mut png), image::ImageFormat::Png)
            .map_err(|e| format!("cannot encode the PUSA icon: {}", e))?;
        entries.push(GroupEntry {
            width: if size == 256 { 0 } else { size as u8 },
            height: if size == 256 { 0 } else { size as u8 },
            colors: 0,
            reserved: 0,
            planes: 1,
            bit_count: 32,
            image: png,
        });
    }
    Ok(IconGroup {
        header: [0, 0, 1, 0],
        entries,
    })
}

/// Return the stub bytes with the grayscale PUSA icon embedded. Every
/// generated setup uses this icon instead of the captured application's icon.
pub fn with_pusa_icon(stub: &[u8], scratch_dir: &Path) -> Result<Vec<u8>, String> {
    let group = monochrome_pusa_group()?;
    write_group_to_stub(stub, &group, scratch_dir)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accepts_a_pe_image_with_only_headers() {
        assert!(!looks_like_pe(b""));
        assert!(!looks_like_pe(b"MZ"));
        let mut bytes = vec![0u8; 0x80];
        bytes[..2].copy_from_slice(b"MZ");
        bytes[0x3c..0x40].copy_from_slice(&0x40u32.to_le_bytes());
        assert!(!looks_like_pe(&bytes));
        bytes[0x40..0x44].copy_from_slice(b"PE\0\0");
        assert!(looks_like_pe(&bytes));
        bytes[0x3c..0x40].copy_from_slice(&0x1000u32.to_le_bytes());
        assert!(!looks_like_pe(&bytes));
    }

    #[test]
    fn builds_a_grayscale_pusa_icon_group() {
        let group = monochrome_pusa_group().unwrap();
        assert_eq!(group.entries.len(), 7);
        assert_eq!(group.header, [0, 0, 1, 0]);
        let png = &group.entries[2].image;
        assert!(png.starts_with(&[0x89, b'P', b'N', b'G']));
        let image = image::load_from_memory(png).unwrap().to_rgba8();
        assert!(image
            .pixels()
            .all(|pixel| pixel.0[0] == pixel.0[1] && pixel.0[1] == pixel.0[2]));
    }

    #[test]
    fn embedded_stub_resources_hold_the_grayscale_pusa_icon() {
        let root =
            std::env::temp_dir().join(format!("pusa_icon_resource_check_{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).unwrap();
        let patched = with_pusa_icon(crate::setup::stub_bytes(), &root).unwrap();
        let check = root.join("check.exe");
        fs::write(&check, patched).unwrap();
        let path_w = wide(check.as_os_str());
        unsafe {
            let module = LoadLibraryExW(path_w.as_ptr(), ptr::null_mut(), LOAD_LIBRARY_AS_DATAFILE);
            assert!(!module.is_null(), "cannot load the patched stub");
            let group = read_icon_group(module).unwrap();
            FreeLibrary(module);
            assert_eq!(group.header, [0, 0, 1, 0]);
            assert_eq!(group.entries.len(), 7);
            for entry in &group.entries {
                assert!(!entry.image.is_empty(), "embedded icon entry is empty");
                let image = image::load_from_memory(&entry.image).unwrap().to_rgba8();
                assert!(
                    image
                        .pixels()
                        .all(|pixel| pixel.0[0] == pixel.0[1] && pixel.0[1] == pixel.0[2]),
                    "embedded setup icon is not grayscale"
                );
            }
            // The 256 px entry is stored as PNG; the smaller sizes are PNG too
            // so every resource decodes with a single codec.
            assert!(group.entries[6]
                .image
                .starts_with(&[0x89, b'P', b'N', b'G']));
        }
        let _ = fs::remove_dir_all(&root);
    }
}
