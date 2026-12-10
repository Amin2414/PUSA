//! Shared helpers: paths, logging, process execution and small filesystem utils.

use std::env;
use std::fs::{self, OpenOptions};
use std::io::{BufRead, BufReader, Read, Write};
use std::path::{Component, Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};

use chrono::Local;

/// A log sink shared between the GUI and worker threads.
pub type Log = Arc<dyn Fn(&str) + Send + Sync>;

pub fn noop_log() -> Log {
    Arc::new(|_| {})
}

#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

/// Root the app writes its `work` and `pusa.log` into.
///
/// When running from `target\debug` or `target\release` during development the
/// project root is used, matching the layout of the original Python tool. A
/// portable copy keeps using its own folder. When installed under Program
/// Files (or another read-only system location), per-user data goes to
/// `%LOCALAPPDATA%\PickUsSomeApp` so the app also works for non-admin users.
pub fn data_dir() -> &'static Path {
    static DIR: OnceLock<PathBuf> = OnceLock::new();
    DIR.get_or_init(|| {
        if let Ok(home) = env::var("PUSA_HOME") {
            if !home.trim().is_empty() {
                return PathBuf::from(home);
            }
        }
        let exe = env::current_exe().unwrap_or_default();
        let mut dir = exe
            .parent()
            .map(Path::to_path_buf)
            .unwrap_or_else(|| PathBuf::from("."));
        let is_target = matches!(
            dir.file_name().and_then(|s| s.to_str()),
            Some("debug") | Some("release")
        ) && dir
            .parent()
            .and_then(|p| p.file_name())
            .and_then(|s| s.to_str())
            == Some("target");
        if is_target {
            if let Some(root) = dir.parent().and_then(Path::parent) {
                dir = root.to_path_buf();
            }
        }
        if !system_install_dir(&dir) && can_write(&dir) {
            dir
        } else {
            per_user_data_dir()
        }
    })
}

/// True for folders a non-elevated user cannot normally write to.
fn system_install_dir(dir: &Path) -> bool {
    let target = dir
        .to_string_lossy()
        .trim_end_matches(['\\', '/'])
        .to_lowercase();
    for var in [
        "ProgramW6432",
        "ProgramFiles",
        "ProgramFiles(x86)",
        "ProgramData",
        "SystemRoot",
        "WINDIR",
    ] {
        if let Ok(base) = env::var(var) {
            let base = base.trim_end_matches(['\\', '/']).to_lowercase();
            if !base.is_empty() && (target == base || target.starts_with(&(base + "\\"))) {
                return true;
            }
        }
    }
    false
}

fn can_write(dir: &Path) -> bool {
    let probe = dir.join(format!(".pusa-write-test-{}", std::process::id()));
    match OpenOptions::new().write(true).create_new(true).open(&probe) {
        Ok(_) => {
            let _ = fs::remove_file(&probe);
            true
        }
        Err(_) => false,
    }
}

fn per_user_data_dir() -> PathBuf {
    let base = env::var("LOCALAPPDATA")
        .ok()
        .filter(|s| !s.trim().is_empty())
        .map(PathBuf::from)
        .or_else(|| {
            env::var("APPDATA")
                .ok()
                .filter(|s| !s.trim().is_empty())
                .map(PathBuf::from)
        })
        .unwrap_or_else(env::temp_dir);
    let dir = base.join("PickUsSomeApp");
    let _ = fs::create_dir_all(&dir);
    dir
}

pub fn app_dir() -> PathBuf {
    data_dir().to_path_buf()
}

pub fn log_file() -> PathBuf {
    data_dir().join("pusa.log")
}

pub fn workflow_dir(tag: &str) -> PathBuf {
    let p = data_dir().join("work").join(tag);
    ensure_dir(&p);
    p
}

fn ancestors_with_self(start: &Path) -> impl Iterator<Item = &Path> {
    start.ancestors()
}

/// Locate the bundled `tools` folder (only used to find an optional 7-Zip).
pub fn tools_dir() -> Option<PathBuf> {
    if let Ok(p) = env::var("PUSA_TOOLS") {
        let p = PathBuf::from(p);
        if p.is_dir() {
            return Some(p);
        }
    }
    let mut starts: Vec<PathBuf> = Vec::new();
    starts.push(data_dir().to_path_buf());
    if let Ok(cwd) = env::current_dir() {
        starts.push(cwd);
    }
    if let Ok(exe) = env::current_exe() {
        if let Some(d) = exe.parent() {
            starts.push(d.to_path_buf());
        }
    }
    for start in starts {
        for anc in ancestors_with_self(&start).take(5) {
            let cand = anc.join("tools");
            if cand.is_dir() {
                return Some(cand);
            }
        }
    }
    if let Ok(local) = env::var("LOCALAPPDATA") {
        let cand = PathBuf::from(local).join("PMA-Toolkit").join("tools");
        if cand.is_dir() {
            return Some(cand);
        }
    }
    None
}

pub fn find_7z() -> Option<PathBuf> {
    if let Ok(p) = env::var("SEVENZIP_PATH") {
        if !p.trim().is_empty() {
            let p = PathBuf::from(p);
            if p.is_file() {
                return Some(p);
            }
        }
    }
    let mut cands: Vec<String> = vec![
        r"C:\Program Files\7-Zip\7z.exe".to_string(),
        r"C:\Program Files (x86)\7-Zip\7z.exe".to_string(),
    ];
    for var in ["LOCALAPPDATA", "ProgramW6432"] {
        if let Ok(base) = env::var(var) {
            if !base.is_empty() {
                cands.push(format!(r"{}\7-Zip\7z.exe", base.trim_end_matches('\\')));
            }
        }
    }
    if let Some(tools) = tools_dir() {
        cands.push(tools.join("7z.exe").to_string_lossy().to_string());
    }
    for c in cands {
        let p = PathBuf::from(&c);
        if p.is_file() {
            return Some(p);
        }
    }
    None
}

pub fn ensure_dir(path: &Path) -> PathBuf {
    let _ = fs::create_dir_all(path);
    path.to_path_buf()
}

pub fn sanitize_name(name: &str) -> String {
    let cleaned: String = name
        .chars()
        .filter(|c| c.is_alphanumeric() || matches!(c, '_' | ' ' | '.' | '-'))
        .collect();
    let cleaned = cleaned.trim().trim_matches([' ', '.']).to_string();
    if cleaned.is_empty() {
        "Application".to_string()
    } else {
        cleaned
    }
}

pub fn app_name_from_file(path: &Path) -> String {
    let base = path
        .file_name()
        .map(|s| s.to_string_lossy().to_string())
        .unwrap_or_default();
    let re = regex::Regex::new(r"(?i)(?:_packed(?:_unlicensed)?_\d*)?\.(exe|tap|zip)$").unwrap();
    let stem = re.replace(&base, "");
    let stem = sanitize_name(&stem);
    if !stem.is_empty() && stem != "Application" {
        stem
    } else {
        path.file_stem()
            .map(|s| s.to_string_lossy().to_string())
            .unwrap_or_else(|| base.clone())
    }
}

pub fn human_size(num: u64) -> String {
    let mut n = num as f64;
    for unit in ["B", "KB", "MB", "GB"] {
        if n < 1024.0 || unit == "GB" {
            if unit == "B" {
                return format!("{} B", num);
            }
            return format!("{:.1} {}", n, unit);
        }
        n /= 1024.0;
    }
    format!("{} B", num)
}

pub fn now_stamp() -> String {
    Local::now().format("%Y-%m-%d %H:%M:%S").to_string()
}

/// Append one line to `pusa.log`, rotating at 2 MB.
pub fn file_log(text: &str) {
    let path = log_file();
    let _ = fs::create_dir_all(
        path.parent()
            .map(Path::to_path_buf)
            .unwrap_or_else(|| PathBuf::from(".")),
    );
    if let Ok(meta) = fs::metadata(&path) {
        if meta.len() > 2 * 1024 * 1024 {
            let _ = fs::rename(&path, path.with_extension("log.1"));
        }
    }
    if let Ok(mut f) = OpenOptions::new().create(true).append(true).open(&path) {
        let _ = writeln!(f, "{} {}", now_stamp(), text);
    }
}

fn quote_arg(arg: &str) -> String {
    if arg.contains(' ') || arg.contains('\t') {
        format!("\"{}\"", arg)
    } else {
        arg.to_string()
    }
}

pub fn command_line(cmd: &[String]) -> String {
    cmd.iter()
        .map(|a| quote_arg(a))
        .collect::<Vec<_>>()
        .join(" ")
}

fn spawn(cmd: &[String], cwd: Option<&Path>, envs: &[(String, String)]) -> Result<Child, String> {
    if cmd.is_empty() {
        return Err("empty command".to_string());
    }
    let mut command = Command::new(&cmd[0]);
    command
        .args(&cmd[1..])
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .stdin(Stdio::null());
    for (k, v) in envs {
        command.env(k, v);
    }
    if let Some(cwd) = cwd {
        command.current_dir(cwd);
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(CREATE_NO_WINDOW);
    }
    command
        .spawn()
        .map_err(|e| format!("Tool not found: {} ({})", cmd[0], e))
}

fn wait_child(child: &mut Child, timeout: Option<Duration>) -> Result<(i32, bool), String> {
    let started = Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(status)) => {
                return Ok((status.code().unwrap_or(-1), false));
            }
            Ok(None) => {}
            Err(e) => return Err(format!("wait failed: {}", e)),
        }
        if let Some(limit) = timeout {
            if started.elapsed() >= limit {
                let _ = child.kill();
                let _ = child.wait();
                return Ok((-9, true));
            }
        }
        std::thread::sleep(Duration::from_millis(40));
    }
}

fn stream_lines<R: Read + Send + 'static>(reader: R, log: Log) {
    std::thread::spawn(move || {
        let lines = BufReader::new(reader)
            .lines()
            .map_while(Result::ok)
            .filter(|l| !l.trim_end().is_empty());
        for (count, line) in lines.enumerate() {
            if (count + 1) % 40 == 0 {
                log(&format!("   ... {}", line.trim_end()));
            }
        }
    });
}

/// Run a command, streaming output into the log. Returns its exit code.
pub fn run(
    cmd: &[String],
    cwd: Option<&Path>,
    log: &Log,
    timeout: Option<Duration>,
) -> Result<i32, String> {
    log(&format!("> {}", command_line(cmd)));
    let mut child = spawn(cmd, cwd, &[])?;
    let out = child.stdout.take();
    let err = child.stderr.take();
    if let Some(out) = out {
        stream_lines(out, log.clone());
    }
    if let Some(err) = err {
        stream_lines(err, log.clone());
    }
    let (code, timed_out) = wait_child(&mut child, timeout)?;
    if timed_out {
        log("   ... command timed out and was stopped");
    }
    Ok(code)
}

/// Run a command and return (exit code, combined output). No log window.
pub fn capture(
    cmd: &[String],
    cwd: Option<&Path>,
    timeout: Option<Duration>,
) -> Result<(i32, String), String> {
    capture_with_env(cmd, cwd, timeout, &[])
}

pub fn capture_with_env(
    cmd: &[String],
    cwd: Option<&Path>,
    timeout: Option<Duration>,
    envs: &[(String, String)],
) -> Result<(i32, String), String> {
    let mut child = spawn(cmd, cwd, envs)?;
    let out = child.stdout.take();
    let err = child.stderr.take();
    let out_thread = out.map(|out| {
        std::thread::spawn(move || {
            let mut s = String::new();
            let _ = BufReader::new(out).read_to_string(&mut s);
            s
        })
    });
    let err_thread = err.map(|err| {
        std::thread::spawn(move || {
            let mut s = String::new();
            let _ = BufReader::new(err).read_to_string(&mut s);
            s
        })
    });
    let (code, _timed_out) = wait_child(&mut child, timeout)?;
    let mut text = String::new();
    if let Some(t) = out_thread {
        if let Ok(s) = t.join() {
            text.push_str(&s);
        }
    }
    if let Some(t) = err_thread {
        if let Ok(s) = t.join() {
            text.push_str(&s);
        }
    }
    Ok((code, text))
}

pub fn extract_with_7z(archive: &Path, outdir: &Path, log: &Log) -> Result<i32, String> {
    let exe = find_7z().ok_or_else(|| "7-Zip not found.".to_string())?;
    ensure_dir(outdir);
    let cmd = vec![
        exe.to_string_lossy().to_string(),
        "x".to_string(),
        "-y".to_string(),
        format!("-o{}", outdir.to_string_lossy()),
        archive.to_string_lossy().to_string(),
    ];
    run(&cmd, None, log, None)
}

pub fn find_file_by_ext(directory: &Path, ext: &str) -> Option<PathBuf> {
    let wanted = ext.to_lowercase();
    for entry in walkdir::WalkDir::new(directory).into_iter().flatten() {
        if !entry.file_type().is_file() {
            continue;
        }
        let name = entry.file_name().to_string_lossy().to_lowercase();
        if name.ends_with(&wanted) {
            return Some(entry.path().to_path_buf());
        }
    }
    None
}

pub fn open_in_explorer(path: &Path) {
    use windows::core::HSTRING;
    use windows::Win32::System::Com::{CoInitializeEx, COINIT_APARTMENTTHREADED};
    use windows::Win32::UI::Shell::Common::ITEMIDLIST;
    use windows::Win32::UI::Shell::{ILFree, SHOpenFolderAndSelectItems, SHParseDisplayName};

    struct Pidl(*mut ITEMIDLIST);
    impl Drop for Pidl {
        fn drop(&mut self) {
            if !self.0.is_null() {
                unsafe { ILFree(Some(self.0 as *const ITEMIDLIST)) };
            }
        }
    }

    fn parse(text: &str) -> Option<Pidl> {
        let mut pidl: *mut ITEMIDLIST = std::ptr::null_mut();
        let ok = unsafe { SHParseDisplayName(&HSTRING::from(text), None, &mut pidl, 0, None) };
        if ok.is_ok() && !pidl.is_null() {
            Some(Pidl(pidl))
        } else {
            None
        }
    }

    let normalized = normalize_path(path);
    let (folder, select) = if normalized.is_dir() {
        (normalized.clone(), None)
    } else if normalized.is_file() {
        (
            normalized
                .parent()
                .map(Path::to_path_buf)
                .unwrap_or_else(|| normalized.clone()),
            Some(normalized.clone()),
        )
    } else {
        return;
    };

    unsafe {
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
    }
    let Some(folder_pidl) = parse(&folder.to_string_lossy()) else {
        return;
    };
    let child = select.as_ref().and_then(|p| parse(&p.to_string_lossy()));
    let items: Vec<*const ITEMIDLIST> = child
        .as_ref()
        .map(|p| vec![p.0 as *const ITEMIDLIST])
        .unwrap_or_default();
    unsafe {
        let _ = SHOpenFolderAndSelectItems(
            folder_pidl.0,
            if items.is_empty() { None } else { Some(&items) },
            0,
        );
    }
}

/// Lexically normalise a path and return it as a string.
pub fn normalize_path(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for comp in path.components() {
        match comp {
            Component::CurDir => {}
            Component::ParentDir => {
                if !out.pop() {
                    out.push("..");
                }
            }
            other => out.push(other.as_os_str()),
        }
    }
    out
}

pub fn expand_env_vars(text: &str) -> String {
    let re = regex::Regex::new(r"%([^%]+)%").unwrap();
    re.replace_all(text, |caps: &regex::Captures| {
        env::var(&caps[1]).unwrap_or_else(|_| caps[0].to_string())
    })
    .to_string()
}

/// Case-insensitive `strip_prefix` for Windows paths.
pub fn strip_prefix_ci<'a>(full: &'a str, base: &str) -> Option<&'a str> {
    let f = full.to_lowercase();
    let b = base.trim_end_matches(['\\', '/']).to_lowercase();
    if f == b {
        return Some(".");
    }
    let with_sep = format!("{}\\", b);
    if f.starts_with(&with_sep) {
        // `get` keeps this safe even if lower-casing changed the byte length.
        return full.get(with_sep.len()..);
    }
    None
}

/// Relative path of `full` under `base`, if it is inside it.
pub fn rel_if_inside(base: &Path, full: &Path) -> Option<PathBuf> {
    if let Ok(rel) = full.strip_prefix(base) {
        if !rel.as_os_str().is_empty() && !rel.starts_with("..") {
            return Some(rel.to_path_buf());
        }
    }
    let b = base.to_string_lossy().to_string();
    let f = full.to_string_lossy().to_string();
    strip_prefix_ci(&f, &b).map(PathBuf::from)
}

pub fn dir_size(folder: &Path) -> u64 {
    if !folder.is_dir() {
        return 0;
    }
    walkdir::WalkDir::new(folder)
        .into_iter()
        .flatten()
        .filter(|e| e.file_type().is_file())
        .filter_map(|e| e.metadata().ok())
        .map(|m| m.len())
        .sum()
}

/// Remove payload files that cannot be read back (locked/protected).
pub fn purge_unreadable(root: &Path, log: Option<&Log>) -> usize {
    let mut removed = 0usize;
    for entry in walkdir::WalkDir::new(root).into_iter().flatten() {
        if !entry.file_type().is_file() {
            continue;
        }
        if fs::File::open(entry.path()).is_err() && fs::remove_file(entry.path()).is_ok() {
            removed += 1;
        }
    }
    if removed > 0 {
        if let Some(log) = log {
            log(&format!(
                "Removed {} unreadable file(s) (locked or protected) from payload.",
                removed
            ));
        }
    }
    removed
}

pub fn file_count(root: &Path) -> usize {
    walkdir::WalkDir::new(root)
        .into_iter()
        .flatten()
        .filter(|e| e.file_type().is_file())
        .count()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sanitizes_names() {
        assert_eq!(sanitize_name("  My:App? "), "MyApp");
        assert_eq!(sanitize_name(""), "Application");
    }

    #[test]
    fn strips_app_suffixes() {
        assert_eq!(
            app_name_from_file(Path::new(r"C:\x\DeckCraft_packed_1.exe")),
            "DeckCraft"
        );
    }
}
