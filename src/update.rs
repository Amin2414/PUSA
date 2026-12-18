//! Check GitHub for a newer PUSA release and download its setup.
//!
//! The GUI is an ordinary desktop program, so the update path deliberately
//! uses WinHTTP (already part of Windows) instead of pulling in a TLS stack.
//! Only HTTPS URLs from GitHub are accepted; the downloaded setup is the same
//! signed/unsigned file a user would get from the release page.

use std::ffi::OsStr;
use std::fs::{self, File};
use std::io::{BufWriter, Write};
use std::os::windows::ffi::OsStrExt;
use std::path::Path;
use std::ptr;

use serde::Deserialize;
use winapi::shared::minwindef::{DWORD, LPVOID};
use winapi::um::winhttp::{
    WinHttpCloseHandle, WinHttpConnect, WinHttpOpen, WinHttpOpenRequest, WinHttpQueryHeaders,
    WinHttpReadData, WinHttpReceiveResponse, WinHttpSendRequest, WinHttpSetTimeouts, HINTERNET,
    INTERNET_DEFAULT_HTTPS_PORT, WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY, WINHTTP_FLAG_SECURE,
    WINHTTP_QUERY_FLAG_NUMBER, WINHTTP_QUERY_STATUS_CODE,
};

const REPO: &str = "Amin2414/PUSA";
const API_HOST: &str = "api.github.com";
const API_PATH: &str = "/repos/Amin2414/PUSA/releases/latest";
const SETUP_ASSET: &str = "PUSA_Setup.exe";

/// One newer release returned by the GitHub API.
#[derive(Clone, Debug)]
pub struct Release {
    pub version: String,
    pub tag: String,
    pub html_url: String,
    pub setup_url: Option<String>,
}

#[derive(Deserialize)]
struct ApiAsset {
    name: String,
    browser_download_url: String,
}

#[derive(Deserialize)]
struct ApiRelease {
    tag_name: String,
    html_url: String,
    #[serde(default)]
    assets: Vec<ApiAsset>,
}

fn wide(text: &str) -> Vec<u16> {
    OsStr::new(text).encode_wide().chain(Some(0)).collect()
}

fn last_error(context: &str) -> String {
    format!("{}: {}", context, std::io::Error::last_os_error())
}

struct Handle(HINTERNET);

impl Drop for Handle {
    fn drop(&mut self) {
        if !self.0.is_null() {
            unsafe {
                WinHttpCloseHandle(self.0);
            }
        }
    }
}

/// Split an HTTPS URL into the host and the path passed to WinHTTP.
fn split_https(url: &str) -> Result<(String, String), String> {
    let rest = url
        .strip_prefix("https://")
        .ok_or_else(|| "only HTTPS update URLs are supported".to_string())?;
    let (host, path) = match rest.find('/') {
        Some(index) => (&rest[..index], &rest[index..]),
        None => (rest, "/"),
    };
    if host.is_empty() {
        return Err("the update URL has no host".to_string());
    }
    Ok((host.to_string(), path.to_string()))
}

/// An open request together with the session and connection handles it
/// depends on. WinHTTP closes child handles together with their parent, so the
/// two parents must stay alive until the response body has been read.
struct Request {
    handle: Handle,
    _connect: Handle,
    _session: Handle,
}

/// Open a request and return it after the headers have been received. The
/// caller reads the body with `read_response`.
fn request(url: &str, user_agent: &str) -> Result<Request, String> {
    let (host, path) = split_https(url)?;
    let agent = wide(user_agent);
    let session = unsafe {
        WinHttpOpen(
            agent.as_ptr(),
            WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY,
            ptr::null(),
            ptr::null(),
            0,
        )
    };
    let session = Handle(session);
    if session.0.is_null() {
        return Err(last_error("cannot open a WinHTTP session"));
    }
    unsafe {
        WinHttpSetTimeouts(session.0, 10_000, 15_000, 15_000, 30_000);
    }

    let host_w = wide(&host);
    let connect = Handle(unsafe {
        WinHttpConnect(session.0, host_w.as_ptr(), INTERNET_DEFAULT_HTTPS_PORT, 0)
    });
    if connect.0.is_null() {
        return Err(last_error("cannot connect to GitHub"));
    }

    let verb = wide("GET");
    let object = wide(&path);
    let req = Handle(unsafe {
        WinHttpOpenRequest(
            connect.0,
            verb.as_ptr(),
            object.as_ptr(),
            ptr::null(),
            ptr::null(),
            ptr::null_mut(),
            WINHTTP_FLAG_SECURE,
        )
    });
    if req.0.is_null() {
        return Err(last_error("cannot create the update request"));
    }

    // Ask GitHub for the API representation. The user agent is required by
    // the GitHub API and also makes the request identifiable in their logs.
    let headers = wide(&format!(
        "User-Agent: {}\r\nAccept: application/vnd.github+json\r\n",
        user_agent
    ));
    let sent = unsafe {
        WinHttpSendRequest(
            req.0,
            headers.as_ptr(),
            (headers.len() - 1) as DWORD,
            ptr::null_mut(),
            0,
            0,
            0,
        )
    };
    if sent == 0 {
        return Err(last_error("cannot send the update request"));
    }
    if unsafe { WinHttpReceiveResponse(req.0, ptr::null_mut()) } == 0 {
        return Err(last_error("GitHub did not answer the update request"));
    }

    let mut status: DWORD = 0;
    let mut status_len = std::mem::size_of::<DWORD>() as DWORD;
    let queried = unsafe {
        WinHttpQueryHeaders(
            req.0,
            WINHTTP_QUERY_STATUS_CODE | WINHTTP_QUERY_FLAG_NUMBER,
            ptr::null(),
            &mut status as *mut DWORD as LPVOID,
            &mut status_len,
            ptr::null_mut(),
        )
    };
    if queried == 0 {
        return Err(last_error("cannot read the GitHub response status"));
    }
    if status != 200 {
        return Err(format!("GitHub returned HTTP {}", status));
    }
    Ok(Request {
        handle: req,
        _connect: connect,
        _session: session,
    })
}

/// Read the response body in 64 KiB chunks.
fn read_response(
    req: &Request,
    mut sink: impl FnMut(&[u8]) -> Result<(), String>,
) -> Result<(), String> {
    let mut buffer = vec![0u8; 64 * 1024];
    loop {
        let mut read: DWORD = 0;
        let ok = unsafe {
            WinHttpReadData(
                req.handle.0,
                buffer.as_mut_ptr() as LPVOID,
                buffer.len() as DWORD,
                &mut read,
            )
        };
        if ok == 0 {
            return Err(last_error("cannot read the GitHub response"));
        }
        if read == 0 {
            return Ok(());
        }
        sink(&buffer[..read as usize])?;
    }
}

fn https_get(url: &str, user_agent: &str) -> Result<Vec<u8>, String> {
    let req = request(url, user_agent)?;
    let mut body = Vec::new();
    read_response(&req, |chunk| {
        body.extend_from_slice(chunk);
        Ok(())
    })?;
    Ok(body)
}

/// Download a release asset to `dest`, replacing a partial file on failure.
pub fn download(url: &str, dest: &Path) -> Result<u64, String> {
    if let Some(parent) = dest.parent() {
        fs::create_dir_all(parent)
            .map_err(|e| format!("cannot create {}: {}", parent.display(), e))?;
    }
    let req = request(url, &format!("PUSA/{}", env!("CARGO_PKG_VERSION")))?;
    let file =
        File::create(dest).map_err(|e| format!("cannot create {}: {}", dest.display(), e))?;
    let mut out = BufWriter::new(file);
    let mut total: u64 = 0;
    let result = read_response(&req, |chunk| {
        out.write_all(chunk)
            .map_err(|e| format!("cannot write {}: {}", dest.display(), e))?;
        total += chunk.len() as u64;
        Ok(())
    });
    if let Err(e) = result.and_then(|_| {
        out.flush()
            .map_err(|e| format!("cannot finish {}: {}", dest.display(), e))
    }) {
        drop(out);
        let _ = fs::remove_file(dest);
        return Err(e);
    }
    Ok(total)
}

/// Compare dotted version numbers. Missing parts count as zero, so `0.3.18`
/// is newer than `0.3.17` and equal to `0.3.18.0`.
pub fn is_newer(candidate: &str, current: &str) -> bool {
    fn parts(text: &str) -> Vec<u64> {
        text.trim()
            .trim_start_matches(['v', 'V'])
            .split('.')
            .map(|part| {
                part.chars()
                    .take_while(|c| c.is_ascii_digit())
                    .collect::<String>()
                    .parse()
                    .unwrap_or(0)
            })
            .collect()
    }
    let a = parts(candidate);
    let b = parts(current);
    let len = a.len().max(b.len());
    for index in 0..len {
        let left = a.get(index).copied().unwrap_or(0);
        let right = b.get(index).copied().unwrap_or(0);
        if left != right {
            return left > right;
        }
    }
    false
}

fn parse_release(json: &[u8], current: &str) -> Result<Option<Release>, String> {
    let api: ApiRelease = serde_json::from_slice(json)
        .map_err(|e| format!("GitHub returned an invalid release: {}", e))?;
    let version = api
        .tag_name
        .trim()
        .trim_start_matches(['v', 'V'])
        .to_string();
    if version.is_empty() || !is_newer(&version, current) {
        return Ok(None);
    }
    let setup_url = api
        .assets
        .iter()
        .find(|asset| asset.name.eq_ignore_ascii_case(SETUP_ASSET))
        .map(|asset| asset.browser_download_url.clone());
    Ok(Some(Release {
        version,
        tag: api.tag_name,
        html_url: api.html_url,
        setup_url,
    }))
}

/// Return the newest release when it is newer than the running build.
pub fn check_latest() -> Result<Option<Release>, String> {
    let body = https_get(
        &format!("https://{}{}", API_HOST, API_PATH),
        &format!("PUSA/{}", env!("CARGO_PKG_VERSION")),
    )?;
    parse_release(&body, env!("CARGO_PKG_VERSION"))
}

/// Release page for the project, used when an automatic update cannot be
/// installed (for example a portable copy with no uninstaller marker).
pub fn releases_url() -> String {
    format!("https://github.com/{}/releases", REPO)
}

/// Folder that holds a downloaded update setup until it is installed.
pub fn download_dir() -> std::path::PathBuf {
    std::env::temp_dir().join("PUSA-Update")
}

/// Remove setups left in the temp update folder by a finished or abandoned
/// update. Called once at startup; failures are harmless.
pub fn cleanup_downloads() {
    let dir = download_dir();
    if dir.is_dir() {
        let _ = fs::remove_dir_all(&dir);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compares_versions_numerically() {
        assert!(is_newer("0.3.18", "0.3.17"));
        assert!(is_newer("0.4", "0.3.99"));
        assert!(is_newer("v1.0.0", "0.9.9"));
        assert!(!is_newer("0.3.17", "0.3.17"));
        assert!(!is_newer("0.3.17", "0.3.18"));
        assert!(!is_newer("0.3.18", "0.3.18.0"));
    }

    #[test]
    fn splits_https_urls() {
        assert_eq!(
            split_https("https://api.github.com/repos/Amin2414/PUSA/releases/latest").unwrap(),
            (
                "api.github.com".to_string(),
                "/repos/Amin2414/PUSA/releases/latest".to_string()
            )
        );
        assert!(split_https("http://example.com").is_err());
        assert!(split_https("https://").is_err());
    }

    #[test]
    fn finds_the_setup_asset_in_a_release() {
        let json = br#"{
            "tag_name": "v0.3.18",
            "html_url": "https://github.com/Amin2414/PUSA/releases/tag/v0.3.18",
            "assets": [
                {"name": "PUSA-portable-win64.zip", "browser_download_url": "https://example.com/portable.zip"},
                {"name": "PUSA_Setup.exe", "browser_download_url": "https://example.com/PUSA_Setup.exe"}
            ]
        }"#;
        let release = parse_release(json, "0.3.17").unwrap().unwrap();
        assert_eq!(release.version, "0.3.18");
        assert_eq!(
            release.setup_url.as_deref(),
            Some("https://example.com/PUSA_Setup.exe")
        );
        assert!(parse_release(json, "0.3.18").unwrap().is_none());
    }
}
