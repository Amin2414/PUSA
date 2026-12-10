//! Windows Firewall rule restore/remove through the INetFwPolicy2 COM API.

use std::path::Path;

use pusa_shared::{FirewallData, Manifest};
use windows::core::BSTR;
use windows::Win32::Foundation::VARIANT_BOOL;
use windows::Win32::NetworkManagement::WindowsFirewall::{
    INetFwPolicy2, INetFwRule, NetFwPolicy2, NetFwRule, NET_FW_ACTION_ALLOW, NET_FW_ACTION_BLOCK,
    NET_FW_PROFILE2_ALL, NET_FW_PROFILE2_DOMAIN, NET_FW_PROFILE2_PRIVATE, NET_FW_PROFILE2_PUBLIC,
    NET_FW_RULE_DIR_IN, NET_FW_RULE_DIR_OUT,
};
use windows::Win32::System::Com::{CoCreateInstance, CLSCTX_INPROC_SERVER};

fn numeric(text: &str, default: i32) -> i32 {
    text.trim().parse::<i32>().unwrap_or(default)
}

fn is_any(text: &str) -> bool {
    let t = text.trim();
    t.is_empty() || t.eq_ignore_ascii_case("any") || t == "*"
}

fn profiles(text: &str) -> i32 {
    let t = text.trim();
    if t.is_empty() || t.eq_ignore_ascii_case("all") {
        return NET_FW_PROFILE2_ALL.0;
    }
    if let Ok(n) = t.parse::<i32>() {
        return n;
    }
    let mut mask = 0i32;
    for part in t.split(',') {
        let p = part.trim().to_lowercase();
        if p.contains("domain") {
            mask |= NET_FW_PROFILE2_DOMAIN.0;
        }
        if p.contains("private") {
            mask |= NET_FW_PROFILE2_PRIVATE.0;
        }
        if p.contains("public") {
            mask |= NET_FW_PROFILE2_PUBLIC.0;
        }
    }
    if mask == 0 {
        NET_FW_PROFILE2_ALL.0
    } else {
        mask
    }
}

fn enabled(text: &str) -> VARIANT_BOOL {
    if !text.trim().is_empty() && text.trim().eq_ignore_ascii_case("false") {
        VARIANT_BOOL(0)
    } else {
        VARIANT_BOOL(-1)
    }
}

fn full_program(dir: &Path, rule: &FirewallData) -> Option<String> {
    let rel = rule.program_rel.trim().trim_start_matches(['\\', '/']);
    if rel.is_empty() {
        return None;
    }
    Some(
        dir.join(rel.replace('/', "\\"))
            .to_string_lossy()
            .to_string(),
    )
}

pub fn install(manifest: &Manifest, dir: &Path) -> Result<(), String> {
    if manifest.firewall.is_empty() {
        return Ok(());
    }
    unsafe {
        let policy: INetFwPolicy2 = CoCreateInstance(&NetFwPolicy2, None, CLSCTX_INPROC_SERVER)
            .map_err(|e| format!("Windows Firewall unavailable: {}", e))?;
        let rules = policy
            .Rules()
            .map_err(|e| format!("Windows Firewall rules unavailable: {}", e))?;

        for data in &manifest.firewall {
            let rule: INetFwRule = match CoCreateInstance(&NetFwRule, None, CLSCTX_INPROC_SERVER) {
                Ok(r) => r,
                Err(_) => continue,
            };
            let direction = if data.direction.to_lowercase().starts_with("in") {
                NET_FW_RULE_DIR_IN
            } else {
                NET_FW_RULE_DIR_OUT
            };
            let action = if data.action.eq_ignore_ascii_case("Block") {
                NET_FW_ACTION_BLOCK
            } else {
                NET_FW_ACTION_ALLOW
            };
            let _ = rule.SetName(&BSTR::from(data.name.as_str()));
            let _ = rule.SetDirection(direction);
            let _ = rule.SetAction(action);
            let _ = rule.SetEnabled(enabled(&data.enabled));
            let _ = rule.SetProfiles(profiles(&data.profile));

            let protocol = numeric(&data.protocol, 256);
            let _ = rule.SetProtocol(protocol);
            if let Some(program) = full_program(dir, data) {
                let _ = rule.SetApplicationName(&BSTR::from(program));
            }
            if !is_any(&data.local_port) {
                let _ = rule.SetLocalPorts(&BSTR::from(data.local_port.as_str()));
            }
            if !is_any(&data.remote_port) {
                let _ = rule.SetRemotePorts(&BSTR::from(data.remote_port.as_str()));
            }
            let _ = rules.Add(&rule);
        }
    }
    Ok(())
}

pub fn uninstall(manifest: &Manifest) {
    if manifest.firewall.is_empty() {
        return;
    }
    unsafe {
        let Ok(policy) =
            CoCreateInstance::<_, INetFwPolicy2>(&NetFwPolicy2, None, CLSCTX_INPROC_SERVER)
        else {
            return;
        };
        let Ok(rules) = policy.Rules() else {
            return;
        };
        for rule in &manifest.firewall {
            let _ = rules.Remove(&BSTR::from(rule.name.as_str()));
        }
    }
}
