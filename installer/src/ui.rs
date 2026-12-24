//! Native dialogs and progress UI.

use std::path::{Path, PathBuf};

use windows::core::{HSTRING, PCWSTR};
use windows::Win32::Foundation::{BOOL, HINSTANCE, HWND, LPARAM, WPARAM};
use windows::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, CoTaskMemFree, CLSCTX_ALL, COINIT_APARTMENTTHREADED,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Shell::{
    IProgressDialog, SHBrowseForFolderW, SHGetPathFromIDListW, BFFM_INITIALIZED,
    BFFM_SETSELECTIONW, BIF_NEWDIALOGSTYLE, BIF_RETURNONLYFSDIRS, BROWSEINFOW, PROGDLG_NORMAL,
};
use windows::Win32::UI::WindowsAndMessaging::{
    DialogBoxIndirectParamW, EndDialog, MessageBoxW, SendMessageW, BS_DEFPUSHBUTTON, BS_PUSHBUTTON,
    DLGTEMPLATE, DS_CENTER, DS_MODALFRAME, DS_SETFONT, IDCANCEL, IDOK, IDYES, MB_DEFBUTTON2,
    MB_ICONERROR, MB_ICONINFORMATION, MB_ICONQUESTION, MB_ICONWARNING, MB_OK, MB_YESNO, WM_CLOSE,
    WM_COMMAND, WM_INITDIALOG, WS_CAPTION, WS_CHILD, WS_POPUP, WS_SYSMENU, WS_TABSTOP, WS_VISIBLE,
};

const CLSID_PROGRESS_DIALOG: windows::core::GUID =
    windows::core::GUID::from_u128(0xF8383852_FCD3_11d1_A6B9_006097DF5BD4);

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(std::iter::once(0)).collect()
}

pub fn com_init() {
    unsafe {
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
    }
}

fn message(
    text: &str,
    caption: &str,
    style: windows::Win32::UI::WindowsAndMessaging::MESSAGEBOX_STYLE,
) -> i32 {
    let t = wide(text);
    let c = wide(caption);
    unsafe {
        MessageBoxW(
            HWND::default(),
            PCWSTR(t.as_ptr()),
            PCWSTR(c.as_ptr()),
            style,
        )
        .0
    }
}

pub fn info(text: &str) {
    message(text, "PUSA Setup", MB_OK | MB_ICONINFORMATION);
}

pub fn error(text: &str) {
    message(text, "PUSA Setup", MB_OK | MB_ICONERROR);
}

pub fn confirm(text: &str) -> bool {
    message(text, "PUSA Setup", MB_YESNO | MB_ICONQUESTION) == IDYES.0
}

/// Confirmation whose default button is No, for risky choices such as
/// restoring an older version over a newer installation.
pub fn confirm_default_no(text: &str) -> bool {
    message(
        text,
        "PUSA Setup",
        MB_YESNO | MB_ICONWARNING | MB_DEFBUTTON2,
    ) == IDYES.0
}

/// Result of the install-location confirmation dialog.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum LocationChoice {
    Default,
    Change,
    Cancel,
}

const CHOOSE_LOCATION_ID: i32 = 1001;

fn align4(data: &mut Vec<u8>) {
    while data.len() % 4 != 0 {
        data.push(0);
    }
}

fn push_u16(data: &mut Vec<u8>, value: u16) {
    data.extend_from_slice(&value.to_le_bytes());
}

fn push_u32(data: &mut Vec<u8>, value: u32) {
    data.extend_from_slice(&value.to_le_bytes());
}

fn push_wstr(data: &mut Vec<u8>, text: &str) {
    for unit in text.encode_utf16() {
        push_u16(data, unit);
    }
    push_u16(data, 0);
}

#[allow(clippy::too_many_arguments)]
fn add_dialog_item(
    data: &mut Vec<u8>,
    class_atom: u16,
    style: u32,
    x: i16,
    y: i16,
    cx: i16,
    cy: i16,
    id: u32,
    text: &str,
) {
    // DLGITEMTEMPLATEEX entries must start on a DWORD boundary.
    align4(data);
    push_u32(data, 0); // help ID
    push_u32(data, 0); // extended style
    push_u32(data, style);
    for value in [x, y, cx, cy] {
        push_u16(data, value as u16);
    }
    push_u32(data, id);
    push_u16(data, 0xFFFF); // next word is a predefined class atom
    push_u16(data, class_atom);
    push_wstr(data, text);
    push_u16(data, 0); // no creation data
}

/// Build an in-memory `DLGTEMPLATEEX`: one wrapped text label, an OK button,
/// a "choose another location" button and Cancel.
fn location_dialog_template(title: &str, content: &str) -> Vec<u8> {
    let mut data = Vec::new();

    push_u16(&mut data, 1); // dlgVer
    push_u16(&mut data, 0xFFFF); // signature
    push_u32(&mut data, 0); // help ID
    push_u32(&mut data, 0); // extended style
    let style =
        (DS_SETFONT | DS_MODALFRAME | DS_CENTER) as u32 | WS_POPUP.0 | WS_CAPTION.0 | WS_SYSMENU.0;
    push_u32(&mut data, style);
    push_u16(&mut data, 4); // item count
    for value in [0i16, 0, 360, 120] {
        push_u16(&mut data, value as u16);
    }
    push_u16(&mut data, 0); // no menu
    push_u16(&mut data, 0); // default dialog class
    push_wstr(&mut data, title);

    // DS_SETFONT: 9 pt Segoe UI.
    push_u16(&mut data, 9);
    push_u16(&mut data, 400);
    data.push(0); // not italic
    data.push(1); // DEFAULT_CHARSET
    push_wstr(&mut data, "Segoe UI");

    let static_style = WS_CHILD.0 | WS_VISIBLE.0;
    let button_style = WS_CHILD.0 | WS_VISIBLE.0 | WS_TABSTOP.0 | BS_PUSHBUTTON as u32;
    let default_style = WS_CHILD.0 | WS_VISIBLE.0 | WS_TABSTOP.0 | BS_DEFPUSHBUTTON as u32;

    // STATIC class atom 0x0082, BUTTON class atom 0x0080.
    add_dialog_item(&mut data, 0x0082, static_style, 10, 10, 340, 64, 0, content);
    add_dialog_item(
        &mut data,
        0x0080,
        button_style,
        160,
        96,
        44,
        14,
        IDCANCEL.0 as u32,
        "Cancel",
    );
    add_dialog_item(
        &mut data,
        0x0080,
        button_style,
        208,
        96,
        104,
        14,
        CHOOSE_LOCATION_ID as u32,
        "Choose different location...",
    );
    add_dialog_item(
        &mut data,
        0x0080,
        default_style,
        316,
        96,
        40,
        14,
        IDOK.0 as u32,
        "OK",
    );
    data
}

unsafe extern "system" fn location_dialog_proc(
    hwnd: HWND,
    message: u32,
    wparam: WPARAM,
    _lparam: LPARAM,
) -> isize {
    match message {
        WM_INITDIALOG => 1,
        WM_COMMAND => {
            let id = (wparam.0 & 0xFFFF) as i32;
            if id == IDOK.0 {
                let _ = EndDialog(hwnd, IDOK.0 as isize);
                1
            } else if id == IDCANCEL.0 {
                let _ = EndDialog(hwnd, IDCANCEL.0 as isize);
                1
            } else if id == CHOOSE_LOCATION_ID {
                let _ = EndDialog(hwnd, CHOOSE_LOCATION_ID as isize);
                1
            } else {
                0
            }
        }
        WM_CLOSE => {
            let _ = EndDialog(hwnd, IDCANCEL.0 as isize);
            1
        }
        _ => 0,
    }
}

/// Ask whether the default install folder is acceptable. `OK` is the default
/// button, so pressing Enter installs there; the middle button opens the folder
/// picker instead.
pub fn choose_install_location(
    app_name: &str,
    default_dir: &Path,
) -> Result<LocationChoice, String> {
    let title = format!("Install {}", app_name);
    let content = format!(
        "Install {} to this location?\r\n\r\n{}\r\n\r\nPress OK to install here, or choose a different location.",
        app_name,
        default_dir.display()
    );
    let template = location_dialog_template(&title, &content);
    let module = unsafe { GetModuleHandleW(PCWSTR::null()) }
        .map_err(|e| format!("Cannot get the setup module handle: {}", e))?;

    let result = unsafe {
        DialogBoxIndirectParamW(
            HINSTANCE(module.0),
            template.as_ptr() as *const DLGTEMPLATE,
            HWND::default(),
            Some(location_dialog_proc),
            LPARAM(0),
        )
    };
    if result == -1 {
        return Err("Cannot show the install location dialog.".to_string());
    }
    Ok(match result as i32 {
        value if value == IDOK.0 => LocationChoice::Default,
        value if value == CHOOSE_LOCATION_ID => LocationChoice::Change,
        _ => LocationChoice::Cancel,
    })
}

pub struct Progress {
    dialog: Option<IProgressDialog>,
}

impl Progress {
    pub fn start(title: &str, silent: bool) -> Self {
        let dialog = if silent {
            None
        } else {
            unsafe {
                CoCreateInstance(&CLSID_PROGRESS_DIALOG, None, CLSCTX_ALL)
                    .ok()
                    .filter(|d: &IProgressDialog| {
                        d.SetTitle(&HSTRING::from(title)).is_ok()
                            && d.StartProgressDialog(HWND::default(), None, PROGDLG_NORMAL, None)
                                .is_ok()
                    })
            }
        };
        Self { dialog }
    }

    pub fn set_line(&self, text: &str) {
        if let Some(d) = &self.dialog {
            unsafe {
                let _ = d.SetLine(1, &HSTRING::from(text), BOOL(0), None);
            }
        }
    }

    pub fn set_total(&self, total: u64) {
        self.set_done(0, total);
    }

    pub fn set_done(&self, done: u64, total: u64) {
        if let Some(d) = &self.dialog {
            unsafe {
                let _ = d.SetProgress64(done, total.max(1));
            }
        }
    }

    pub fn finish(&self) {
        if let Some(d) = &self.dialog {
            unsafe {
                let _ = d.StopProgressDialog();
            }
        }
    }
}

struct BrowseState {
    path: Vec<u16>,
}

unsafe extern "system" fn browse_callback(
    hwnd: HWND,
    message: u32,
    _lparam: LPARAM,
    data: LPARAM,
) -> i32 {
    if message == BFFM_INITIALIZED && data.0 != 0 {
        let state = &*(data.0 as *const BrowseState);
        if !state.path.is_empty() {
            SendMessageW(
                hwnd,
                BFFM_SETSELECTIONW,
                WPARAM(1),
                LPARAM(state.path.as_ptr() as isize),
            );
        }
    }
    0
}

/// Show the native folder picker. Returns `None` when the user cancels.
///
/// Uses `SHBrowseForFolderW` rather than `IFileDialog`: the COM picker is
/// known to fault inside `comdlg32.dll` on some Windows 11 configurations.
pub fn pick_folder(start: &PathBuf, title: &str) -> Result<Option<PathBuf>, String> {
    let title_w = wide(title);
    let mut display = [0u16; 260];
    let mut state = BrowseState {
        path: wide(&start.to_string_lossy()),
    };
    let info = BROWSEINFOW {
        hwndOwner: HWND::default(),
        pidlRoot: std::ptr::null_mut(),
        pszDisplayName: windows::core::PWSTR(display.as_mut_ptr()),
        lpszTitle: PCWSTR(title_w.as_ptr()),
        ulFlags: BIF_RETURNONLYFSDIRS | BIF_NEWDIALOGSTYLE,
        lpfn: Some(browse_callback),
        lParam: LPARAM(&mut state as *mut _ as isize),
        iImage: 0,
    };

    unsafe {
        let pidl = SHBrowseForFolderW(&info);
        if pidl.is_null() {
            return Ok(None);
        }
        let mut buffer = [0u16; 260];
        let ok = SHGetPathFromIDListW(pidl, &mut buffer).as_bool();
        CoTaskMemFree(Some(pidl as *const core::ffi::c_void));
        if !ok {
            return Ok(None);
        }
        let len = buffer.iter().position(|&c| c == 0).unwrap_or(0);
        let text = String::from_utf16_lossy(&buffer[..len]);
        if text.is_empty() {
            Ok(Some(start.clone()))
        } else {
            Ok(Some(PathBuf::from(text)))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::core::PCWSTR;
    use windows::Win32::Foundation::{LPARAM, WPARAM};
    use windows::Win32::UI::WindowsAndMessaging::{FindWindowW, PostMessageW, WM_CLOSE};

    #[test]
    #[ignore = "interactive UI smoke test"]
    fn progress_dialog_smoke() {
        com_init();
        let p = Progress::start("PUSA UI test", false);
        p.set_line("Testing the progress dialog...");
        p.set_total(10);
        for i in 0..10 {
            p.set_done(i + 1, 10);
            std::thread::sleep(std::time::Duration::from_millis(30));
        }
        p.finish();
    }

    #[test]
    #[ignore = "interactive UI repro"]
    fn folder_picker_ok_default() {
        com_init();
        std::thread::spawn(|| {
            std::thread::sleep(std::time::Duration::from_millis(2000));
            unsafe {
                if let Ok(hwnd) = FindWindowW(&HSTRING::from("#32770"), PCWSTR::null()) {
                    // WM_COMMAND / IDOK: press the dialog's default button.
                    let _ = SendMessageW(hwnd, 0x0111, WPARAM(1), LPARAM(0));
                }
            }
        });
        let result = pick_folder(
            &PathBuf::from(r"C:\Program Files\FileZilla FTP Client"),
            "PUSA picker repro",
        );
        println!("PICKER RESULT: {result:?}");
        assert!(result.is_ok(), "picker failed: {:?}", result.err());
    }

    #[test]
    #[ignore = "interactive UI smoke test"]
    fn folder_picker_smoke() {
        com_init();
        std::thread::spawn(|| {
            std::thread::sleep(std::time::Duration::from_millis(1500));
            unsafe {
                if let Ok(hwnd) = FindWindowW(&HSTRING::from("#32770"), PCWSTR::null()) {
                    let _ = PostMessageW(hwnd, WM_CLOSE, WPARAM(0), LPARAM(0));
                }
            }
        });
        let result = pick_folder(&PathBuf::from("C:\\"), "PUSA picker test");
        assert!(result.is_ok(), "picker failed: {:?}", result.err());
    }

    #[test]
    #[ignore = "interactive UI smoke test"]
    fn location_dialog_ok_returns_default() {
        com_init();
        std::thread::spawn(|| {
            std::thread::sleep(std::time::Duration::from_millis(1500));
            unsafe {
                if let Ok(hwnd) = FindWindowW(&HSTRING::from("#32770"), PCWSTR::null()) {
                    if let Ok(button) =
                        windows::Win32::UI::WindowsAndMessaging::GetDlgItem(hwnd, IDOK.0)
                    {
                        SendMessageW(
                            button,
                            windows::Win32::UI::WindowsAndMessaging::BM_CLICK,
                            WPARAM(0),
                            LPARAM(0),
                        );
                    }
                }
            }
        });
        let choice = choose_install_location(
            "PUSA Dialog Test",
            std::path::Path::new(r"C:\Program Files\PUSA Dialog Test"),
        )
        .expect("location dialog failed");
        println!("LOCATION CHOICE: {:?}", choice);
        assert_eq!(choice, LocationChoice::Default);
    }
}
