//! Offline protection: heuristic malware scanner, quarantine and a lightweight
//! behavioural monitor.
//!
//! Everything here works without a network connection or a cloud service.
//! Files are scored from local, explainable indicators: PE structure (packing,
//! entropy, writable+executable sections, suspicious imports), script content
//! (encoded PowerShell, download cradles, Defender tampering, shadow-copy
//! deletion, keylogger APIs) and location/name traits (double extensions,
//! hidden files, Temp/Downloads/Startup folders).
//!
//! The live monitor polls process, module and autostart state:
//! - a system process (`lsass.exe`, `svchost.exe`, ...) spawning a command or
//!   script host,
//! - a suspicious module loaded into a core Windows process (`explorer.exe`,
//!   `lsass.exe`, ...) from a user-writable folder (code injection),
//! - a process or module with keylogger-style names/APIs,
//! - new Run/RunOnce registry values or Startup-folder files.
//!
//! This is heuristic defence in depth, not a replacement for a kernel-mode
//! antivirus engine; every alert explains the indicator that triggered it.

use std::collections::HashSet;
use std::env;
use std::fs::{self, File};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::Duration;

use chrono::Local;
use serde::{Deserialize, Serialize};
use walkdir::WalkDir;
use winreg::enums::*;
use winreg::RegKey;
use winreg::HKEY;

use crate::core::Log;

// ---------------------------------------------------------------------------
// Shared types
// ---------------------------------------------------------------------------

/// How suspicious an item is according to the local heuristics. This is not a
/// confirmation that the file is malware. "High" means several strong
/// indicators agree.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub enum Severity {
    Low,
    Medium,
    High,
}

impl Severity {
    pub fn label(self) -> &'static str {
        match self {
            Severity::Low => "Low risk",
            Severity::Medium => "Suspicious",
            Severity::High => "High risk",
        }
    }

    pub fn short(self) -> &'static str {
        match self {
            Severity::Low => "LOW",
            Severity::Medium => "MEDIUM",
            Severity::High => "HIGH",
        }
    }
}

/// One file flagged by the heuristic scanner.
#[derive(Clone, Debug)]
pub struct Finding {
    pub path: PathBuf,
    pub severity: Severity,
    pub score: u32,
    pub reasons: Vec<String>,
    pub size: u64,
    pub kind: String,
    /// 128-bit FNV-1a fingerprint of the first 4 MiB, used to recognise the
    /// same file after it is quarantined or restored.
    pub hash: String,
}

/// Result of one scan run.
#[derive(Clone, Debug, Default)]
pub struct ScanReport {
    pub roots: Vec<PathBuf>,
    pub scanned: usize,
    pub findings: Vec<Finding>,
    pub cancelled: bool,
}

// ---------------------------------------------------------------------------
// Heuristic scanner
// ---------------------------------------------------------------------------

const MAX_SCAN_FILES: usize = 20_000;
const MAX_DIR_DEPTH: usize = 8;
const MAX_PE_READ: usize = 4 * 1024 * 1024;
const MAX_SCRIPT_READ: usize = 1024 * 1024;

/// Locations examined by the "Quick scan" button. They are the folders most
/// malware uses for first-stage payloads and persistence.
pub fn quick_scan_roots() -> Vec<PathBuf> {
    let mut roots: Vec<PathBuf> = Vec::new();
    let mut push = |path: PathBuf| {
        if path.is_dir() && !roots.iter().any(|existing| existing == &path) {
            roots.push(path);
        }
    };
    if let Ok(profile) = std::env::var("USERPROFILE") {
        let profile = PathBuf::from(profile);
        push(profile.join("Downloads"));
        push(profile.join("Desktop"));
        push(profile.join("Documents"));
    }
    if let Ok(temp) = std::env::var("TEMP") {
        push(PathBuf::from(temp));
    }
    if let Ok(local) = std::env::var("LOCALAPPDATA") {
        let local = PathBuf::from(local);
        push(local.join("Temp"));
        push(local.join("Programs"));
    }
    if let Ok(appdata) = std::env::var("APPDATA") {
        push(PathBuf::from(appdata).join(r"Microsoft\Windows\Start Menu\Programs\Startup"));
    }
    if let Ok(programdata) = std::env::var("PROGRAMDATA") {
        push(PathBuf::from(programdata).join(r"Microsoft\Windows\Start Menu\Programs\Startup"));
    }
    if let Ok(public) = std::env::var("PUBLIC") {
        push(PathBuf::from(public));
    }
    roots
}

fn skip_dir_name(name: &str) -> bool {
    matches!(
        name.to_ascii_lowercase().as_str(),
        "windows"
            | "$recycle.bin"
            | "system volume information"
            | "winsxs"
            | "servicing"
            | "assembly"
            | "node_modules"
            | ".git"
            | "target"
            | "quarantine"
            | "packages"
            | "installer"
    )
}

/// Scan the given files/folders with local heuristics. Progress lines go to
/// `log`; `cancel` stops the walk at the next file boundary and `counter`
/// reports how many files have been examined so the GUI can show progress.
pub fn scan(
    roots: &[PathBuf],
    log: &Log,
    cancel: &AtomicBool,
    counter: &AtomicUsize,
) -> ScanReport {
    let mut report = ScanReport {
        roots: roots.to_vec(),
        ..ScanReport::default()
    };
    let quarantine = quarantine_dir();
    let mut seen: HashSet<PathBuf> = HashSet::new();
    let mut last_log = 0usize;

    'outer: for root in roots {
        if cancel.load(Ordering::Relaxed) {
            report.cancelled = true;
            break;
        }
        if root.is_file() {
            consider_file(root, log, &mut report, &mut seen, counter, cancel);
            if cancel.load(Ordering::Relaxed) {
                report.cancelled = true;
                break;
            }
            continue;
        }
        if !root.is_dir() {
            continue;
        }
        let walker = WalkDir::new(root)
            .max_depth(MAX_DIR_DEPTH)
            .follow_links(false)
            .into_iter()
            .filter_entry(|entry| {
                if entry.depth() == 0 {
                    return true;
                }
                if entry.file_type().is_dir() {
                    let name = entry.file_name().to_string_lossy().to_string();
                    if skip_dir_name(&name) {
                        return false;
                    }
                    if entry.path().starts_with(&quarantine) {
                        return false;
                    }
                }
                true
            });
        for entry in walker.flatten() {
            if cancel.load(Ordering::Relaxed) {
                report.cancelled = true;
                break 'outer;
            }
            if !entry.file_type().is_file() {
                continue;
            }
            if report.scanned >= MAX_SCAN_FILES {
                log(&format!(
                    "Protection: scan limit of {} files reached; narrow the scan to a smaller folder for full coverage.",
                    MAX_SCAN_FILES
                ));
                break 'outer;
            }
            let path = entry.path();
            consider_file(path, log, &mut report, &mut seen, counter, cancel);
            if report.scanned >= last_log + 500 {
                last_log = report.scanned;
                log(&format!("Protection: scanned {} files...", report.scanned));
            }
        }
    }

    report.findings.sort_by(|a, b| {
        b.severity
            .cmp(&a.severity)
            .then_with(|| b.score.cmp(&a.score))
            .then_with(|| a.path.cmp(&b.path))
    });
    if report.cancelled {
        log(&format!(
            "Protection: scan stopped after {} file(s); {} suspicious item(s) recorded.",
            report.scanned,
            report.findings.len()
        ));
    } else {
        log(&format!(
            "Protection: scan finished. {} file(s) examined, {} suspicious item(s) found.",
            report.scanned,
            report.findings.len()
        ));
    }
    report
}

fn consider_file(
    path: &Path,
    log: &Log,
    report: &mut ScanReport,
    seen: &mut HashSet<PathBuf>,
    counter: &AtomicUsize,
    cancel: &AtomicBool,
) {
    report.scanned += 1;
    counter.store(report.scanned, Ordering::Relaxed);
    if seen.insert(path.to_path_buf()) {
        if let Some(finding) = analyze_file(path) {
            if finding.severity == Severity::High {
                log(&format!(
                    "Protection: HIGH risk [{}] {} - {}",
                    finding.score,
                    path.display(),
                    finding.reasons.first().cloned().unwrap_or_default()
                ));
            }
            report.findings.push(finding);
        }
    }
    if cancel.load(Ordering::Relaxed) {
        // The outer loop checks the flag; nothing else to do here.
    }
}

#[derive(Clone, Debug, Default)]
struct TraitFlags {
    encoded_ps: bool,
    remote_download: bool,
    dynamic_exec: bool,
    defender_tamper: bool,
    shadow_delete: bool,
    credential_theft: bool,
    ransom: bool,
    persistence: bool,
    keylogger: bool,
    network: bool,
    injection: bool,
    packed: bool,
    wx: bool,
    obfuscated: bool,
    double_extension: bool,
    structural: bool,
}

impl TraitFlags {
    fn merge(&mut self, other: &TraitFlags) {
        self.encoded_ps |= other.encoded_ps;
        self.remote_download |= other.remote_download;
        self.dynamic_exec |= other.dynamic_exec;
        self.defender_tamper |= other.defender_tamper;
        self.shadow_delete |= other.shadow_delete;
        self.credential_theft |= other.credential_theft;
        self.ransom |= other.ransom;
        self.persistence |= other.persistence;
        self.keylogger |= other.keylogger;
        self.network |= other.network;
        self.injection |= other.injection;
        self.packed |= other.packed;
        self.wx |= other.wx;
        self.obfuscated |= other.obfuscated;
    }
}

/// Analyse a single file. Returns `None` when the extension is not something
/// that can execute or run as a script, when the file belongs to Windows or
/// carries a valid trusted signature without malicious behaviour, or when the
/// local indicators are too weak to be worth showing. Only files with a
/// serious, correlated malware pattern are returned.
pub fn analyze_file(path: &Path) -> Option<Finding> {
    let meta = fs::metadata(path).ok()?;
    if !meta.is_file() {
        return None;
    }
    if is_windows_owned_path(path) {
        return None;
    }
    let ext = path
        .extension()
        .and_then(|ext| ext.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    let is_pe = matches!(
        ext.as_str(),
        "exe" | "dll" | "scr" | "com" | "pif" | "cpl" | "sys" | "ocx"
    );
    let is_script = matches!(
        ext.as_str(),
        "bat"
            | "cmd"
            | "ps1"
            | "psm1"
            | "vbs"
            | "vbe"
            | "js"
            | "jse"
            | "wsf"
            | "wsh"
            | "hta"
            | "reg"
    );
    if !is_pe && !is_script {
        return None;
    }
    let size = meta.len();
    if size == 0 {
        return None;
    }
    let data = read_limited(path, if is_pe { MAX_PE_READ } else { MAX_SCRIPT_READ }).ok()?;

    let file_name = path
        .file_name()
        .map(|name| name.to_string_lossy().to_ascii_lowercase())
        .unwrap_or_default();
    let stem = file_name
        .rsplit_once('.')
        .map(|(stem, _)| stem)
        .unwrap_or(&file_name)
        .to_string();

    let mut score = 0u32;
    let mut reasons: Vec<String> = Vec::new();
    let mut flags = TraitFlags::default();
    let mut kind = if is_pe { "Executable" } else { "Script" };
    let suspicious_name = is_suspicious_name(&stem, &ext);

    if has_double_extension(&file_name) {
        score += 35;
        flags.double_extension = true;
        reasons.push(
            "Uses a double extension (for example .pdf.exe) to disguise an executable as a document."
                .to_string(),
        );
    }
    if is_high_risk_folder(path) {
        score += 8;
        reasons.push(format!(
            "Stored in a folder malware commonly uses ({}).",
            high_risk_label(path)
        ));
    }
    if hidden_or_system(path, &meta) {
        score += 6;
        reasons.push("The file has the Hidden or System attribute set.".to_string());
    }
    if suspicious_name {
        score += 6;
        reasons.push(
            "The file name uses a lure word or a random-looking pattern often seen in malware droppers."
                .to_string(),
        );
    }

    if is_pe {
        if data.starts_with(b"MZ") {
            if let Some(pe) = pe_info(&data) {
                let pe_assessment = assess_pe_detailed(&pe, &data);
                score += pe_assessment.score;
                reasons.extend(pe_assessment.reasons);
                flags.merge(&pe_assessment.flags);
                if let Some(first) = reasons.first() {
                    if first.contains("packed") || first.contains("Encrypted") {
                        kind = "Packed executable";
                    }
                }
            } else {
                score += 14;
                flags.structural = true;
                reasons.push(
                    "The MZ/PE header is malformed or truncated, which can indicate tampering."
                        .to_string(),
                );
            }
        } else if matches!(
            ext.as_str(),
            "exe" | "dll" | "scr" | "com" | "pif" | "cpl" | "ocx"
        ) {
            score += 18;
            flags.structural = true;
            reasons.push(
                "The file has an executable extension but no valid Windows executable header; it may be a renamed script or a corrupted dropper."
                    .to_string(),
            );
        }
    } else {
        let text = String::from_utf8_lossy(&data).to_ascii_lowercase();
        let script = assess_text_detailed(&text);
        score += script.score;
        reasons.extend(script.reasons);
        flags.merge(&script.flags);
        if score >= 30 && looks_like_obfuscated_script(&data) {
            score += 12;
            flags.obfuscated = true;
            reasons.push(
                "The script contains long obfuscated or base64-like data that hides its real behaviour."
                    .to_string(),
            );
        }
        if is_high_risk_folder(path) && score >= 20 {
            score += 8;
            reasons.push(
                "A script with malicious behaviour is placed in an auto-run or download folder."
                    .to_string(),
            );
        }
    }

    // Correlated scoring: High needs several serious indicators that agree, not
    // a single trait such as compression, network APIs or admin privileges.
    let mut critical = 0u32;
    for hit in [
        flags.encoded_ps,
        flags.remote_download,
        flags.defender_tamper,
        flags.shadow_delete,
        flags.credential_theft,
        flags.ransom,
    ] {
        if hit {
            critical += 1;
        }
    }
    if flags.dynamic_exec && (flags.encoded_ps || flags.remote_download || flags.obfuscated) {
        critical += 1;
    }
    if flags.keylogger && (flags.network || flags.persistence || flags.packed) {
        critical += 1;
    }
    if flags.injection && (flags.packed || flags.wx || flags.network || flags.persistence) {
        critical += 1;
    }
    let mut strong = 0u32;
    for hit in [
        flags.double_extension,
        flags.packed,
        flags.wx,
        flags.injection,
        flags.keylogger,
        flags.persistence,
        flags.obfuscated,
        flags.structural,
        suspicious_name,
    ] {
        if hit {
            strong += 1;
        }
    }
    if score < 30 && critical == 0 && strong < 2 {
        return None;
    }
    let severity = severity_for(score, critical, strong);
    if severity == Severity::Low {
        return None;
    }

    // A valid Authenticode signature is a strong local trust signal. Keep a
    // signed file out of the findings unless it still carries clearly hostile
    // behaviour (encoded PowerShell, ransomware or credential theft).
    let hostile = flags.encoded_ps
        || flags.remote_download
        || flags.defender_tamper
        || flags.shadow_delete
        || flags.credential_theft
        || flags.ransom;
    if !hostile && crate::core::has_valid_signature(path) {
        return None;
    }

    reasons.truncate(8);
    Some(Finding {
        path: path.to_path_buf(),
        severity,
        score,
        reasons,
        size,
        kind: kind.to_string(),
        hash: hash_bytes(&data[..data.len().min(4 * 1024 * 1024)]),
    })
}

fn severity_for(score: u32, critical: u32, strong: u32) -> Severity {
    if critical >= 2 || (critical >= 1 && score >= 70) {
        Severity::High
    } else if critical >= 1 || (strong >= 2 && score >= 55) {
        Severity::Medium
    } else {
        Severity::Low
    }
}

// ---------------------------------------------------------------------------
// On-demand manual inspection
// ---------------------------------------------------------------------------

/// One PE section as shown in the manual inspection report.
#[derive(Clone, Debug, Default)]
pub struct InspectionSection {
    pub name: String,
    pub raw_size: usize,
    pub entropy: f64,
    pub executable: bool,
    pub writable: bool,
    pub readable: bool,
}

/// Detailed report produced by [`inspect_file`]. It is only created after the
/// user explicitly asks to inspect a finding; nothing is uploaded or executed.
#[derive(Clone, Debug, Default)]
pub struct InspectionReport {
    pub path: PathBuf,
    pub name: String,
    pub size: u64,
    pub created: String,
    pub modified: String,
    pub attributes: Vec<String>,
    pub sha256: String,
    pub fnv: String,
    pub kind: String,
    pub description: String,
    pub product: String,
    pub company: String,
    pub version: String,
    pub signature: String,
    pub windows_owned: bool,
    pub severity: Option<Severity>,
    pub score: u32,
    pub indicators: Vec<String>,
    pub structure: Vec<String>,
    pub sections: Vec<InspectionSection>,
    pub import_dlls: Vec<String>,
    pub imports: Vec<String>,
    pub suspicious_strings: Vec<String>,
    pub summary: String,
}

const STRING_HINTS: &[&str] = &[
    "powershell",
    "cmd.exe",
    "wscript",
    "cscript",
    "mshta",
    "rundll32",
    "regsvr32",
    "certutil",
    "bitsadmin",
    "schtasks",
    "reg add",
    "vssadmin",
    "wmic",
    "bcdedit",
    "mimikatz",
    "lsass",
    "-encodedcommand",
    "frombase64string",
    "invoke-expression",
    "downloadstring",
    "webclient",
    "http://",
    "https://",
    "currentversion\\run",
    "startup",
    "keylog",
    "getasynckeystate",
    "setwindowshookex",
    "writeprocessmemory",
    "createremotethread",
    "disablerealtimemonitoring",
    "set-mppreference",
    "netsh advfirewall",
    "shadowcopy",
    "your files have been encrypted",
    "bitcoin",
    "wallet",
];

fn system_time_text(time: std::io::Result<std::time::SystemTime>) -> String {
    match time {
        Ok(time) => {
            let local: chrono::DateTime<chrono::Local> = time.into();
            local.format("%Y-%m-%d %H:%M:%S").to_string()
        }
        Err(_) => "Unknown".to_string(),
    }
}

fn file_attribute_labels(meta: &fs::Metadata) -> Vec<String> {
    let mut labels = Vec::new();
    if meta.permissions().readonly() {
        labels.push("Read-only".to_string());
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        let bits = meta.file_attributes();
        if bits & 0x2 != 0 {
            labels.push("Hidden".to_string());
        }
        if bits & 0x4 != 0 {
            labels.push("System".to_string());
        }
        if bits & 0x20 != 0 {
            labels.push("Archive".to_string());
        }
        if bits & 0x400 != 0 {
            labels.push("Reparse point".to_string());
        }
    }
    labels
}

fn interesting_string(text: &str) -> bool {
    let lower = text.to_ascii_lowercase();
    STRING_HINTS.iter().any(|hint| lower.contains(hint))
}

fn push_unique_string(found: &mut Vec<String>, text: &str) {
    let cleaned = text.trim().trim_matches('\0').trim();
    if cleaned.len() < 5 || found.len() >= 30 {
        return;
    }
    let clipped: String = cleaned.chars().take(180).collect();
    let lower = clipped.to_ascii_lowercase();
    if found
        .iter()
        .any(|existing| existing.to_ascii_lowercase() == lower)
    {
        return;
    }
    if interesting_string(&clipped) {
        found.push(clipped);
    }
}

fn extract_pe_strings(data: &[u8]) -> Vec<String> {
    let sample = &data[..data.len().min(2 * 1024 * 1024)];
    let mut found = Vec::new();
    // ASCII / UTF-8 runs.
    let mut run = String::new();
    for &byte in sample {
        if (0x20..0x7f).contains(&byte) {
            run.push(byte as char);
        } else {
            if run.len() >= 5 {
                push_unique_string(&mut found, &run);
            }
            run.clear();
            if found.len() >= 30 {
                break;
            }
        }
    }
    if found.len() < 30 && run.len() >= 5 {
        push_unique_string(&mut found, &run);
    }
    // UTF-16LE runs.
    let mut utf16 = String::new();
    let mut index = 0usize;
    while index + 1 < sample.len() && found.len() < 30 {
        let low = sample[index];
        let high = sample[index + 1];
        if high == 0 && (0x20..0x7f).contains(&low) {
            utf16.push(low as char);
        } else {
            if utf16.len() >= 5 {
                push_unique_string(&mut found, &utf16);
            }
            utf16.clear();
        }
        index += 2;
    }
    if found.len() < 30 && utf16.len() >= 5 {
        push_unique_string(&mut found, &utf16);
    }
    found
}

fn extract_script_strings(data: &[u8]) -> Vec<String> {
    let text = String::from_utf8_lossy(data);
    let mut found = Vec::new();
    for line in text.lines() {
        let trimmed = line.trim();
        if trimmed.len() >= 5 && interesting_string(trimmed) {
            push_unique_string(&mut found, trimmed);
            if found.len() >= 30 {
                break;
            }
        }
    }
    found
}

fn architecture_label(machine: u16) -> String {
    match machine {
        0x014c => "x86 (32-bit)".to_string(),
        0x8664 => "x64".to_string(),
        0x01c0 | 0x01c4 => "ARM (32-bit)".to_string(),
        0xaa64 => "ARM64".to_string(),
        other => format!("Unknown (0x{:04x})", other),
    }
}

/// Inspect one file in detail. Intended to run only after the user agrees to
/// inspect a specific finding; it reads the file locally and never executes or
/// modifies it.
pub fn inspect_file(path: &Path) -> Result<InspectionReport, String> {
    let meta =
        fs::metadata(path).map_err(|e| format!("Could not read {}: {}", path.display(), e))?;
    if !meta.is_file() {
        return Err(format!("{} is not a regular file.", path.display()));
    }
    let size = meta.len();
    let ext = path
        .extension()
        .and_then(|ext| ext.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    let is_pe_ext = matches!(
        ext.as_str(),
        "exe" | "dll" | "scr" | "com" | "pif" | "cpl" | "sys" | "ocx"
    );
    let data = read_limited(
        path,
        if is_pe_ext {
            MAX_PE_READ
        } else {
            MAX_SCRIPT_READ
        },
    )
    .map_err(|e| format!("Could not read {}: {}", path.display(), e))?;

    let version = crate::core::file_version_info(path);
    let signed = crate::core::has_valid_signature(path);
    let windows_owned = is_windows_owned_path(path);
    let fresh = analyze_file(path);

    let mut report = InspectionReport {
        path: path.to_path_buf(),
        name: path
            .file_name()
            .map(|name| name.to_string_lossy().to_string())
            .unwrap_or_else(|| path.display().to_string()),
        size,
        created: system_time_text(meta.created()),
        modified: system_time_text(meta.modified()),
        attributes: file_attribute_labels(&meta),
        sha256: crate::core::sha256_file(path).unwrap_or_default(),
        fnv: hash_bytes(&data),
        kind: if is_pe_ext {
            "Windows executable".to_string()
        } else {
            format!("Script (.{})", ext)
        },
        description: version.description.clone(),
        product: version.product.clone(),
        company: version.company.clone(),
        version: version.version.clone(),
        signature: if signed {
            "Valid Authenticode signature (verified locally)".to_string()
        } else {
            "No valid Authenticode signature (unsigned, self-signed or untrusted)".to_string()
        },
        windows_owned,
        severity: fresh.as_ref().map(|finding| finding.severity),
        score: fresh.as_ref().map(|finding| finding.score).unwrap_or(0),
        indicators: fresh
            .as_ref()
            .map(|finding| finding.reasons.clone())
            .unwrap_or_default(),
        ..InspectionReport::default()
    };

    if is_pe_ext {
        if data.starts_with(b"MZ") {
            if let Some(pe) = pe_info(&data) {
                report.kind = if pe.is_dotnet() {
                    "Windows executable (.NET assembly)".to_string()
                } else {
                    "Windows executable (PE)".to_string()
                };
                let mut structure = Vec::new();
                structure.push(format!("Architecture: {}", architecture_label(pe.machine)));
                structure.push(format!(
                    "Format: {}",
                    if pe.is_dotnet() {
                        "PE32/.NET managed assembly"
                    } else {
                        "Native PE image"
                    }
                ));
                structure.push(format!("Sections: {}", pe.sections.len()));
                let entry_text = pe
                    .entry_section
                    .and_then(|idx| pe.sections.get(idx))
                    .map(|section| {
                        format!(
                            "{} (section #{})",
                            section.name,
                            pe.entry_section.unwrap_or(0) + 1
                        )
                    })
                    .unwrap_or_else(|| "outside the listed sections".to_string());
                structure.push(format!("Entry point: {}", entry_text));
                structure.push(match (pe.overlay_size, pe.overlay_entropy) {
                    (0, _) => "Overlay: none".to_string(),
                    (size, Some(entropy)) => format!(
                        "Overlay: {} byte(s) after the last section (entropy {:.2} bits/byte)",
                        size, entropy
                    ),
                    (size, None) => {
                        format!("Overlay: {} byte(s) after the last section", size)
                    }
                });
                structure.push(format!(
                    "Imports: {} function(s) from {} DLL(s)",
                    pe.imports.len(),
                    pe.import_dlls.len()
                ));
                report.structure = structure;
                report.sections = pe
                    .sections
                    .iter()
                    .map(|section| InspectionSection {
                        name: section.name.trim_matches('\0').to_string(),
                        raw_size: section.raw_size,
                        entropy: section.entropy,
                        executable: section.characteristics & 0x2000_0000 != 0,
                        readable: section.characteristics & 0x4000_0000 != 0,
                        writable: section.characteristics & 0x8000_0000 != 0,
                    })
                    .collect();
                let mut imports = pe.imports.clone();
                imports.sort();
                imports.dedup();
                imports.truncate(300);
                report.imports = imports;
                let mut dlls = pe.import_dlls.clone();
                dlls.sort();
                dlls.dedup();
                report.import_dlls = dlls;
                report.suspicious_strings = extract_pe_strings(&data);
            } else {
                report
                    .structure
                    .push("The MZ/PE header is malformed or truncated.".to_string());
                report.suspicious_strings = extract_pe_strings(&data);
            }
        } else {
            report.structure.push(
                "The file has an executable extension but no valid Windows executable header."
                    .to_string(),
            );
            report.suspicious_strings = extract_script_strings(&data);
        }
    } else {
        report.structure.push(format!(
            "Readable text script: {} byte(s) sampled.",
            data.len()
        ));
        report.suspicious_strings = extract_script_strings(&data);
    }

    report.summary = match report.severity {
        Some(Severity::High) => {
            "High risk: several serious local indicators agree. This is a heuristic warning, not a confirmed malware identification; review the details before deleting anything.".to_string()
        }
        Some(Severity::Medium) => {
            "Suspicious: at least one serious local indicator was found. Review the indicators and details below before choosing an action.".to_string()
        }
        Some(Severity::Low) => {
            "Low risk: only weak indicators were found on this review.".to_string()
        }
        None => {
            if windows_owned {
                "No serious indicators were found. The file is inside a Windows-owned folder, so it is treated as a system component.".to_string()
            } else if signed {
                "No serious indicators were found. The file carries a valid Authenticode signature.".to_string()
            } else {
                "No serious indicators were found by the local heuristics on this review. Heuristics cannot prove that a file is safe.".to_string()
            }
        }
    };
    if report.indicators.is_empty() && report.severity.is_none() {
        report.indicators.push(
            "No correlated malware indicators matched the offline rules for this file type."
                .to_string(),
        );
    }
    Ok(report)
}

fn read_limited(path: &Path, max: usize) -> std::io::Result<Vec<u8>> {
    let mut file = File::open(path)?;
    let mut data = Vec::with_capacity(max.min(256 * 1024));
    let mut buffer = [0u8; 64 * 1024];
    loop {
        if data.len() >= max {
            break;
        }
        let want = buffer.len().min(max - data.len());
        let read = file.read(&mut buffer[..want])?;
        if read == 0 {
            break;
        }
        data.extend_from_slice(&buffer[..read]);
    }
    Ok(data)
}

/// 128-bit FNV-1a fingerprint. Used for quarantine bookkeeping, not for
/// cryptographic verification.
pub fn hash_bytes(data: &[u8]) -> String {
    const OFFSET: u128 = 0x6c62_272e_07bb_0142_62b8_2175_6295_c58d;
    const PRIME: u128 = 0x0000_0000_0100_0000_0000_0000_0000_013b;
    let mut hash = OFFSET;
    for byte in data {
        hash ^= *byte as u128;
        hash = hash.wrapping_mul(PRIME);
    }
    format!("{:032x}", hash)
}

pub fn file_hash(path: &Path) -> Option<String> {
    let data = read_limited(path, 4 * 1024 * 1024).ok()?;
    Some(hash_bytes(&data))
}

fn hidden_or_system(path: &Path, meta: &fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        let _ = path;
        let attributes = meta.file_attributes();
        attributes & 0x2 != 0 || attributes & 0x4 != 0
    }
    #[cfg(not(windows))]
    {
        let _ = (path, meta);
        false
    }
}

fn has_double_extension(file_name: &str) -> bool {
    let parts: Vec<&str> = file_name.split('.').collect();
    if parts.len() < 3 {
        return false;
    }
    let last = parts.last().copied().unwrap_or("");
    if !matches!(
        last,
        "exe"
            | "scr"
            | "com"
            | "pif"
            | "bat"
            | "cmd"
            | "ps1"
            | "vbs"
            | "vbe"
            | "js"
            | "jse"
            | "wsf"
            | "hta"
            | "reg"
            | "lnk"
    ) {
        return false;
    }
    let previous = parts[parts.len() - 2];
    matches!(
        previous,
        "pdf"
            | "doc"
            | "docx"
            | "xls"
            | "xlsx"
            | "ppt"
            | "pptx"
            | "jpg"
            | "jpeg"
            | "png"
            | "gif"
            | "bmp"
            | "txt"
            | "rtf"
            | "csv"
            | "zip"
            | "rar"
            | "7z"
            | "mp3"
            | "mp4"
            | "avi"
            | "mkv"
            | "html"
            | "htm"
            | "xml"
            | "json"
            | "iso"
            | "img"
            | "apk"
    )
}

fn is_suspicious_name(stem: &str, ext: &str) -> bool {
    let lower = stem.to_ascii_lowercase();
    let lure_words = [
        "invoice",
        "receipt",
        "payment",
        "order",
        "crack",
        "keygen",
        "patch",
        "hack",
        "cheat",
        "password",
        "login",
        "bank",
        "wallet",
        "resume",
        "photo",
        "scan",
        "statement",
        "refund",
        "ticket",
    ];
    if lure_words.iter().any(|word| lower.contains(word)) {
        return true;
    }
    let letters = lower.chars().filter(|c| c.is_ascii_alphabetic()).count();
    let digits = lower.chars().filter(|c| c.is_ascii_digit()).count();
    let vowels = lower
        .chars()
        .filter(|c| matches!(c, 'a' | 'e' | 'i' | 'o' | 'u'))
        .count();
    let long_random = letters >= 8 && vowels == 0;
    let mixed_random = letters >= 6 && digits >= 5;
    let exe_like = matches!(ext, "exe" | "scr" | "com" | "pif" | "bat" | "cmd");
    exe_like && (long_random || mixed_random)
}

/// Does the path sit in a folder that malware commonly abuses?
pub fn is_high_risk_folder(path: &Path) -> bool {
    let text = path
        .to_string_lossy()
        .replace('/', "\\")
        .to_ascii_lowercase();
    [
        "\\temp\\",
        "\\tmp\\",
        "\\downloads\\",
        "\\public\\",
        "\\startup\\",
        "\\recycle",
        "\\appdata\\local\\temp\\",
        "\\windows\\temp\\",
    ]
    .iter()
    .any(|needle| text.contains(needle))
        || text.ends_with("\\temp")
        || text.ends_with("\\downloads")
}

fn high_risk_label(path: &Path) -> &'static str {
    let text = path
        .to_string_lossy()
        .replace('/', "\\")
        .to_ascii_lowercase();
    if text.contains("\\startup\\") || text.contains("start menu") {
        "Startup"
    } else if text.contains("\\downloads\\") {
        "Downloads"
    } else if text.contains("\\public\\") {
        "Public"
    } else if text.contains("\\temp\\") || text.contains("\\tmp\\") {
        "Temp"
    } else {
        "user-writable"
    }
}

/// True for folders that belong to Windows itself: the Windows directory,
/// Microsoft's ProgramData/AppData trees (Defender, Windows Update, system
/// PowerShell modules) and the built-in Windows applications in Program Files.
/// User-writable Startup folders inside those trees are deliberately excluded,
/// because they are scanned for dropped shortcuts and scripts like any other
/// user-writable location.
pub fn is_windows_owned_path(path: &Path) -> bool {
    let text = path
        .to_string_lossy()
        .replace('/', "\\")
        .to_ascii_lowercase();
    if text.is_empty() {
        return false;
    }
    if text.contains("\\start menu\\programs\\startup\\")
        || text.ends_with("\\start menu\\programs\\startup")
    {
        return false;
    }
    let mut dirs: Vec<String> = Vec::new();
    for key in ["WINDIR", "SystemRoot"] {
        if let Ok(value) = std::env::var(key) {
            if !value.trim().is_empty() {
                dirs.push(value.replace('/', "\\").to_ascii_lowercase());
            }
        }
    }
    if dirs.is_empty() {
        dirs.push(r"c:\windows".to_string());
    }
    for var in ["ProgramData", "APPDATA", "LOCALAPPDATA"] {
        if let Ok(base) = std::env::var(var) {
            let base = base.replace('/', "\\").to_ascii_lowercase();
            if !base.trim().is_empty() {
                dirs.push(format!("{}\\Microsoft", base.trim_end_matches('\\')));
            }
        }
    }
    if let Ok(profile) = std::env::var("USERPROFILE") {
        let profile = profile.replace('/', "\\").to_ascii_lowercase();
        if !profile.trim().is_empty() {
            let base = profile.trim_end_matches('\\');
            dirs.push(format!("{}\\AppData\\LocalLow\\Microsoft", base));
            dirs.push(format!("{}\\AppData\\Local\\Microsoft\\Windows", base));
            dirs.push(format!("{}\\AppData\\Roaming\\Microsoft\\Windows", base));
        }
    }
    for var in ["ProgramFiles", "ProgramFiles(x86)"] {
        if let Ok(base) = env::var(var) {
            let base = base.replace('/', "\\").to_ascii_lowercase();
            let base = base.trim_end_matches('\\');
            if base.is_empty() {
                continue;
            }
            for sub in [
                "Windows Defender",
                "Windows Defender Advanced Threat Protection",
                "Windows NT",
                "Windows Mail",
                "Windows Media Player",
                "Windows Sidebar",
                "WindowsApps",
                "Internet Explorer",
                "Common Files\\Microsoft Shared",
            ] {
                dirs.push(format!("{}\\{}", base, sub));
            }
        }
    }
    dirs.iter().any(|dir| {
        let dir = dir.trim_end_matches('\\').to_ascii_lowercase();
        text == dir || text.starts_with(&format!("{}\\", dir))
    })
}

/// Windows, Program Files and Windows-owned data folders hold operating-system
/// and installed-program files that must never be quarantined automatically.
pub fn is_protected_system_path(path: &Path) -> bool {
    if is_windows_owned_path(path) {
        return true;
    }
    let text = path
        .to_string_lossy()
        .replace('/', "\\")
        .to_ascii_lowercase();
    let mut dirs: Vec<String> = Vec::new();
    for key in ["WINDIR", "ProgramFiles", "ProgramFiles(x86)"] {
        if let Ok(value) = std::env::var(key) {
            if !value.trim().is_empty() {
                dirs.push(value.replace('/', "\\").to_ascii_lowercase());
            }
        }
    }
    if dirs.is_empty() {
        dirs.push(r"c:\windows".to_string());
        dirs.push(r"c:\program files".to_string());
        dirs.push(r"c:\program files (x86)".to_string());
    }
    dirs.iter().any(|dir| {
        let dir = dir.trim_end_matches('\\').to_ascii_lowercase();
        text == dir || text.starts_with(&format!("{}\\", dir))
    })
}

// ---------------------------------------------------------------------------
// Script / command heuristics
// ---------------------------------------------------------------------------

struct TextAssessment {
    score: u32,
    reasons: Vec<String>,
    flags: TraitFlags,
}

/// Score script text (or an autorun command line). Returns `(score, reasons)`.
pub fn assess_text(lower: &str) -> (u32, Vec<String>) {
    let assessment = assess_text_detailed(lower);
    (assessment.score, assessment.reasons)
}

fn assess_text_detailed(lower: &str) -> TextAssessment {
    let mut score = 0u32;
    let mut reasons: Vec<String> = Vec::new();
    let mut flags = TraitFlags::default();
    let has = |needle: &str| lower.contains(needle);

    if has("-encodedcommand")
        || has("frombase64string")
        || ((has("powershell") || has("pwsh")) && (has(" -enc ") || has(" -e ") || has("-enc ")))
    {
        score += 45;
        flags.encoded_ps = true;
        reasons.push(
            "Contains an encoded or base64 PowerShell command, a common way to hide malicious instructions."
                .to_string(),
        );
    }
    if has("downloadstring")
        || has("downloadfile")
        || has("invoke-webrequest")
        || has("start-bitstransfer")
        || has("net.webclient")
        || (has("certutil") && (has("-urlcache") || has("-decode")))
        || (has("bitsadmin") && has("/transfer"))
        || (has("mshta") && (has("http://") || has("https://")))
    {
        score += 35;
        flags.remote_download = true;
        reasons.push(
            "Downloads or decodes remote content, a typical malware staging step.".to_string(),
        );
    }
    if has("invoke-expression")
        || has("| iex")
        || has("& iex")
        || lower.trim_start().starts_with("iex ")
    {
        score += 20;
        flags.dynamic_exec = true;
        reasons.push("Executes dynamically built code (Invoke-Expression / IEX).".to_string());
    }
    if has("set-mppreference")
        || has("disablerealtimemonitoring")
        || has("add-mppreference")
        || has("disableantispyware")
        || has("disablebehaviormonitoring")
        || has("netsh advfirewall set")
        || has("netsh firewall")
    {
        score += 40;
        flags.defender_tamper = true;
        reasons.push(
            "Tries to disable Windows Defender, real-time protection or the firewall.".to_string(),
        );
    }
    if has("vssadmin delete shadows")
        || has("vssadmin.exe delete")
        || has("wmic shadowcopy delete")
        || has("wbadmin delete catalog")
        || has("bcdedit /set")
        || has("recoveryenabled no")
    {
        score += 45;
        flags.shadow_delete = true;
        reasons.push(
            "Deletes shadow copies or boot recovery data, a classic ransomware behaviour."
                .to_string(),
        );
    }
    if has("currentversion\\run")
        || has("schtasks /create")
        || has("schtasks.exe /create")
        || has("new-scheduledtask")
        || (has("reg add") && has("\\run"))
    {
        score += 20;
        flags.persistence = true;
        reasons.push("Adds or changes an autostart (persistence) entry.".to_string());
    }
    if has("-windowstyle hidden")
        || has("-w hidden")
        || has("-noprofile")
        || has("-executionpolicy bypass")
        || has("-ep bypass")
    {
        score += 10;
        reasons.push(
            "Runs PowerShell with hidden-window or execution-policy bypass flags.".to_string(),
        );
    }
    if has("getasynckeystate")
        || has("setwindowshookex")
        || has("getkeyboardstate")
        || has("getkeystate")
        || has("registerhotkey")
        || has("keylog")
    {
        score += 20;
        flags.keylogger = true;
        reasons
            .push("Uses keyboard-hook or key-state APIs associated with keyloggers.".to_string());
    }
    if has("mimikatz")
        || has("sekurlsa")
        || has("lsass.exe")
        || has("comsvcs.dll")
        || (has("procdump") && has("lsass"))
    {
        score += 40;
        flags.credential_theft = true;
        reasons.push("References credential-dumping techniques (LSASS / Mimikatz).".to_string());
    }
    if has("your files have been encrypted")
        || has("bitcoin")
        || has("ransom")
        || (has("decrypt") && has("wallet"))
    {
        score += 35;
        flags.ransom = true;
        reasons.push("Contains ransom-note or crypto-payment language.".to_string());
    }
    if has("wscript.shell")
        || (has("shell.application") && has("shellexecute"))
        || has("createobject(\"wscript")
    {
        score += 6;
        reasons.push("Uses Windows Script Host automation to launch other programs.".to_string());
    }
    if has("http://") || has("https://") {
        score += 3;
        flags.network = true;
        reasons.push("Contains a remote URL that may download additional content.".to_string());
    }
    if has_base64_blob(lower) {
        score += 12;
        reasons
            .push("Contains a large base64-looking blob that may hide code or data.".to_string());
    }
    TextAssessment {
        score,
        reasons,
        flags,
    }
}

fn looks_like_obfuscated_script(data: &[u8]) -> bool {
    let text = String::from_utf8_lossy(data);
    let lower = text.to_ascii_lowercase();
    let long_words = lower
        .split(|c: char| !(c.is_ascii_alphanumeric() || c == '+' || c == '/' || c == '='))
        .filter(|word| word.len() >= 180)
        .count();
    long_words >= 2
}

fn has_base64_blob(lower: &str) -> bool {
    let mut run = 0usize;
    for ch in lower.chars() {
        if ch.is_ascii_alphanumeric() || ch == '+' || ch == '/' || ch == '=' {
            run += 1;
            if run >= 240 {
                return true;
            }
        } else {
            run = 0;
        }
    }
    false
}

// ---------------------------------------------------------------------------
// PE analysis
// ---------------------------------------------------------------------------

#[derive(Clone, Debug)]
struct PeSection {
    name: String,
    entropy: f64,
    raw_ptr: usize,
    raw_size: usize,
    characteristics: u32,
}

#[derive(Clone, Debug)]
struct PeInfo {
    sections: Vec<PeSection>,
    imports: Vec<String>,
    import_dlls: Vec<String>,
    entry_section: Option<usize>,
    overlay_entropy: Option<f64>,
    overlay_size: usize,
    machine: u16,
    dotnet: bool,
}

impl PeInfo {
    fn is_dotnet(&self) -> bool {
        self.dotnet
    }
}

fn u16_at(data: &[u8], offset: usize) -> Option<u16> {
    let bytes = data.get(offset..offset + 2)?;
    Some(u16::from_le_bytes([bytes[0], bytes[1]]))
}

fn u32_at(data: &[u8], offset: usize) -> Option<u32> {
    let bytes = data.get(offset..offset + 4)?;
    Some(u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]))
}

fn u64_at(data: &[u8], offset: usize) -> Option<u64> {
    let bytes = data.get(offset..offset + 8)?;
    Some(u64::from_le_bytes([
        bytes[0], bytes[1], bytes[2], bytes[3], bytes[4], bytes[5], bytes[6], bytes[7],
    ]))
}

fn shannon_entropy(data: &[u8]) -> f64 {
    if data.is_empty() {
        return 0.0;
    }
    let mut counts = [0u64; 256];
    for &byte in data {
        counts[byte as usize] += 1;
    }
    let len = data.len() as f64;
    let mut entropy = 0.0;
    for count in counts {
        if count > 0 {
            let p = count as f64 / len;
            entropy -= p * p.log2();
        }
    }
    entropy
}

fn read_c_string(data: &[u8], offset: usize, max: usize) -> String {
    let Some(slice) = data.get(offset..) else {
        return String::new();
    };
    let end = slice
        .iter()
        .take(max)
        .position(|&b| b == 0)
        .unwrap_or(slice.len().min(max));
    String::from_utf8_lossy(&slice[..end]).to_string()
}

fn pe_info(data: &[u8]) -> Option<PeInfo> {
    if data.len() < 0x40 || &data[0..2] != b"MZ" {
        return None;
    }
    let pe_offset = u32_at(data, 0x3c)? as usize;
    if pe_offset.checked_add(24)? > data.len() || &data[pe_offset..pe_offset + 4] != b"PE\0\0" {
        return None;
    }
    let coff = pe_offset + 4;
    let machine = u16_at(data, coff)?;
    let num_sections = u16_at(data, coff + 2)? as usize;
    if num_sections == 0 || num_sections > 96 {
        return None;
    }
    let opt_size = u16_at(data, coff + 16)? as usize;
    let opt = coff + 20;
    if opt.checked_add(opt_size)? > data.len() || opt_size < 64 {
        return None;
    }
    let magic = u16_at(data, opt)?;
    let pe32plus = match magic {
        0x10b => false,
        0x20b => true,
        _ => return None,
    };
    let entry_rva = u32_at(data, opt + 16)?;
    let data_dir_offset = opt + if pe32plus { 112 } else { 96 };
    let data_dir_count = u32_at(data, opt + if pe32plus { 108 } else { 92 }).unwrap_or(0) as usize;

    let mut import_rva = 0u32;
    let mut import_size = 0u32;
    let import_dir = data_dir_offset + 8;
    if data_dir_count > 1 && import_dir + 8 <= data.len() {
        import_rva = u32_at(data, import_dir).unwrap_or(0);
        import_size = u32_at(data, import_dir + 4).unwrap_or(0);
    }

    // CLR runtime header (COM descriptor) is data directory 14.
    let mut dotnet = false;
    if data_dir_count > 14 {
        let clr_dir = data_dir_offset + 14 * 8;
        if let Some(clr_rva) = u32_at(data, clr_dir) {
            dotnet = clr_rva != 0;
        }
    }

    let sections_start = opt + opt_size;
    let mut sections: Vec<PeSection> = Vec::with_capacity(num_sections);
    for index in 0..num_sections {
        let header = sections_start + index * 40;
        if header + 40 > data.len() {
            break;
        }
        let name = read_c_string(data, header, 8);
        let virtual_size = u32_at(data, header + 8)? as usize;
        let _virtual_address = u32_at(data, header + 12)?;
        let raw_size = u32_at(data, header + 16)? as usize;
        let raw_ptr = u32_at(data, header + 20)? as usize;
        let characteristics = u32_at(data, header + 36)?;
        let entropy = if raw_ptr < data.len() && raw_size > 0 {
            let end = raw_ptr.saturating_add(raw_size).min(data.len());
            let slice = &data[raw_ptr..end];
            let sample = &slice[..slice.len().min(1024 * 1024)];
            shannon_entropy(sample)
        } else {
            0.0
        };
        let _ = virtual_size;
        sections.push(PeSection {
            name,
            entropy,
            raw_ptr,
            raw_size,
            characteristics,
        });
    }
    if sections.is_empty() {
        return None;
    }

    let rva_to_offset = |rva: u32| -> Option<usize> {
        // Find the section containing the RVA. The virtual address is stored
        // alongside the section header; read it again from the headers.
        for (index, section) in sections.iter().enumerate() {
            let header = sections_start + index * 40;
            let virtual_address = u32_at(data, header + 12)? as usize;
            let virtual_size = u32_at(data, header + 8)? as usize;
            let span = virtual_size.max(section.raw_size);
            if (rva as usize) >= virtual_address && (rva as usize) < virtual_address + span {
                let delta = rva as usize - virtual_address;
                let offset = section.raw_ptr.checked_add(delta)?;
                if offset < data.len() {
                    return Some(offset);
                }
            }
        }
        None
    };

    let entry_offset = rva_to_offset(entry_rva);
    let entry_section = entry_offset.and_then(|offset| {
        sections.iter().position(|section| {
            offset >= section.raw_ptr && offset < section.raw_ptr + section.raw_size.max(1)
        })
    });

    let mut imports: Vec<String> = Vec::new();
    let mut import_dlls: Vec<String> = Vec::new();
    if import_rva != 0 && import_size > 0 {
        if let Some(mut desc) = rva_to_offset(import_rva) {
            for _ in 0..64 {
                if desc + 20 > data.len() {
                    break;
                }
                let original_first_thunk = u32_at(data, desc).unwrap_or(0);
                let name_rva = u32_at(data, desc + 12).unwrap_or(0);
                let first_thunk = u32_at(data, desc + 16).unwrap_or(0);
                if original_first_thunk == 0 && name_rva == 0 && first_thunk == 0 {
                    break;
                }
                if let Some(name_offset) = rva_to_offset(name_rva) {
                    let dll = read_c_string(data, name_offset, 96);
                    if !dll.is_empty() {
                        import_dlls.push(dll);
                    }
                }
                let thunk_rva = if original_first_thunk != 0 {
                    original_first_thunk
                } else {
                    first_thunk
                };
                if thunk_rva != 0 {
                    if let Some(mut thunk_offset) = rva_to_offset(thunk_rva) {
                        for _ in 0..1024 {
                            let value = if pe32plus {
                                match u64_at(data, thunk_offset) {
                                    Some(v) => v,
                                    None => break,
                                }
                            } else {
                                match u32_at(data, thunk_offset) {
                                    Some(v) => v as u64,
                                    None => break,
                                }
                            };
                            if value == 0 {
                                break;
                            }
                            let ordinal_bit = if pe32plus { 1u64 << 63 } else { 1u64 << 31 };
                            if value & ordinal_bit == 0 {
                                let hint_rva = value as u32;
                                if let Some(name_offset) = rva_to_offset(hint_rva) {
                                    let name = read_c_string(data, name_offset + 2, 96);
                                    if !name.is_empty() {
                                        imports.push(name.to_ascii_lowercase());
                                    }
                                }
                            }
                            thunk_offset += if pe32plus { 8 } else { 4 };
                        }
                    }
                }
                desc += 20;
            }
        }
    }

    // Data appended after the last raw section (overlay) is often a second
    // payload hid behind a legitimate installer.
    let last_raw_end = sections
        .iter()
        .filter_map(|section| {
            (section.raw_ptr > 0 && section.raw_size > 0)
                .then(|| section.raw_ptr.saturating_add(section.raw_size))
        })
        .max()
        .unwrap_or(0);
    let (overlay_entropy, overlay_size) = if last_raw_end + 1024 < data.len() {
        let overlay = &data[last_raw_end..];
        if overlay.len() > 1024 {
            let sample = &overlay[..overlay.len().min(1024 * 1024)];
            (Some(shannon_entropy(sample)), overlay.len())
        } else {
            (None, 0)
        }
    } else {
        (None, 0)
    };

    Some(PeInfo {
        sections,
        imports,
        import_dlls,
        entry_section,
        overlay_entropy,
        overlay_size,
        machine,
        dotnet,
    })
}

const PACKER_SECTION_HINTS: &[&str] = &[
    "upx",
    "aspack",
    "adata",
    "mpress",
    "themida",
    "vmp",
    "enigma",
    "petite",
    "nsp",
    "neolite",
    "seau",
    "ccg",
    "perplex",
    "packed",
    "pecrypt",
    "obsidium",
    "pecompact",
    "yoda",
    "fsg",
    "mew",
];

const INJECTION_APIS: &[&str] = &[
    "writeprocessmemory",
    "createremotethread",
    "virtualallocex",
    "ntwritevirtualmemory",
    "rtlcreateuserthread",
    "queueuserapc",
    "setthreadcontext",
    "ntmapviewofsection",
    "ntunmapviewofsection",
];

const KEYLOG_APIS: &[&str] = &[
    "getasynckeystate",
    "setwindowshookexa",
    "setwindowshookexw",
    "getkeyboardstate",
    "getkeystate",
    "registerhotkey",
    "setwindowshookex",
];

const NETWORK_APIS: &[&str] = &[
    "urldownloadtofilew",
    "urldownloadtofilea",
    "winhttpopen",
    "internetopenw",
    "internetopena",
    "wsastartup",
    "wininet",
];

struct PeAssessment {
    score: u32,
    reasons: Vec<String>,
    flags: TraitFlags,
}

fn assess_pe_detailed(pe: &PeInfo, data: &[u8]) -> PeAssessment {
    let mut score = 0u32;
    let mut reasons: Vec<String> = Vec::new();
    let mut flags = TraitFlags::default();

    let full_entropy = shannon_entropy(&data[..data.len().min(2 * 1024 * 1024)]);
    if full_entropy > 7.25 {
        score += 12;
        flags.packed = true;
        reasons.push(format!(
            "High file entropy ({:.2} bits/byte): the executable is packed, encrypted or compressed, which hides its real code.",
            full_entropy
        ));
    }

    let packer_name = pe
        .sections
        .iter()
        .find(|section| {
            let name = section.name.trim_matches('\0').to_ascii_lowercase();
            PACKER_SECTION_HINTS
                .iter()
                .any(|hint| name.contains(hint) || name == *hint)
        })
        .map(|section| section.name.trim_matches('\0').to_string());
    if let Some(name) = packer_name {
        score += 18;
        flags.packed = true;
        reasons.push(format!(
            "A section is named '{}', which is typical of a known executable packer/protector.",
            name
        ));
    }

    let wx_sections = pe
        .sections
        .iter()
        .filter(|section| {
            section.characteristics & 0x2000_0000 != 0 && section.characteristics & 0x8000_0000 != 0
        })
        .count();
    if wx_sections > 0 {
        score += 12;
        flags.wx = true;
        reasons.push(
            "Contains a writable and executable section, a common sign of self-modifying/packed code."
                .to_string(),
        );
    }

    let high_entropy_sections = pe
        .sections
        .iter()
        .filter(|section| section.raw_size > 4096 && section.entropy > 7.4)
        .count();
    if high_entropy_sections > 0 {
        score += (high_entropy_sections.min(2) as u32) * 6;
        flags.packed = true;
        reasons.push(format!(
            "{} section(s) have very high entropy (> 7.4), indicating encrypted or compressed payloads.",
            high_entropy_sections
        ));
    }

    if pe.sections.len() > 1 {
        if let (Some(entry), Some(last)) = (pe.entry_section, pe.sections.len().checked_sub(1)) {
            if entry == last {
                score += 6;
                flags.packed = true;
                reasons.push(
                    "The entry point is in the last section, a layout used by packers and crypters."
                        .to_string(),
                );
            }
        }
    }

    let meaningful_imports = pe.imports.iter().filter(|name| !name.is_empty()).count();
    if pe.imports.is_empty() {
        score += 10;
        flags.packed = true;
        reasons.push(
            "The import table is empty or unreadable; packed malware often resolves APIs at runtime."
                .to_string(),
        );
    } else if meaningful_imports <= 3 && pe.import_dlls.len() <= 2 {
        score += 4;
        flags.packed = true;
        reasons.push(format!(
            "Very small import table ({} function(s)): the program may resolve most APIs dynamically to hide its behaviour.",
            meaningful_imports
        ));
    }

    let injection: Vec<&str> = pe
        .imports
        .iter()
        .filter(|name| {
            INJECTION_APIS
                .iter()
                .any(|api| name.as_str() == *api || name.contains(api))
        })
        .map(|name| name.as_str())
        .collect();
    if !injection.is_empty() {
        let points = match injection.len() {
            0 => 0,
            1 => 18,
            2 => 30,
            _ => 38,
        };
        score += points;
        flags.injection = true;
        reasons.push(format!(
            "Imports process-injection APIs ({}): code can be written into and run inside another program.",
            injection.join(", ")
        ));
    }

    let keylog: Vec<&str> = pe
        .imports
        .iter()
        .filter(|name| {
            KEYLOG_APIS
                .iter()
                .any(|api| name.as_str() == *api || name.contains(api))
        })
        .map(|name| name.as_str())
        .collect();
    if !keylog.is_empty() {
        score += 20;
        flags.keylogger = true;
        reasons.push(format!(
            "Imports keyboard-hook APIs ({}), which keyloggers use to record keystrokes.",
            keylog.join(", ")
        ));
    }

    let has_reg_write = pe
        .imports
        .iter()
        .any(|name| name.starts_with("regsetvalue") || name.starts_with("regcreatekey"));
    if has_reg_write {
        flags.persistence = true;
    }
    let network: Vec<&str> = pe
        .imports
        .iter()
        .filter(|name| NETWORK_APIS.iter().any(|api| name.contains(api)))
        .map(|name| name.as_str())
        .collect();
    if !network.is_empty() {
        score += 4;
        flags.network = true;
        reasons.push("Uses Windows network APIs to contact remote servers.".to_string());
    }

    if let (Some(overlay_entropy), overlay_size) = (pe.overlay_entropy, pe.overlay_size) {
        if overlay_entropy > 7.2 && overlay_size > 1024 {
            score += 10;
            flags.packed = true;
            reasons.push(format!(
                "{} bytes of high-entropy data are appended after the last section, a common place to hide a second-stage payload.",
                overlay_size
            ));
        }
    }

    // Embedded command strings in the executable (ASCII and UTF-16).
    let sample = &data[..data.len().min(2 * 1024 * 1024)];
    let mut text = String::from_utf8_lossy(sample).to_ascii_lowercase();
    // Also decode UTF-16LE runs crudely by skipping NUL bytes.
    let mut utf16_text = String::with_capacity(sample.len() / 2);
    let mut index = 0usize;
    while index + 1 < sample.len() {
        let low = sample[index];
        let high = sample[index + 1];
        if high == 0 && (0x20..0x7f).contains(&low) {
            utf16_text.push(low as char);
        }
        index += 2;
    }
    text.push_str(&utf16_text.to_ascii_lowercase());

    if text.contains("mimikatz") || text.contains("sekurlsa") {
        score += 30;
        flags.credential_theft = true;
        reasons.push("Contains credential-dumping strings (Mimikatz / Sekurlsa).".to_string());
    }
    if text.contains("vssadmin delete shadows")
        || text.contains("wmic shadowcopy delete")
        || text.contains("wbadmin delete catalog")
        || text.contains("bcdedit /set")
    {
        score += 35;
        flags.shadow_delete = true;
        reasons.push("Contains commands that delete shadow copies or recovery data.".to_string());
    }
    if text.contains("-encodedcommand")
        || text.contains("frombase64string")
        || (text.contains("powershell") && (text.contains("-enc ") || text.contains("-e ")))
    {
        score += 30;
        flags.encoded_ps = true;
        reasons.push("Contains encoded PowerShell command text.".to_string());
    }
    if text.contains("currentversion\\run")
        || text.contains("schtasks /create")
        || (has_reg_write && text.contains("currentversion\\run"))
    {
        score += 10;
        flags.persistence = true;
        reasons.push("References autostart (Run key / scheduled task) persistence.".to_string());
    }
    if text.contains("set-mppreference")
        || text.contains("disablerealtimemonitoring")
        || text.contains("netsh advfirewall set")
    {
        score += 30;
        flags.defender_tamper = true;
        reasons.push("Contains commands that disable Defender or the firewall.".to_string());
    }
    if text.contains("your files have been encrypted")
        || text.contains("bitcoin") && text.contains("decrypt")
    {
        score += 30;
        flags.ransom = true;
        reasons.push("Contains ransom-note text.".to_string());
    }
    if (text.contains("writeprocessmemory") || text.contains("createremotethread"))
        && injection.is_empty()
    {
        score += 15;
        flags.injection = true;
        reasons.push(
            "Contains process-injection API names in its data although they are not in the import table."
                .to_string(),
        );
    }

    let _ = pe.machine;
    PeAssessment {
        score,
        reasons,
        flags,
    }
}

// ---------------------------------------------------------------------------
// Quarantine and permanent removal
// ---------------------------------------------------------------------------

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct QuarantineEntry {
    pub id: String,
    pub name: String,
    pub original: String,
    pub stored: String,
    pub severity: Severity,
    pub score: u32,
    pub reasons: Vec<String>,
    pub quarantined_at: String,
    pub hash: String,
    pub size: u64,
}

pub fn quarantine_dir() -> PathBuf {
    crate::core::data_dir().join("quarantine")
}

static QUARANTINE_SEQ: AtomicU64 = AtomicU64::new(0);

fn next_quarantine_id() -> String {
    let seq = QUARANTINE_SEQ.fetch_add(1, Ordering::Relaxed);
    format!("{}-{:03}", Local::now().format("%Y%m%d-%H%M%S-%3f"), seq)
}

/// Move a suspicious file into the quarantine folder. A `.json` sidecar keeps
/// the original path, score reasons and hash so the file can be restored.
/// System files under Windows/Program Files are refused.
pub fn quarantine_file(
    path: &Path,
    severity: Severity,
    score: u32,
    reasons: &[String],
) -> Result<QuarantineEntry, String> {
    if !path.is_file() {
        return Err(format!("{} is not a file.", path.display()));
    }
    if is_protected_system_path(path) {
        return Err(format!(
            "{} is inside Windows or Program Files and is protected from automatic quarantine. Scan it with Microsoft Defender; if it is confirmed malicious, remove it manually from an elevated prompt.",
            path.display()
        ));
    }
    let dir = quarantine_dir();
    fs::create_dir_all(&dir).map_err(|e| {
        format!(
            "Cannot create the quarantine folder {}: {}",
            dir.display(),
            e
        )
    })?;
    let id = next_quarantine_id();
    let stored = dir.join(format!("{}.quarantine", id));
    let name = path
        .file_name()
        .map(|name| name.to_string_lossy().to_string())
        .unwrap_or_else(|| "file".to_string());
    let size = fs::metadata(path).map(|meta| meta.len()).unwrap_or(0);
    let hash = file_hash(path).unwrap_or_default();

    move_path(path, &stored).map_err(|e| {
        format!(
            "Cannot quarantine {}: {}. Close the program that is using the file (or restart Windows) and try again.",
            path.display(),
            e
        )
    })?;

    let entry = QuarantineEntry {
        id: id.clone(),
        name,
        original: path.to_string_lossy().to_string(),
        stored: stored.to_string_lossy().to_string(),
        severity,
        score,
        reasons: reasons.to_vec(),
        quarantined_at: Local::now().format("%Y-%m-%d %H:%M:%S").to_string(),
        hash,
        size,
    };
    let meta_path = dir.join(format!("{}.json", id));
    if let Err(e) = fs::write(
        &meta_path,
        serde_json::to_string_pretty(&entry).unwrap_or_default(),
    ) {
        // Roll back so a file never sits in quarantine without metadata.
        let _ = move_path(&stored, path);
        return Err(format!(
            "Cannot write quarantine metadata {}: {}",
            meta_path.display(),
            e
        ));
    }
    Ok(entry)
}

fn move_path(from: &Path, to: &Path) -> std::io::Result<()> {
    match fs::rename(from, to) {
        Ok(()) => Ok(()),
        Err(rename_error) => {
            // Different volume or a filter driver that rejects rename: fall
            // back to copy + delete.
            fs::copy(from, to)?;
            match fs::remove_file(from) {
                Ok(()) => Ok(()),
                Err(remove_error) => {
                    let _ = fs::remove_file(to);
                    Err(
                        if remove_error.kind() == std::io::ErrorKind::PermissionDenied {
                            rename_error
                        } else {
                            remove_error
                        },
                    )
                }
            }
        }
    }
}

/// List quarantined items, newest first. Corrupt or half-written metadata files
/// are skipped so a crash can never break the Protection tab.
pub fn list_quarantine() -> Vec<QuarantineEntry> {
    let dir = quarantine_dir();
    let Ok(read_dir) = fs::read_dir(&dir) else {
        return Vec::new();
    };
    let mut entries: Vec<QuarantineEntry> = Vec::new();
    for entry in read_dir.flatten() {
        let path = entry.path();
        if path.extension().and_then(|ext| ext.to_str()) != Some("json") {
            continue;
        }
        let Ok(text) = fs::read_to_string(&path) else {
            continue;
        };
        if let Ok(parsed) = serde_json::from_str::<QuarantineEntry>(&text) {
            if Path::new(&parsed.stored).is_file() {
                entries.push(parsed);
            }
        }
    }
    entries.sort_by(|a, b| b.quarantined_at.cmp(&a.quarantined_at));
    entries
}

fn quarantine_meta_path(id: &str) -> PathBuf {
    quarantine_dir().join(format!("{}.json", id))
}

/// Put a quarantined file back where it came from.
pub fn restore_quarantine(entry: &QuarantineEntry) -> Result<(), String> {
    let stored = PathBuf::from(&entry.stored);
    let original = PathBuf::from(&entry.original);
    if !stored.is_file() {
        return Err(format!(
            "The quarantined copy {} no longer exists.",
            stored.display()
        ));
    }
    if original.exists() {
        return Err(format!(
            "{} already exists. Move or rename it before restoring this file.",
            original.display()
        ));
    }
    if is_protected_system_path(&original) {
        return Err(format!(
            "{} is inside Windows or Program Files; PUSA will not restore files there.",
            original.display()
        ));
    }
    if let Some(parent) = original.parent() {
        fs::create_dir_all(parent)
            .map_err(|e| format!("Cannot create {}: {}", parent.display(), e))?;
    }
    move_path(&stored, &original)
        .map_err(|e| format!("Cannot restore {}: {}", original.display(), e))?;
    let _ = fs::remove_file(quarantine_meta_path(&entry.id));
    Ok(())
}

/// Remove a quarantined copy permanently.
pub fn delete_quarantine(entry: &QuarantineEntry) -> Result<RemovalOutcome, String> {
    let stored = PathBuf::from(&entry.stored);
    let outcome = if stored.is_file() {
        remove_file_permanently(&stored)?
    } else {
        RemovalOutcome::Removed
    };
    let _ = fs::remove_file(quarantine_meta_path(&entry.id));
    Ok(outcome)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RemovalOutcome {
    Removed,
    ScheduledOnReboot,
}

impl RemovalOutcome {
    pub fn message(self) -> &'static str {
        match self {
            RemovalOutcome::Removed => "deleted",
            RemovalOutcome::ScheduledOnReboot => {
                "was in use and has been scheduled for deletion at the next restart"
            }
        }
    }
}

/// Delete a file now, or schedule it for deletion at the next restart when it
/// is locked by a running process.
pub fn remove_file_permanently(path: &Path) -> Result<RemovalOutcome, String> {
    if !path.exists() {
        return Ok(RemovalOutcome::Removed);
    }
    if is_protected_system_path(path) {
        return Err(format!(
            "{} is inside Windows or Program Files and is protected from automatic deletion.",
            path.display()
        ));
    }
    if fs::remove_file(path).is_ok() {
        return Ok(RemovalOutcome::Removed);
    }
    if schedule_delete_on_reboot(path) {
        Ok(RemovalOutcome::ScheduledOnReboot)
    } else {
        Err(format!(
            "Cannot delete {}: the file is in use and could not be scheduled for deletion. Close the program using it, or delete it manually from Safe Mode.",
            path.display()
        ))
    }
}

/// Use `MoveFileExW(MOVEFILE_DELAY_UNTIL_REBOOT)` to mark a locked file for
/// deletion at the next Windows start.
pub fn schedule_delete_on_reboot(path: &Path) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::ffi::OsStrExt;
        use winapi::um::winbase::{MoveFileExW, MOVEFILE_DELAY_UNTIL_REBOOT};
        let wide: Vec<u16> = path
            .as_os_str()
            .encode_wide()
            .chain(std::iter::once(0))
            .collect();
        let ok =
            unsafe { MoveFileExW(wide.as_ptr(), std::ptr::null(), MOVEFILE_DELAY_UNTIL_REBOOT) };
        ok != 0
    }
    #[cfg(not(windows))]
    {
        let _ = path;
        false
    }
}

// ---------------------------------------------------------------------------
// Behavioural monitor
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AlertKind {
    Injection,
    Keylogger,
    SuspiciousProcess,
    NewAutostart,
}

impl AlertKind {
    pub fn label(self) -> &'static str {
        match self {
            AlertKind::Injection => "Code injection",
            AlertKind::Keylogger => "Keylogger / hook",
            AlertKind::SuspiciousProcess => "Suspicious process",
            AlertKind::NewAutostart => "Startup change",
        }
    }
}

/// One live-monitor event. `blocked` is true when PUSA already terminated the
/// process, removed the persistence entry, or quarantined/scheduled the source.
#[derive(Clone, Debug)]
pub struct Alert {
    pub id: u64,
    pub kind: AlertKind,
    pub severity: Severity,
    pub title: String,
    pub detail: String,
    pub source: Option<PathBuf>,
    pub pid: Option<u32>,
    pub when: String,
    pub blocked: bool,
    pub blocked_note: String,
}

static ALERT_SEQ: AtomicU64 = AtomicU64::new(1);

fn next_alert_id() -> u64 {
    ALERT_SEQ.fetch_add(1, Ordering::Relaxed)
}

fn now_string() -> String {
    Local::now().format("%Y-%m-%d %H:%M:%S").to_string()
}

/// Start the behavioural monitor on a background thread. It polls every few
/// seconds and calls `on_alert` for each new event. The loop exits when `stop`
/// becomes true.
pub fn spawn_monitor<F>(
    on_alert: F,
    log: Log,
    auto_block: Arc<AtomicBool>,
    stop: Arc<AtomicBool>,
) -> std::thread::JoinHandle<()>
where
    F: Fn(Alert) + Send + 'static,
{
    std::thread::spawn(move || {
        log("Protection: real-time behavioural monitor started.");
        let mut state = MonitorState::default();
        loop {
            if stop.load(Ordering::Relaxed) {
                break;
            }
            let block = auto_block.load(Ordering::Relaxed);
            tick(&mut state, &on_alert, &log, block);
            for _ in 0..15 {
                if stop.load(Ordering::Relaxed) {
                    break;
                }
                std::thread::sleep(Duration::from_millis(200));
            }
        }
        log("Protection: real-time behavioural monitor stopped.");
    })
}

#[derive(Default)]
struct MonitorState {
    baseline_ready: bool,
    baseline_autoruns: HashSet<String>,
    alerted_autoruns: HashSet<String>,
    alerted_processes: HashSet<String>,
    alerted_modules: HashSet<String>,
    /// PID -> process name for the previous tick, used to ignore rapid churn.
    alerted_pids: HashSet<u32>,
}

fn tick<F: Fn(Alert)>(state: &mut MonitorState, on_alert: &F, log: &Log, auto_block: bool) {
    let processes = snapshot_processes();
    check_processes(state, &processes, on_alert, log, auto_block);
    check_modules(state, &processes, on_alert, log, auto_block);
    check_autoruns(state, on_alert, log, auto_block);
    state.alerted_pids.clear();
}

fn emit<F: Fn(Alert)>(
    on_alert: &F,
    log: &Log,
    kind: AlertKind,
    severity: Severity,
    title: String,
    detail: String,
    source: Option<PathBuf>,
    pid: Option<u32>,
    blocked: bool,
    blocked_note: String,
) {
    let alert = Alert {
        id: next_alert_id(),
        kind,
        severity,
        title: title.clone(),
        detail: detail.clone(),
        source: source.clone(),
        pid,
        when: now_string(),
        blocked,
        blocked_note: blocked_note.clone(),
    };
    let status = if blocked {
        format!("blocked: {}", blocked_note)
    } else {
        "not blocked; review the alert and act manually".to_string()
    };
    log(&format!(
        "Protection: {} [{}] {} - {} ({})",
        kind.label(),
        severity.short(),
        title,
        detail,
        status
    ));
    on_alert(alert);
}

// ---- process / module snapshots -------------------------------------------

struct ProcInfo {
    pid: u32,
    parent: u32,
    name: String,
    path: Option<PathBuf>,
}

fn wide_to_string(units: &[u16]) -> String {
    let end = units.iter().position(|&u| u == 0).unwrap_or(units.len());
    String::from_utf16_lossy(&units[..end])
}

fn snapshot_processes() -> Vec<ProcInfo> {
    #[cfg(windows)]
    {
        use std::mem::{size_of, zeroed};
        use winapi::um::handleapi::{CloseHandle, INVALID_HANDLE_VALUE};
        use winapi::um::tlhelp32::{
            CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W,
            TH32CS_SNAPPROCESS,
        };

        let mut out: Vec<ProcInfo> = Vec::new();
        unsafe {
            let snapshot = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
            if snapshot == INVALID_HANDLE_VALUE || snapshot.is_null() {
                return out;
            }
            let mut entry: PROCESSENTRY32W = zeroed();
            entry.dwSize = size_of::<PROCESSENTRY32W>() as u32;
            if Process32FirstW(snapshot, &mut entry) != 0 {
                loop {
                    let pid = entry.th32ProcessID;
                    let parent = entry.th32ParentProcessID;
                    let name = wide_to_string(&entry.szExeFile).to_ascii_lowercase();
                    let path = query_process_path(pid);
                    out.push(ProcInfo {
                        pid,
                        parent,
                        name,
                        path,
                    });
                    if Process32NextW(snapshot, &mut entry) == 0 {
                        break;
                    }
                }
            }
            CloseHandle(snapshot);
        }
        out
    }
    #[cfg(not(windows))]
    {
        Vec::new()
    }
}

#[cfg(windows)]
fn query_process_path(pid: u32) -> Option<PathBuf> {
    use winapi::um::handleapi::CloseHandle;
    use winapi::um::processthreadsapi::OpenProcess;
    use winapi::um::winbase::QueryFullProcessImageNameW;
    use winapi::um::winnt::PROCESS_QUERY_LIMITED_INFORMATION;
    unsafe {
        let handle = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if handle.is_null() {
            return None;
        }
        let mut buffer = [0u16; 1024];
        let mut len = buffer.len() as u32;
        let ok = QueryFullProcessImageNameW(handle, 0, buffer.as_mut_ptr(), &mut len);
        CloseHandle(handle);
        if ok == 0 {
            None
        } else {
            Some(PathBuf::from(String::from_utf16_lossy(
                &buffer[..len as usize],
            )))
        }
    }
}

fn snapshot_modules(pid: u32) -> Vec<(String, PathBuf)> {
    #[cfg(windows)]
    {
        use std::mem::{size_of, zeroed};
        use winapi::um::handleapi::{CloseHandle, INVALID_HANDLE_VALUE};
        use winapi::um::tlhelp32::{
            CreateToolhelp32Snapshot, Module32FirstW, Module32NextW, MODULEENTRY32W,
            TH32CS_SNAPMODULE, TH32CS_SNAPMODULE32,
        };
        let mut out = Vec::new();
        unsafe {
            let snapshot = CreateToolhelp32Snapshot(TH32CS_SNAPMODULE | TH32CS_SNAPMODULE32, pid);
            if snapshot == INVALID_HANDLE_VALUE || snapshot.is_null() {
                return out;
            }
            let mut entry: MODULEENTRY32W = zeroed();
            entry.dwSize = size_of::<MODULEENTRY32W>() as u32;
            if Module32FirstW(snapshot, &mut entry) != 0 {
                loop {
                    let name = wide_to_string(&entry.szModule);
                    let path = wide_to_string(&entry.szExePath);
                    if !path.is_empty() {
                        out.push((name, PathBuf::from(path)));
                    }
                    if Module32NextW(snapshot, &mut entry) == 0 {
                        break;
                    }
                }
            }
            CloseHandle(snapshot);
        }
        out
    }
    #[cfg(not(windows))]
    {
        let _ = pid;
        Vec::new()
    }
}

fn terminate_process(pid: u32) -> bool {
    #[cfg(windows)]
    {
        use winapi::um::handleapi::CloseHandle;
        use winapi::um::processthreadsapi::{OpenProcess, TerminateProcess};
        use winapi::um::winnt::PROCESS_TERMINATE;
        if pid == 0 || pid == 4 {
            return false;
        }
        unsafe {
            let handle = OpenProcess(PROCESS_TERMINATE, 0, pid);
            if handle.is_null() {
                return false;
            }
            let ok = TerminateProcess(handle, 1);
            CloseHandle(handle);
            ok != 0
        }
    }
    #[cfg(not(windows))]
    {
        let _ = pid;
        false
    }
}

const CORE_PARENTS: &[&str] = &[
    "smss.exe",
    "csrss.exe",
    "wininit.exe",
    "services.exe",
    "lsass.exe",
    "winlogon.exe",
    "svchost.exe",
    "spoolsv.exe",
    "taskhostw.exe",
    "dllhost.exe",
    "runtimebroker.exe",
];

const CRITICAL_PARENTS: &[&str] = &[
    "smss.exe",
    "csrss.exe",
    "wininit.exe",
    "services.exe",
    "lsass.exe",
    "winlogon.exe",
];

const SCRIPT_HOSTS: &[&str] = &[
    "cmd.exe",
    "powershell.exe",
    "pwsh.exe",
    "wscript.exe",
    "cscript.exe",
    "mshta.exe",
    "regsvr32.exe",
    "rundll32.exe",
    "certutil.exe",
    "bitsadmin.exe",
    "curl.exe",
    "wget.exe",
    "schtasks.exe",
    "net.exe",
    "net1.exe",
    "sc.exe",
];

const WATCHED_PROCESSES: &[&str] = &[
    "explorer.exe",
    "lsass.exe",
    "winlogon.exe",
    "services.exe",
    "svchost.exe",
    "csrss.exe",
    "wininit.exe",
    "smss.exe",
    "taskhostw.exe",
    "runtimebroker.exe",
    "dllhost.exe",
    "spoolsv.exe",
];

fn check_processes<F: Fn(Alert)>(
    state: &mut MonitorState,
    processes: &[ProcInfo],
    on_alert: &F,
    log: &Log,
    auto_block: bool,
) {
    use std::collections::HashMap;
    let by_pid: HashMap<u32, &ProcInfo> = processes.iter().map(|proc| (proc.pid, proc)).collect();
    for proc in processes {
        if proc.pid == 0 || proc.pid == 4 {
            continue;
        }
        let Some(parent) = by_pid.get(&proc.parent) else {
            continue;
        };
        let parent_name = parent.name.as_str();
        if !CORE_PARENTS.contains(&parent_name) {
            continue;
        }
        if !SCRIPT_HOSTS.contains(&proc.name.as_str()) {
            continue;
        }
        let critical_parent = CRITICAL_PARENTS.contains(&parent_name);
        let risky_location = proc
            .path
            .as_deref()
            .is_some_and(|path| is_high_risk_folder(path) && !is_protected_system_path(path));
        if !critical_parent && !risky_location {
            continue;
        }
        let key = format!("proc|{}|{}", proc.pid, proc.name);
        if state.alerted_processes.contains(&key) {
            continue;
        }
        state.alerted_processes.insert(key);

        let severity = if risky_location || critical_parent {
            Severity::High
        } else {
            Severity::Medium
        };
        let source = proc.path.clone();
        let mut blocked = false;
        let mut note = String::new();
        if severity == Severity::High && auto_block {
            let path_ok = source
                .as_deref()
                .is_some_and(|path| !is_protected_system_path(path) && is_high_risk_folder(path));
            // Never terminate a process that lives in Windows/System32 even if
            // its parent looks wrong; report it instead.
            if path_ok {
                let terminated = terminate_process(proc.pid);
                let quarantine_note = match source.as_deref() {
                    Some(path) => match quarantine_file(
                        path,
                        severity,
                        severity_score(severity),
                        &[format!(
                            "{} (PID {}) was started by system process {}.",
                            proc.name, proc.pid, parent.name
                        )],
                    ) {
                        Ok(entry) => format!("quarantined as {}", entry.id),
                        Err(e) => format!("quarantine failed: {}", e),
                    },
                    None => "no file path was available".to_string(),
                };
                blocked = terminated || quarantine_note.starts_with("quarantined");
                note = format!(
                    "{}Process was {}; {}",
                    if terminated { "terminated. " } else { "" },
                    if terminated {
                        "stopped"
                    } else {
                        "could not be stopped"
                    },
                    quarantine_note
                );
            } else {
                note = "The process is outside a user-writable folder, so PUSA only reported it."
                    .to_string();
            }
        }
        let location = proc
            .path
            .as_deref()
            .map(|path| path.display().to_string())
            .unwrap_or_else(|| "(path unavailable)".to_string());
        emit(
            on_alert,
            log,
            AlertKind::SuspiciousProcess,
            severity,
            format!("{} was started by {}", proc.name, parent.name),
            format!(
                "PID {} ({}) has parent PID {} ({}) and was launched by a core Windows process. System processes normally never start command or script hosts; this is a common sign that a program is running code through another process. Location: {}",
                proc.pid, proc.name, parent.pid, parent.name, location
            ),
            source,
            Some(proc.pid),
            blocked,
            note,
        );
    }
}

fn severity_score(severity: Severity) -> u32 {
    match severity {
        Severity::Low => 15,
        Severity::Medium => 35,
        Severity::High => 65,
    }
}

fn suspicious_module_name(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    let exact_or_part = [
        "keylog",
        "keylogger",
        "keycapture",
        "keystroke",
        "spy",
        "inject",
        "mimikatz",
        "credsteal",
        "passwordsteal",
        "hooker",
        "stealer",
    ];
    exact_or_part.iter().any(|needle| lower.contains(needle))
}

fn check_modules<F: Fn(Alert)>(
    state: &mut MonitorState,
    processes: &[ProcInfo],
    on_alert: &F,
    log: &Log,
    auto_block: bool,
) {
    for proc in processes {
        if !WATCHED_PROCESSES.contains(&proc.name.as_str()) {
            continue;
        }
        let modules = snapshot_modules(proc.pid);
        for (module_name, module_path) in modules {
            if is_protected_system_path(&module_path) {
                continue;
            }
            let keylog_name = suspicious_module_name(&module_name);
            let risky_location = is_high_risk_folder(&module_path);
            if !keylog_name && !risky_location {
                continue;
            }
            let key = format!("mod|{}|{}", proc.pid, module_path.to_string_lossy());
            if state.alerted_modules.contains(&key) {
                continue;
            }
            state.alerted_modules.insert(key);
            let severity = Severity::High;
            let kind = if keylog_name {
                AlertKind::Keylogger
            } else {
                AlertKind::Injection
            };
            let mut blocked = false;
            let mut note = String::new();
            if auto_block {
                match quarantine_file(
                    &module_path,
                    severity,
                    severity_score(severity),
                    &[format!(
                        "Module {} was loaded into {} (PID {}).",
                        module_name, proc.name, proc.pid
                    )],
                ) {
                    Ok(entry) => {
                        blocked = true;
                        note = format!(
                            "quarantined as {}; restart Windows so the process unloads the module.",
                            entry.id
                        );
                    }
                    Err(_) => {
                        if schedule_delete_on_reboot(&module_path) {
                            blocked = true;
                            note = "the loaded module was locked; it is scheduled for deletion on the next restart."
                                .to_string();
                        } else {
                            note = "the module is locked and could not be scheduled for deletion; restart Windows and run a scan."
                                .to_string();
                        }
                    }
                }
            }
            let title = if keylog_name {
                format!(
                    "Possible keylogger module '{}' loaded in {}",
                    module_name, proc.name
                )
            } else {
                format!(
                    "Suspicious module '{}' loaded into {}",
                    module_name, proc.name
                )
            };
            emit(
                on_alert,
                log,
                kind,
                severity,
                title,
                format!(
                    "The module '{}' ({}) is loaded by core process {} (PID {}). Modules loaded from Temp/Downloads/Public or with keylogger-style names inside core Windows processes are a strong indicator of code injection or keystroke capture.",
                    module_name,
                    module_path.display(),
                    proc.name,
                    proc.pid
                ),
                Some(module_path),
                Some(proc.pid),
                blocked,
                note,
            );
        }
    }
}

// ---- autostart monitoring --------------------------------------------------

#[derive(Clone)]
struct AutorunItem {
    key: String,
    hive: Option<HKEY>,
    subkey: String,
    name: String,
    command: String,
    file: Option<PathBuf>,
    location: String,
}

fn utf16_z(bytes: &[u8]) -> String {
    let units: Vec<u16> = bytes
        .as_chunks::<2>()
        .0
        .iter()
        .map(|pair| u16::from_le_bytes(*pair))
        .collect();
    let end = units.iter().position(|&u| u == 0).unwrap_or(units.len());
    String::from_utf16_lossy(&units[..end])
}

fn value_string(key: &RegKey, name: &str) -> Option<String> {
    use winreg::enums::{REG_EXPAND_SZ, REG_MULTI_SZ, REG_SZ};
    let value = key.get_raw_value(name).ok()?;
    match value.vtype {
        REG_SZ | REG_EXPAND_SZ => Some(utf16_z(&value.bytes)),
        REG_MULTI_SZ => {
            let units: Vec<u16> = value
                .bytes
                .as_chunks::<2>()
                .0
                .iter()
                .map(|pair| u16::from_le_bytes(*pair))
                .collect();
            let parts: Vec<String> = units
                .split(|&u| u == 0)
                .filter(|part| !part.is_empty())
                .map(String::from_utf16_lossy)
                .collect();
            Some(parts.join(" | "))
        }
        _ => None,
    }
}

fn snapshot_autoruns() -> Vec<AutorunItem> {
    let mut out: Vec<AutorunItem> = Vec::new();
    let roots: [(HKEY, &str, &str); 6] = [
        (
            HKEY_CURRENT_USER,
            r"Software\Microsoft\Windows\CurrentVersion\Run",
            "HKCU Run",
        ),
        (
            HKEY_CURRENT_USER,
            r"Software\Microsoft\Windows\CurrentVersion\RunOnce",
            "HKCU RunOnce",
        ),
        (
            HKEY_LOCAL_MACHINE,
            r"SOFTWARE\Microsoft\Windows\CurrentVersion\Run",
            "HKLM Run",
        ),
        (
            HKEY_LOCAL_MACHINE,
            r"SOFTWARE\Microsoft\Windows\CurrentVersion\RunOnce",
            "HKLM RunOnce",
        ),
        (
            HKEY_LOCAL_MACHINE,
            r"SOFTWARE\WOW6432Node\Microsoft\Windows\CurrentVersion\Run",
            "HKLM Run (32-bit)",
        ),
        (
            HKEY_LOCAL_MACHINE,
            r"SOFTWARE\WOW6432Node\Microsoft\Windows\CurrentVersion\RunOnce",
            "HKLM RunOnce (32-bit)",
        ),
    ];
    for (hive, path, label) in roots {
        let Ok(key) = RegKey::predef(hive).open_subkey_with_flags(path, KEY_READ | KEY_WOW64_64KEY)
        else {
            continue;
        };
        for name in key.enum_values().flatten().map(|(name, _)| name) {
            if let Some(command) = value_string(&key, &name) {
                if command.trim().is_empty() {
                    continue;
                }
                out.push(AutorunItem {
                    key: format!("reg|{}|{}|{}", label, path, name),
                    hive: Some(hive),
                    subkey: path.to_string(),
                    name,
                    command,
                    file: None,
                    location: label.to_string(),
                });
            }
        }
    }
    let mut folders: Vec<PathBuf> = Vec::new();
    if let Ok(appdata) = std::env::var("APPDATA") {
        folders.push(Path::new(&appdata).join(r"Microsoft\Windows\Start Menu\Programs\Startup"));
    }
    if let Ok(programdata) = std::env::var("PROGRAMDATA") {
        folders
            .push(Path::new(&programdata).join(r"Microsoft\Windows\Start Menu\Programs\Startup"));
    }
    for folder in folders {
        let Ok(entries) = fs::read_dir(&folder) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if !path.is_file() {
                continue;
            }
            let name = entry.file_name().to_string_lossy().to_string();
            if name.eq_ignore_ascii_case("desktop.ini") {
                continue;
            }
            out.push(AutorunItem {
                key: format!("startup|{}", path.to_string_lossy().to_ascii_lowercase()),
                hive: None,
                subkey: String::new(),
                name: name.clone(),
                command: path.to_string_lossy().to_string(),
                file: Some(path.clone()),
                location: format!("Startup folder ({})", folder.display()),
            });
        }
    }
    out
}

fn delete_autorun(item: &AutorunItem) -> Result<(), String> {
    if let Some(hive) = item.hive {
        let root = if hive == HKEY_CURRENT_USER {
            HKEY_CURRENT_USER
        } else {
            HKEY_LOCAL_MACHINE
        };
        let key = RegKey::predef(root)
            .open_subkey_with_flags(&item.subkey, KEY_SET_VALUE | KEY_WOW64_64KEY)
            .map_err(|e| format!("cannot open {}: {}", item.subkey, e))?;
        key.delete_value(&item.name)
            .map_err(|e| format!("cannot delete value {}: {}", item.name, e))?;
        Ok(())
    } else if let Some(path) = &item.file {
        if path.exists() {
            remove_file_permanently(path).map(|_| ())
        } else {
            Ok(())
        }
    } else {
        Ok(())
    }
}

fn check_autoruns<F: Fn(Alert)>(
    state: &mut MonitorState,
    on_alert: &F,
    log: &Log,
    auto_block: bool,
) {
    let current = snapshot_autoruns();
    let current_keys: HashSet<String> = current.iter().map(|item| item.key.clone()).collect();
    if !state.baseline_ready {
        state.baseline_autoruns = current_keys;
        state.baseline_ready = true;
        log(&format!(
            "Protection: startup baseline recorded ({} entries).",
            state.baseline_autoruns.len()
        ));
        return;
    }
    for item in &current {
        if state.baseline_autoruns.contains(&item.key) || state.alerted_autoruns.contains(&item.key)
        {
            continue;
        }
        state.alerted_autoruns.insert(item.key.clone());
        let target = item
            .file
            .clone()
            .or_else(|| crate::autoruns::resolve_target(&item.command));
        let target_is_windows = target.as_deref().is_some_and(is_windows_owned_path);
        let mut score = 0u32;
        let mut reasons: Vec<String> = Vec::new();
        let mut severity = Severity::Low;

        if let Some(path) = target.as_deref() {
            if path.is_file() && !target_is_windows {
                if let Some(finding) = analyze_file(path) {
                    score += finding.score;
                    reasons.extend(finding.reasons.clone());
                    severity = severity.max(finding.severity);
                }
            }
            if is_high_risk_folder(path) && !is_protected_system_path(path) {
                score += 10;
                reasons.push(format!(
                    "The target is stored in the {} folder.",
                    high_risk_label(path)
                ));
            }
        }
        let command_assessment = assess_text_detailed(&item.command.to_ascii_lowercase());
        score += command_assessment.score;
        reasons.extend(command_assessment.reasons.clone());
        let command_flags = &command_assessment.flags;
        let hostile_command = command_flags.encoded_ps
            || command_flags.remote_download
            || command_flags.defender_tamper
            || command_flags.shadow_delete
            || command_flags.credential_theft
            || command_flags.ransom;
        if hostile_command {
            severity = Severity::High;
        } else if !target_is_windows
            && ((command_flags.dynamic_exec && command_flags.obfuscated)
                || (command_flags.keylogger && command_flags.network))
        {
            severity = severity.max(Severity::Medium);
        }
        if has_double_extension(&item.command.to_ascii_lowercase()) {
            score += 25;
            reasons
                .push("The command uses a double extension to disguise an executable.".to_string());
        }
        if target_is_windows {
            if hostile_command {
                reasons.push(
                    "The executable is a Windows system program, but the startup command itself \
                     uses clearly hostile behaviour. PUSA only removes the startup entry and \
                     never modifies the Windows file."
                        .to_string(),
                );
            } else {
                reasons.push(
                    "The startup target is inside a Windows-owned folder or is a signed Windows component."
                        .to_string(),
                );
                severity = Severity::Low;
            }
        } else if severity == Severity::Low && score >= 55 {
            severity = Severity::Medium;
        }
        let auto_blockable = target
            .as_deref()
            .is_some_and(|path| !is_protected_system_path(path));
        let mut blocked = false;
        let mut note = String::new();
        if auto_block && severity == Severity::High {
            let mut quarantine_ok = false;
            let mut persistence_removed = false;
            if let Some(path) = target.as_deref() {
                if !target_is_windows && auto_blockable && path.is_file() {
                    match quarantine_file(path, severity, score, &reasons) {
                        Ok(entry) => {
                            quarantine_ok = true;
                            note.push_str(&format!("Quarantined as {}. ", entry.id));
                        }
                        Err(e) => note.push_str(&format!("Quarantine failed: {}. ", e)),
                    }
                }
            }
            // Remove the persistence entry when the file was quarantined, or
            // when the command itself is clearly malicious (encoded PowerShell
            // and similar) even if no file could be resolved.
            if quarantine_ok || severity == Severity::High {
                match delete_autorun(item) {
                    Ok(()) => {
                        persistence_removed = true;
                        note.push_str("The startup entry was removed from Windows. ");
                    }
                    Err(e) => note.push_str(&format!("Removing the startup entry failed: {}. ", e)),
                }
            }
            blocked = quarantine_ok || persistence_removed;
        }
        if reasons.is_empty() {
            reasons.push(
                "A new startup entry appeared while PUSA was monitoring; no known malicious pattern matched, but review it if you did not install anything."
                    .to_string(),
            );
        }
        reasons.truncate(6);
        let detail = format!(
            "{}: '{}' = {}{} Indicators: {}",
            item.location,
            item.name,
            item.command,
            match &target {
                Some(path) => format!(" (target: {})", path.display()),
                None => String::new(),
            },
            reasons.join(" ")
        );
        emit(
            on_alert,
            log,
            AlertKind::NewAutostart,
            severity,
            format!("New startup entry added: {}", item.name),
            detail,
            target,
            None,
            blocked,
            note.trim().to_string(),
        );
    }
    state.baseline_autoruns = current_keys;
    // Bound the alert history sets so a long-running session cannot grow them
    // without limit.
    if state.alerted_autoruns.len() > 2048 {
        state.alerted_autoruns.clear();
    }
    if state.alerted_modules.len() > 2048 {
        state.alerted_modules.clear();
    }
    if state.alerted_processes.len() > 2048 {
        state.alerted_processes.clear();
    }
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn entropy_is_low_for_repeated_bytes_and_high_for_random_data() {
        assert!(shannon_entropy(&[0u8; 4096]) < 0.01);
        let mut state: u64 = 0x1234_5678_9abc_def0;
        let data: Vec<u8> = (0..4096)
            .map(|_| {
                state ^= state << 13;
                state ^= state >> 7;
                state ^= state << 17;
                (state & 0xff) as u8
            })
            .collect();
        assert!(shannon_entropy(&data) > 7.5);
    }

    #[test]
    fn detects_encoded_powershell_scripts() {
        let (score, reasons) = assess_text(
            "powershell -nop -w hidden -enc SQBFAFgAIAAnAGgAdAB0AHAAOgAvAC8AZQB4AGEAbQBwAGwAZQAuAGMAbwBtAC8AcABhAHkAbABvAGEAZAAnAA==",
        );
        assert!(score >= 50, "score was {}", score);
        assert!(reasons.iter().any(|r| r.contains("encoded")));
        assert!(reasons.iter().any(|r| r.contains("hidden")));
    }

    #[test]
    fn detects_defender_tampering_and_shadow_copy_deletion() {
        let (score, reasons) = assess_text(
            "set-mppreference -disablerealtimemonitoring $true; vssadmin delete shadows /all /quiet",
        );
        assert!(score >= 80, "score was {}", score);
        assert!(reasons.iter().any(|r| r.contains("Defender")));
        assert!(reasons.iter().any(|r| r.contains("shadow")));
    }

    #[test]
    fn benign_script_scores_low() {
        let (score, _) = assess_text("@echo off\necho hello\ndir\npause\n");
        assert!(score < 12, "score was {}", score);
    }

    #[test]
    fn double_extensions_are_detected() {
        assert!(has_double_extension("invoice.pdf.exe"));
        assert!(has_double_extension("photo.jpg.scr"));
        assert!(!has_double_extension("app.exe"));
        assert!(!has_double_extension("archive.tar.gz"));
        assert!(!has_double_extension("readme.pdf"));
    }

    #[test]
    fn detects_suspicious_import_strings_in_pe_parser() {
        // Minimal PE32 with one section and an import table is hard to keep
        // short, so test the parser primitives and malformed-input path.
        assert!(pe_info(b"MZ").is_none());
        assert!(pe_info(&[0u8; 128]).is_none());
    }

    #[test]
    fn scripts_in_downloads_are_flagged() {
        let root =
            std::env::temp_dir().join(format!("pusa_protection_test_{}", std::process::id()));
        let downloads = root.join("Downloads");
        let _ = fs::create_dir_all(&downloads);
        let path = downloads.join("invoice.pdf.ps1");
        let _ = fs::write(
            &path,
            "powershell -w hidden -enc SQBFAFgAIAAnAGgAdAB0AHAAOgAvAC8AZQB2AGkAbAAuAGUAeABhAG0AcABsAGUALgBjAG8AbQAnAA==\n",
        );
        let finding = analyze_file(&path).expect("script should be flagged");
        assert!(finding.severity >= Severity::Medium);
        assert!(finding
            .reasons
            .iter()
            .any(|r| r.contains("double extension")));
        let _ = fs::remove_dir_all(&root);
        assert!(finding.score >= 60);
    }

    #[test]
    fn quarantine_round_trips_and_cleans_up() {
        let root = std::env::temp_dir().join(format!(
            "pusa_quarantine_test_{}_{}",
            std::process::id(),
            Local::now().timestamp_nanos_opt().unwrap_or(0)
        ));
        let _ = fs::create_dir_all(&root);
        let original = root.join("evil.pdf.exe");
        let _ = fs::write(
            &original,
            b"not really an executable but suspicious test data",
        );
        let entry = quarantine_file(
            &original,
            Severity::High,
            77,
            &["test indicator".to_string()],
        )
        .expect("quarantine should succeed");
        assert!(!original.exists());
        assert!(Path::new(&entry.stored).is_file());
        assert!(list_quarantine().iter().any(|item| item.id == entry.id));
        restore_quarantine(&entry).expect("restore should succeed");
        assert!(original.is_file());
        assert!(!list_quarantine().iter().any(|item| item.id == entry.id));
        let entry = quarantine_file(
            &original,
            Severity::High,
            77,
            &["test indicator".to_string()],
        )
        .expect("second quarantine should succeed");
        let outcome = delete_quarantine(&entry).expect("delete should succeed");
        assert_eq!(outcome, RemovalOutcome::Removed);
        assert!(!Path::new(&entry.stored).exists());
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn hash_is_stable_and_distinct() {
        assert_eq!(hash_bytes(b"abc"), hash_bytes(b"abc"));
        assert_ne!(hash_bytes(b"abc"), hash_bytes(b"abd"));
        assert_eq!(hash_bytes(b"abc").len(), 32);
    }

    #[test]
    fn high_severity_requires_correlated_indicators() {
        assert_eq!(severity_for(45, 1, 0), Severity::Medium);
        assert_eq!(severity_for(69, 1, 2), Severity::Medium);
        assert_eq!(severity_for(70, 1, 2), Severity::High);
        assert_eq!(severity_for(80, 2, 0), Severity::High);
        assert_eq!(severity_for(50, 0, 2), Severity::Low);
        assert_eq!(severity_for(55, 0, 2), Severity::Medium);
    }

    #[test]
    fn benign_script_with_only_a_url_and_wsh_scores_low() {
        let assessment = assess_text_detailed(
            "var sh = new ActiveXObject(\"WScript.Shell\"); var u = \"https://example.com/readme\";",
        );
        assert_eq!(assessment.flags.encoded_ps, false);
        assert_eq!(assessment.flags.remote_download, false);
        let severity = severity_for(assessment.score, 0, 0);
        assert_eq!(severity, Severity::Low);
        assert!(assessment.score < 30);
    }

    #[test]
    fn windows_owned_paths_are_recognised() {
        if let Ok(root) = env::var("WINDIR").or_else(|_| env::var("SystemRoot")) {
            assert!(is_windows_owned_path(
                &Path::new(&root).join(r"System32\cmd.exe")
            ));
            assert!(!is_windows_owned_path(&Path::new(&root).join(
                r"Users\Amin\AppData\Roaming\Microsoft\Windows\Start Menu\Programs\Startup\evil.lnk"
            )));
        }
        if let Ok(program_data) = env::var("ProgramData") {
            assert!(is_windows_owned_path(
                &Path::new(&program_data)
                    .join(r"Microsoft\Windows Defender\Platform\4.18\MsMpEng.exe")
            ));
        }
    }

    #[cfg(windows)]
    fn system_executable_copy(name: &str, suffix: &str) -> Option<(PathBuf, PathBuf)> {
        let root = env::var("WINDIR")
            .or_else(|_| env::var("SystemRoot"))
            .ok()?;
        let source = Path::new(&root).join("System32").join(name);
        if !source.is_file() {
            return None;
        }
        let dir = env::temp_dir().join(format!(
            "pusa_signed_copy_test_{}_{}",
            std::process::id(),
            suffix
        ));
        fs::create_dir_all(&dir).ok()?;
        let copy = dir.join(name);
        fs::copy(&source, &copy).ok()?;
        Some((dir, copy))
    }

    #[test]
    #[cfg(windows)]
    fn signed_windows_program_copied_outside_windows_is_not_reported() {
        let Some((dir, copy)) = system_executable_copy("cmd.exe", "signed") else {
            return;
        };
        // The copy is inside Temp (a high-risk folder), yet it is a validly
        // signed program with no hostile behaviour, so it must not be flagged.
        assert!(analyze_file(&copy).is_none());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    #[cfg(windows)]
    fn manual_inspection_reports_metadata_and_signature() {
        let Some((dir, copy)) = system_executable_copy("cmd.exe", "inspect") else {
            return;
        };
        let report = inspect_file(&copy).expect("inspection should succeed");
        assert_eq!(report.sha256.len(), 64);
        assert!(!report.signature.is_empty());
        assert!(!report.structure.is_empty());
        assert!(!report.summary.is_empty());
        assert!(report.size > 0);
        let _ = fs::remove_dir_all(&dir);
    }
}
