//! Runtime log for the setup stub.
//!
//! Windows can stop an unsigned setup before a single line of its own code
//! runs: Smart App Control, Microsoft Defender, a WDAC/AppLocker policy, or a
//! download that never finished all look like "nothing happens". When the setup
//! does start it appends every step to `%TEMP%\PUSA_Setup.log`, so the log is
//! the first thing to look at: **no file at all means Windows never let the
//! executable run**, while a log that stops part way names the failing step.

use std::fs::OpenOptions;
use std::io::Write;
use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

/// Location of the setup log. `%TEMP%` is always writable, even when the setup
/// itself sits on a read-only share or a read-only USB stick.
pub fn path() -> PathBuf {
    std::env::temp_dir().join("PUSA_Setup.log")
}

/// Append a line to the log. Logging must never take the setup down, so every
/// error (missing folder, locked file, read-only medium) is ignored.
pub fn log(text: &str) {
    let line = format!("[{}] {}\r\n", timestamp(), text);
    let _ = OpenOptions::new()
        .create(true)
        .append(true)
        .open(path())
        .and_then(|mut file| file.write_all(line.as_bytes()));
}

/// Write the header: everything needed to identify the run and the machine.
pub fn start() {
    log(&format!(
        "--- PUSA setup {} started",
        env!("CARGO_PKG_VERSION")
    ));
    log(&format!(
        "executable: {}",
        std::env::current_exe()
            .map(|p| p.display().to_string())
            .unwrap_or_else(|e| format!("<unknown: {e}>"))
    ));
    let args: Vec<String> = std::env::args().collect();
    log(&format!(
        "arguments: {}",
        if args.is_empty() {
            "<none>".to_string()
        } else {
            args.join(" ")
        }
    ));
    log(&format!(
        "working dir: {}",
        std::env::current_dir()
            .map(|p| p.display().to_string())
            .unwrap_or_else(|e| format!("<unknown: {e}>"))
    ));
    log(&format!(
        "administrator: {}",
        if crate::util::is_elevated() {
            "yes"
        } else {
            "no"
        }
    ));
}

/// Report a panic in a message box and the log instead of vanishing silently.
pub fn install_panic_hook() {
    std::panic::set_hook(Box::new(|info| {
        let text = info.to_string();
        log(&format!("PANIC: {text}"));
        crate::ui::error(&format!(
            "PUSA Setup stopped unexpectedly.\n\n{text}\n\nDetails were written to:\n{}",
            path().display()
        ));
    }));
}

fn timestamp() -> String {
    let secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let days = (secs / 86_400) as i64;
    let rem = secs % 86_400;
    let (year, month, day) = civil_from_days(days);
    format!(
        "{:04}-{:02}-{:02} {:02}:{:02}:{:02}Z",
        year,
        month,
        day,
        rem / 3_600,
        (rem % 3_600) / 60,
        rem % 60
    )
}

/// Convert days since 1970-01-01 into a civil date (Howard Hinnant's
/// `civil_from_days`). Keeping the clock formatting local avoids a date
/// library in a stub that runs before any payload is extracted.
fn civil_from_days(days: i64) -> (i64, u32, u32) {
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let year = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let month = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    (if month <= 2 { year + 1 } else { year }, month, day)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn converts_days_to_dates() {
        assert_eq!(civil_from_days(0), (1970, 1, 1));
        assert_eq!(civil_from_days(19_723), (2024, 1, 1));
        assert_eq!(civil_from_days(20_801), (2026, 12, 14));
    }

    #[test]
    fn log_path_lives_in_temp() {
        assert_eq!(path().file_name().unwrap(), "PUSA_Setup.log");
        assert_eq!(path().parent().unwrap(), std::env::temp_dir());
    }
}
