//! Parser for PickMeApp `.tap` containers (legacy and current formats).

use std::collections::HashSet;
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};

use crate::core::{ensure_dir, Log};

const TAP_MARKER: &[u8] = b"F\0o\0l\0d\0e\0r\0\\\0";

fn u32_at(data: &[u8], pos: usize) -> Option<u32> {
    if pos + 4 > data.len() {
        return None;
    }
    Some(u32::from_le_bytes([
        data[pos],
        data[pos + 1],
        data[pos + 2],
        data[pos + 3],
    ]))
}

fn utf16le(data: &[u8]) -> String {
    let mut units = Vec::with_capacity(data.len() / 2);
    let mut i = 0;
    while i + 1 < data.len() {
        units.push(u16::from_le_bytes([data[i], data[i + 1]]));
        i += 2;
    }
    String::from_utf16_lossy(&units)
}

/// Inflate a zlib stream that must consume exactly `size` input bytes.
fn inflate_exact(data: &[u8], pos: usize, size: usize) -> Option<Vec<u8>> {
    if size == 0 || size > 0x0100_0000 || pos + size > data.len() {
        return None;
    }
    if data[pos] != 0x78 || !matches!(data[pos + 1], 0xDA | 0x9C) {
        return None;
    }
    let mut decoder = flate2::read::ZlibDecoder::new(&data[pos..pos + size]);
    let mut out = Vec::new();
    if decoder.read_to_end(&mut out).is_err() {
        return None;
    }
    // A truncated or padded record must not be accepted.
    if decoder.total_in() != size as u64 {
        return None;
    }
    Some(out)
}

fn decompress_record_targets(rec: &[u8], z: usize) -> Vec<u8> {
    let mut out = Vec::new();
    let Some(mut blk) = u32_at(rec, z.saturating_sub(4)) else {
        return out;
    };
    let mut pos = z;
    loop {
        let blk_usize = blk as usize;
        if blk == 0 || blk_usize > 0x0100_0000 || pos + blk_usize > rec.len() {
            break;
        }
        let Some(mut part) = inflate_exact(rec, pos, blk_usize) else {
            break;
        };
        out.append(&mut part);
        pos += blk_usize;
        if pos + 4 > rec.len() {
            break;
        }
        let Some(next) = u32_at(rec, pos) else {
            break;
        };
        blk = next;
        pos += 4;
    }
    out
}

fn reverse_tap_old(data: &[u8], out_dir: &Path, log: &Log) -> usize {
    let mut starts: Vec<usize> = data
        .windows(TAP_MARKER.len())
        .enumerate()
        .filter(|(_, w)| *w == TAP_MARKER)
        .map(|(i, _)| i)
        .collect();
    starts.push(data.len());

    let mut files = 0usize;
    let mut dirs = 0usize;
    let mut skipped = 0usize;

    for pair in starts.windows(2) {
        let (base, end) = (pair[0], pair[1]);
        if end <= base {
            continue;
        }
        let rec = &data[base..end];

        let mut z = None;
        let limit = rec.len().saturating_sub(1).min(10000);
        for off in 40..limit {
            if rec[off] == 0x78 && matches!(rec[off + 1], 0xDA | 0x9C) {
                z = Some(off);
                break;
            }
        }
        let Some(z) = z else {
            dirs += 1;
            continue;
        };
        if z < 20 {
            dirs += 1;
            continue;
        }

        let name = utf16le(&rec[0..z - 20]).trim_end_matches('\0').to_string();
        if name
            .chars()
            .any(|c| matches!(c, '<' | '>' | ':' | '"' | '|' | '?' | '*'))
        {
            dirs += 1;
            continue;
        }

        // Drop the literal "Folder" prefix once, then split on backslashes.
        let stripped = name.replacen("Folder", "", 1);
        let parts: Vec<&str> = stripped
            .split('\\')
            .filter(|p| !p.is_empty() && *p != "." && *p != "..")
            .collect();
        if parts.is_empty() {
            skipped += 1;
            continue;
        }

        let content = decompress_record_targets(rec, z);
        let mut rel = PathBuf::new();
        for p in parts {
            rel.push(p);
        }
        let out_dir_abs = ensure_dir(out_dir);
        let fp = out_dir_abs.join(&rel);
        if !fp.starts_with(&out_dir_abs) {
            skipped += 1;
            continue;
        }
        if let Some(parent) = fp.parent() {
            let _ = fs::create_dir_all(parent);
        }
        match fs::write(&fp, &content) {
            Ok(()) => files += 1,
            Err(_) => skipped += 1,
        }
    }

    log(&format!(
        "Tap extracted: {} files, {} folders, {} skipped",
        files, dirs, skipped
    ));
    files
}

fn name_at(data: &[u8], name_end: usize) -> Option<String> {
    if name_end < 12 {
        return None;
    }
    let upper = name_end.saturating_sub(8).min(700);
    let mut k = 4usize;
    while k < upper {
        let start = name_end.checked_sub(4 + k)?;
        if u32_at(data, start)? as usize == k {
            let name = utf16le(&data[start + 4..name_end]);
            if !name.is_empty()
                && name.len() * 2 == k
                && !name.chars().any(|c| (c as u32) < 0x20 || c == '\u{FFFD}')
            {
                return Some(name);
            }
        }
        k += 2;
    }
    None
}

fn decode_new_tap(data: &[u8]) -> Vec<(String, Vec<u8>)> {
    let n = data.len();
    let mut out: Vec<(String, Vec<u8>)> = Vec::new();
    let mut seen: HashSet<String> = HashSet::new();

    let mut z = 0usize;
    while z + 1 < n {
        if data[z] != 0x78 || !matches!(data[z + 1], 0x9C | 0xDA) {
            z += 1;
            continue;
        }
        if z < 24 {
            z += 1;
            continue;
        }
        if u32_at(data, z - 12).map(|v| v as usize) != Some(0x20) {
            z += 1;
            continue;
        }
        let Some(csize) = u32_at(data, z - 4).map(|v| v as usize) else {
            z += 1;
            continue;
        };
        if csize == 0 || csize > 0x0100_0000 || z + csize > n {
            z += 1;
            continue;
        }
        let name = name_at(data, z - 20);
        let Some(name) = name else {
            z += 1;
            continue;
        };
        if seen.contains(&name) {
            z += 1;
            continue;
        }
        let Some(first) = inflate_exact(data, z, csize) else {
            z += 1;
            continue;
        };
        let mut chunks = vec![first];
        let mut pos = z + csize;
        while pos + 8 <= n {
            let Some(blk) = u32_at(data, pos).map(|v| v as usize) else {
                break;
            };
            let Some(dec) = inflate_exact(data, pos + 4, blk) else {
                break;
            };
            chunks.push(dec);
            pos += 4 + blk;
        }
        seen.insert(name.clone());
        out.push((name, chunks.concat()));
        z += 1;
    }
    out
}

fn reverse_tap_new(data: &[u8], out_dir: &Path, log: &Log) -> usize {
    let records = decode_new_tap(data);
    let out_dir_abs = ensure_dir(out_dir);
    let mut files = 0usize;
    let mut skipped = 0usize;
    let mut wrote: u64 = 0;

    for (name, content) in records {
        let rel = if let Some(r) = name.strip_prefix("Data0\\TARGETDIR\\") {
            r
        } else if let Some(r) = name.strip_prefix("Data0\\") {
            r
        } else {
            skipped += 1;
            continue;
        };
        if rel.is_empty()
            || rel
                .chars()
                .any(|c| matches!(c, '<' | '>' | ':' | '"' | '|' | '?' | '*'))
        {
            skipped += 1;
            continue;
        }
        let mut rel_path = PathBuf::new();
        let mut bad = false;
        for part in rel.split('\\') {
            if part.is_empty() || part == "." {
                continue;
            }
            if part == ".." {
                bad = true;
                break;
            }
            rel_path.push(part);
        }
        if bad || rel_path.as_os_str().is_empty() {
            skipped += 1;
            continue;
        }
        let fp = out_dir_abs.join(&rel_path);
        if !fp.starts_with(&out_dir_abs) {
            skipped += 1;
            continue;
        }
        if let Some(parent) = fp.parent() {
            let _ = fs::create_dir_all(parent);
        }
        match fs::write(&fp, &content) {
            Ok(()) => {
                files += 1;
                wrote += content.len() as u64;
            }
            Err(_) => skipped += 1,
        }
    }

    log(&format!(
        "Tap extracted: {} files, {} skipped (internal/foreign), {:.1} MB",
        files,
        skipped,
        wrote as f64 / 1_048_576.0
    ));
    files
}

/// Parse a `.tap` container and recover all files. Returns the file count.
pub fn reverse_tap(tap_path: &Path, out_dir: &Path, log: &Log) -> Result<usize, String> {
    let _ = fs::remove_dir_all(out_dir);
    ensure_dir(out_dir);
    let data =
        fs::read(tap_path).map_err(|e| format!("Cannot read {}: {}", tap_path.display(), e))?;

    if data.windows(TAP_MARKER.len()).any(|w| w == TAP_MARKER) {
        let files = reverse_tap_old(&data, out_dir, log);
        if files > 0 {
            return Ok(files);
        }
        log("Legacy parser extracted nothing - falling back to new-format parser");
    } else {
        log("No legacy Folder-marker - using new-format .tap parser");
    }
    Ok(reverse_tap_new(&data, out_dir, log))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn utf16_decodes() {
        assert_eq!(utf16le(b"A\0B\0"), "AB");
    }

    #[test]
    fn zlib_requires_exact_size() {
        let data = flate2::read::ZlibEncoder::new(&b"hello"[..], flate2::Compression::default());
        let mut comp = Vec::new();
        let mut enc = data;
        enc.read_to_end(&mut comp).unwrap();
        assert_eq!(inflate_exact(&comp, 0, comp.len()), Some(b"hello".to_vec()));
        assert_eq!(inflate_exact(&comp, 0, comp.len() - 1), None);
    }
}
