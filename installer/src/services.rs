//! Windows service and driver registration through the SCM API.

use std::ffi::OsStr;
use std::fs;
use std::os::windows::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::ptr::null_mut;

use pusa_shared::{Manifest, ServiceData};
use winapi::shared::minwindef::DWORD;
use winapi::um::winnt::{
    DELETE, SERVICE_AUTO_START, SERVICE_ERROR_NORMAL, SERVICE_KERNEL_DRIVER,
    SERVICE_WIN32_OWN_PROCESS,
};
use winapi::um::winsvc::*;
use winreg::enums::{HKEY_LOCAL_MACHINE, KEY_WRITE, REG_BINARY};
use winreg::{RegKey, RegValue};

fn wide(text: &str) -> Vec<u16> {
    OsStr::new(text).encode_wide().chain(Some(0)).collect()
}

fn service_key(name: &str) -> String {
    format!(r"SYSTEM\CurrentControlSet\Services\{}", name)
}

fn existing(scm: SC_HANDLE, name: &str) -> Option<SC_HANDLE> {
    let name = wide(name);
    let handle = unsafe {
        OpenServiceW(
            scm,
            name.as_ptr(),
            SERVICE_STOP | SERVICE_QUERY_STATUS | DELETE,
        )
    };
    if handle.is_null() {
        None
    } else {
        Some(handle)
    }
}

fn stop_and_delete(scm: SC_HANDLE, name: &str) {
    if let Some(handle) = existing(scm, name) {
        unsafe {
            let mut status: SERVICE_STATUS = std::mem::zeroed();
            ControlService(handle, SERVICE_CONTROL_STOP, &mut status);
            DeleteService(handle);
            CloseServiceHandle(handle);
        }
    }
}

fn driver_file(service: &ServiceData) -> String {
    if !service.file.is_empty() {
        return service.file.clone();
    }
    Path::new(&service.image_rel.replace('/', "\\"))
        .file_name()
        .map(|s| s.to_string_lossy().to_string())
        .unwrap_or_default()
}

fn copy_drivers(manifest: &Manifest, dir: &Path) -> Vec<String> {
    let sysroot = std::env::var("SystemRoot").unwrap_or_else(|_| r"C:\Windows".to_string());
    let target_dir = Path::new(&sysroot).join("System32").join("drivers");
    let mut copied = Vec::new();
    for driver in &manifest.drivers {
        let src = dir.join("_pusa").join("drivers").join(&driver.file);
        if !src.is_file() {
            continue;
        }
        let dst = target_dir.join(&driver.file);
        match fs::copy(&src, &dst) {
            Ok(_) => copied.push(driver.file.clone()),
            Err(_) => {}
        }
    }
    copied
}

pub fn install(manifest: &Manifest, dir: &Path) -> Result<(), String> {
    let copied = copy_drivers(manifest, dir);
    if manifest.services.is_empty() {
        return Ok(());
    }

    unsafe {
        let scm = OpenSCManagerW(null_mut(), null_mut(), SC_MANAGER_ALL_ACCESS);
        if scm.is_null() {
            return Err(
                "Cannot open the Service Control Manager (administrator rights are required)."
                    .to_string(),
            );
        }

        let mut failures = 0usize;
        for service in &manifest.services {
            let name = wide(&service.name);
            let display = wide(if service.display_name.is_empty() {
                &service.name
            } else {
                &service.display_name
            });
            stop_and_delete(scm, &service.name);

            let is_driver = service.driver || matches!(service.service_type, Some(1) | Some(2));
            let file = driver_file(service);
            let mut image = if is_driver {
                let sysroot =
                    std::env::var("SystemRoot").unwrap_or_else(|_| r"C:\Windows".to_string());
                let path = PathBuf::from(sysroot)
                    .join("System32")
                    .join("drivers")
                    .join(&file);
                format!("\"{}\"", path.display())
            } else {
                let rel = service.image_rel.replace('/', "\\");
                format!("\"{}\"", dir.join(rel).display())
            };
            if !service.args.trim().is_empty() {
                image.push(' ');
                image.push_str(&service.args);
            }
            let image_wide = wide(&image);

            let group_wide = if service.group.trim().is_empty() {
                None
            } else {
                Some(wide(&service.group))
            };
            let account_wide = if service.object_name.trim().is_empty()
                || service.object_name.eq_ignore_ascii_case("LocalSystem")
            {
                None
            } else {
                Some(wide(&service.object_name))
            };

            let mut depend = Vec::<u16>::new();
            for dep in service.depend.iter().filter(|d| !d.trim().is_empty()) {
                depend.extend(OsStr::new(dep).encode_wide());
                depend.push(0);
            }
            if !depend.is_empty() {
                depend.push(0);
            }

            let service_type: DWORD = service.service_type.unwrap_or(if is_driver {
                SERVICE_KERNEL_DRIVER
            } else {
                SERVICE_WIN32_OWN_PROCESS
            });
            let start: DWORD = service.start.unwrap_or(SERVICE_AUTO_START);
            let error: DWORD = service.error_control.unwrap_or(SERVICE_ERROR_NORMAL);

            let handle = CreateServiceW(
                scm,
                name.as_ptr(),
                display.as_ptr(),
                SERVICE_ALL_ACCESS,
                service_type,
                start,
                error,
                image_wide.as_ptr(),
                group_wide.as_ref().map_or(null_mut(), |g| g.as_ptr()),
                null_mut(),
                if depend.is_empty() {
                    null_mut()
                } else {
                    depend.as_ptr()
                },
                account_wide.as_ref().map_or(null_mut(), |a| a.as_ptr()),
                null_mut(),
            );

            if handle.is_null() {
                failures += 1;
                continue;
            }

            write_extra_values(service, dir);

            if !is_driver {
                StartServiceW(handle, 0, null_mut());
            }
            CloseServiceHandle(handle);
        }

        CloseServiceHandle(scm);
        if failures > 0 && failures == manifest.services.len() {
            return Err("The application services could not be created.".to_string());
        }
    }
    let _ = copied;
    Ok(())
}

fn write_extra_values(service: &ServiceData, _dir: &Path) {
    let Ok((key, _)) = RegKey::predef(HKEY_LOCAL_MACHINE)
        .create_subkey_with_flags(service_key(&service.name), KEY_WRITE)
    else {
        return;
    };
    if !service.description.trim().is_empty() {
        let _ = key.set_value("Description", &service.description);
    }
    for (name, value) in [
        ("DelayedAutostart", service.delayed),
        ("ServiceSidType", service.sid_type),
        ("FailureActionsOnNonCrashFailures", service.failure_flag),
    ] {
        if let Some(value) = value {
            let _ = key.set_value(name, &value);
        }
    }
    if !service.failure_actions.is_empty() {
        let raw = RegValue {
            bytes: std::borrow::Cow::Borrowed(service.failure_actions.as_slice()),
            vtype: REG_BINARY,
        };
        let _ = key.set_raw_value("FailureActions", &raw);
    }
    let privileges: Vec<String> = service
        .privileges
        .iter()
        .filter(|p| !p.trim().is_empty())
        .cloned()
        .collect();
    if !privileges.is_empty() {
        let _ = key.set_value("RequiredPrivileges", &privileges);
    }
}

pub fn uninstall(manifest: &Manifest) {
    unsafe {
        let scm = OpenSCManagerW(null_mut(), null_mut(), SC_MANAGER_ALL_ACCESS);
        if !scm.is_null() {
            for service in &manifest.services {
                stop_and_delete(scm, &service.name);
            }
            CloseServiceHandle(scm);
        }
    }

    let sysroot = std::env::var("SystemRoot").unwrap_or_else(|_| r"C:\Windows".to_string());
    for driver in &manifest.drivers {
        let _ = fs::remove_file(
            PathBuf::from(&sysroot)
                .join("System32")
                .join("drivers")
                .join(&driver.file),
        );
    }
}
