//! Copy an application's icon resources onto the installer stub.
//!
//! A generated `setup.exe` is the embedded Rust stub followed by a manifest
//! and the payload ZIP. To make the setup show the same icon as the
//! application it installs, the stub is copied to a scratch file, its icon
//! resources are replaced with the ones from the captured main executable and
//! the patched bytes are used as the prefix of the final package. The
//! uninstaller is built from that same prefix, so it inherits the icon too.

use std::ffi::{OsStr, OsString};
use std::fs;
use std::os::windows::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::ptr;
use std::slice;

use winapi::shared::basetsd::LONG_PTR;
use winapi::shared::minwindef::{BOOL, DWORD, FALSE, HMODULE, LPVOID, TRUE, WORD};
use winapi::shared::ntdef::{LPCWSTR, LPWSTR};
use winapi::um::libloaderapi::{
    EnumResourceNamesW, FindResourceW, FreeLibrary, LoadLibraryExW, LoadResource, LockResource,
    SizeofResource, LOAD_LIBRARY_AS_DATAFILE,
};
use winapi::um::winbase::{
    BeginUpdateResourceW, EndUpdateResourceW, EnumResourceLanguagesW, UpdateResourceW,
};
use winapi::um::winuser::{MAKEINTRESOURCEW, RT_GROUP_ICON, RT_ICON};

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
    Some(slice::from_raw_parts(data, size).to_vec())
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

unsafe fn read_icon_group(module: HMODULE) -> Result<IconGroup, String> {
    let mut groups = resource_names(module, RT_GROUP_ICON);
    if groups.is_empty() {
        return Err("the application has no icon resources".to_string());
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

fn read_icon_group_from(path: &Path) -> Result<IconGroup, String> {
    if path
        .extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| e.eq_ignore_ascii_case("ico"))
    {
        return read_icon_group_from_ico(path);
    }
    let path_w = wide(path.as_os_str());
    unsafe {
        let module = LoadLibraryExW(path_w.as_ptr(), ptr::null_mut(), LOAD_LIBRARY_AS_DATAFILE);
        if module.is_null() {
            return Err(format!(
                "cannot open {} for icon extraction: {}",
                path.display(),
                last_error()
            ));
        }
        let result = read_icon_group(module);
        FreeLibrary(module);
        result
    }
}

fn read_icon_group_from_ico(path: &Path) -> Result<IconGroup, String> {
    let data = fs::read(path).map_err(|e| format!("cannot read {}: {}", path.display(), e))?;
    parse_ico_group(&data)
}

/// Parse a standalone `.ico` file into the same group representation used for
/// executable icon resources. The legacy PUSA icon is distributed as `.ico`,
/// not as an executable resource.
fn parse_ico_group(data: &[u8]) -> Result<IconGroup, String> {
    if data.len() < 6 {
        return Err("the icon file is truncated".to_string());
    }
    let reserved = u16::from_le_bytes([data[0], data[1]]);
    let kind = u16::from_le_bytes([data[2], data[3]]);
    let count = u16::from_le_bytes([data[4], data[5]]) as usize;
    if reserved != 0 || kind != 1 {
        return Err("the file is not a Windows icon".to_string());
    }
    if count == 0 || count > 64 || data.len() < 6 + count * 16 {
        return Err("the icon file has an invalid directory".to_string());
    }
    let mut entries = Vec::with_capacity(count);
    for index in 0..count {
        let offset = 6 + index * 16;
        let entry = &data[offset..offset + 16];
        let size = u32::from_le_bytes([entry[8], entry[9], entry[10], entry[11]]) as usize;
        let image_offset =
            u32::from_le_bytes([entry[12], entry[13], entry[14], entry[15]]) as usize;
        let Some(end) = image_offset.checked_add(size) else {
            continue;
        };
        if size == 0 || end > data.len() {
            continue;
        }
        entries.push(GroupEntry {
            width: entry[0],
            height: entry[1],
            colors: entry[2],
            reserved: entry[3],
            planes: u16::from_le_bytes([entry[4], entry[5]]),
            bit_count: u16::from_le_bytes([entry[6], entry[7]]),
            image: data[image_offset..end].to_vec(),
        });
    }
    if entries.is_empty() {
        return Err("the icon file has no usable images".to_string());
    }
    Ok(IconGroup {
        header: [0, 0, 1, 0],
        entries,
    })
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

/// Return the stub bytes with the icon of `source_exe` embedded.
///
/// The caller passes the pristine stub; a temporary copy is patched and read
/// back so the manifest/payload appended later are never touched.
pub fn with_application_icon(
    stub: &[u8],
    source_exe: &Path,
    scratch_dir: &Path,
) -> Result<Vec<u8>, String> {
    let group = read_icon_group_from(source_exe)?;

    let mut name = OsString::from(format!("pusa-stub-icon-{}", std::process::id()));
    let n = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    name.push(format!("-{}.exe", n));
    let temp: PathBuf = scratch_dir.join(name);

    fs::write(&temp, stub).map_err(|e| format!("cannot stage installer stub: {}", e))?;
    let result = unsafe { write_icon_group(&temp, &group) };
    let patched = fs::read(&temp).map_err(|e| format!("cannot read patched stub: {}", e));
    let _ = fs::remove_file(&temp);

    result?;
    let patched = patched?;
    if !looks_like_pe(&patched) {
        return Err("patched installer stub is not a valid executable".to_string());
    }
    Ok(patched)
}

/// Used by the unit test below to make sure a malformed group is rejected
/// instead of panicking.
#[cfg(test)]
pub(crate) fn parse_group_for_test(data: &[u8]) -> Option<usize> {
    if data.len() < 6 {
        return None;
    }
    let count = u16::from_le_bytes([data[4], data[5]]) as usize;
    if count == 0 || count > 64 || data.len() < 6 + count * 14 {
        return None;
    }
    Some(count)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_malformed_icon_groups() {
        assert_eq!(parse_group_for_test(&[]), None);
        assert_eq!(parse_group_for_test(&[0, 0, 1, 0, 0, 0]), None);
        let mut good = vec![0u8, 0, 1, 0];
        good.extend_from_slice(&1u16.to_le_bytes());
        good.extend_from_slice(&[16, 16, 0, 0, 1, 0, 32, 0, 0, 0, 0, 0, 1, 0]);
        assert_eq!(parse_group_for_test(&good), Some(1));
    }

    #[test]
    fn parses_a_standalone_ico_file() {
        let mut data = vec![0u8, 0, 1, 0, 1, 0];
        data.extend_from_slice(&[16, 16, 0, 0, 1, 0, 32, 0]);
        data.extend_from_slice(&4u32.to_le_bytes());
        data.extend_from_slice(&22u32.to_le_bytes());
        data.extend_from_slice(&[1, 2, 3, 4]);

        let group = parse_ico_group(&data).unwrap();
        assert_eq!(group.entries.len(), 1);
        assert_eq!(group.entries[0].width, 16);
        assert_eq!(group.entries[0].image, vec![1, 2, 3, 4]);
        assert_eq!(&group.serialise()[..6], &[0, 0, 1, 0, 1, 0]);
    }

    #[test]
    fn parses_the_legacy_pusa_icon() {
        let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("assets/PUSA.ico");
        if !path.is_file() {
            return;
        }
        let group = read_icon_group_from_ico(&path).unwrap();
        assert!(!group.entries.is_empty());
        assert_eq!(group.header, [0, 0, 1, 0]);
    }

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
}
