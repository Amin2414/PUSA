//! Scheduled task restore/remove through the Task Scheduler COM API.

use std::fs;
use std::path::Path;

use pusa_shared::Manifest;
use windows::core::{BSTR, VARIANT};
use windows::Win32::System::Com::{CoCreateInstance, CLSCTX_INPROC_SERVER};
use windows::Win32::System::TaskScheduler::{
    ITaskService, TaskScheduler, TASK_CREATE_OR_UPDATE, TASK_LOGON_NONE,
};

use crate::util;

fn connect() -> Result<ITaskService, String> {
    unsafe {
        let service: ITaskService = CoCreateInstance(&TaskScheduler, None, CLSCTX_INPROC_SERVER)
            .map_err(|e| format!("Task Scheduler unavailable: {}", e))?;
        let empty = VARIANT::default();
        service
            .Connect(&empty, &empty, &empty, &empty)
            .map_err(|e| format!("Task Scheduler connect failed: {}", e))?;
        Ok(service)
    }
}

fn read_xml(path: &Path) -> Option<String> {
    let bytes = fs::read(path).ok()?;
    if bytes.len() >= 2 && bytes[0] == 0xFF && bytes[1] == 0xFE {
        let units: Vec<u16> = bytes[2..]
            .chunks_exact(2)
            .map(|c| u16::from_le_bytes([c[0], c[1]]))
            .collect();
        return Some(String::from_utf16_lossy(&units));
    }
    let text = String::from_utf8_lossy(&bytes).to_string();
    Some(text.trim_start_matches('\u{feff}').to_string())
}

fn folder_path(path: &str) -> String {
    if path.trim().is_empty() {
        "\\".to_string()
    } else {
        path.to_string()
    }
}

pub fn install(manifest: &Manifest, dir: &Path) -> Result<(), String> {
    if manifest.tasks.is_empty() {
        return Ok(());
    }
    let from = manifest.default_install_dir();
    let from = from.to_string_lossy();
    let to = dir.to_string_lossy().to_string();
    let service = connect()?;
    for task in &manifest.tasks {
        let file = dir.join("_pusa").join("tasks").join(&task.file);
        let Some(xml) = read_xml(&file) else {
            continue;
        };
        let xml = util::replace_path_ci(&xml, &from, &to);
        let folder = unsafe { service.GetFolder(&BSTR::from(folder_path(&task.path))) };
        let Ok(folder) = folder else {
            continue;
        };
        let empty = VARIANT::default();
        unsafe {
            let _ = folder.RegisterTask(
                &BSTR::from(task.name.as_str()),
                &BSTR::from(xml.as_str()),
                TASK_CREATE_OR_UPDATE.0,
                &empty,
                &empty,
                TASK_LOGON_NONE,
                &empty,
            );
        }
    }
    Ok(())
}

pub fn uninstall(manifest: &Manifest) {
    if manifest.tasks.is_empty() {
        return;
    }
    let Ok(service) = connect() else {
        return;
    };
    for task in &manifest.tasks {
        let folder = unsafe { service.GetFolder(&BSTR::from(folder_path(&task.path))) };
        let Ok(folder) = folder else {
            continue;
        };
        unsafe {
            let _ = folder.DeleteTask(&BSTR::from(task.name.as_str()), 0);
        }
    }
}
