// SPDX-License-Identifier: AGPL-3.0-or-later
//! In-process readings for the two status commands the dashboard polls every
//! few seconds. Each is one service state and one registry value, so starting
//! a PowerShell host for it cost far more than the reading itself.
//!
//! They mirror `Get-DefenderStatus` and `Get-UpdateStatus` in
//! `scripts/modules/tweaks/system.ps1`. Keep the two in step: like the
//! scripts, an unreadable service or key counts as "not running" or "absent".

use serde_json::{json, Value};

const DEFENDER_SERVICE: &str = "WinDefend";
const DEFENDER_REALTIME_POLICY_KEY: &str =
    r"SOFTWARE\Policies\Microsoft\Windows Defender\Real-Time Protection";
const DEFENDER_REALTIME_POLICY_VALUE: &str = "DisableRealtimeMonitoring";
const UPDATE_SERVICE: &str = "wuauserv";
const UPDATE_PAUSE_KEY: &str = r"SOFTWARE\Microsoft\WindowsUpdate\UX\Settings";
const UPDATE_PAUSE_VALUE: &str = "PauseUpdatesExpiryTime";

/// A registry value as the scripts would see it.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum PolicyValue {
    Number(u64),
    Text(String),
    Other,
}

/// Returns the reading for a status command handled in-process.
pub(crate) fn read(command: &str) -> Option<Value> {
    match command {
        "Get-DefenderStatus" => Some(defender_status(
            service_is_running(DEFENDER_SERVICE),
            machine_value(DEFENDER_REALTIME_POLICY_KEY, DEFENDER_REALTIME_POLICY_VALUE),
        )),
        "Get-UpdateStatus" => Some(update_status(
            service_is_running(UPDATE_SERVICE),
            machine_value(UPDATE_PAUSE_KEY, UPDATE_PAUSE_VALUE),
        )),
        _ => None,
    }
}

/// Real-time protection needs a running engine; only then does policy matter.
/// A policy value other than 1, or no value, leaves it enabled.
fn defender_status(service_running: bool, realtime_policy: Option<PolicyValue>) -> Value {
    let disabled_by_policy = match realtime_policy {
        Some(PolicyValue::Number(value)) => value == 1,
        Some(PolicyValue::Text(value)) => value.trim() == "1",
        Some(PolicyValue::Other) | None => false,
    };
    json!({
        "serviceRunning": service_running,
        "realtimeEnabled": service_running && !disabled_by_policy,
    })
}

/// Updates are paused whenever Windows holds a pause expiry, whatever it says.
fn update_status(service_running: bool, pause_expiry: Option<PolicyValue>) -> Value {
    let paused_until = match &pause_expiry {
        Some(PolicyValue::Text(value)) => Value::String(value.clone()),
        Some(PolicyValue::Number(value)) => json!(value),
        Some(PolicyValue::Other) | None => Value::Null,
    };
    json!({
        "serviceRunning": service_running,
        "paused": pause_expiry.is_some(),
        "pausedUntil": paused_until,
    })
}

#[cfg(windows)]
fn service_is_running(name: &str) -> bool {
    use std::{ffi::c_void, mem::size_of, ptr};
    use windows_sys::Win32::System::Services::{
        CloseServiceHandle, OpenSCManagerW, OpenServiceW, QueryServiceStatusEx,
        SC_MANAGER_CONNECT, SC_STATUS_PROCESS_INFO, SERVICE_QUERY_STATUS, SERVICE_RUNNING,
        SERVICE_STATUS_PROCESS,
    };
    struct Handle(*mut c_void);
    impl Drop for Handle {
        fn drop(&mut self) {
            if !self.0.is_null() {
                unsafe { CloseServiceHandle(self.0) };
            }
        }
    }
    let manager = Handle(unsafe { OpenSCManagerW(ptr::null(), ptr::null(), SC_MANAGER_CONNECT) });
    if manager.0.is_null() {
        return false;
    }
    let wide: Vec<u16> = name.encode_utf16().chain(std::iter::once(0)).collect();
    let service = Handle(unsafe { OpenServiceW(manager.0, wide.as_ptr(), SERVICE_QUERY_STATUS) });
    if service.0.is_null() {
        return false;
    }
    let mut state = SERVICE_STATUS_PROCESS::default();
    let mut needed = 0;
    let queried = unsafe {
        QueryServiceStatusEx(
            service.0,
            SC_STATUS_PROCESS_INFO,
            (&mut state as *mut SERVICE_STATUS_PROCESS).cast(),
            size_of::<SERVICE_STATUS_PROCESS>() as u32,
            &mut needed,
        )
    };
    queried != 0 && state.dwCurrentState == SERVICE_RUNNING
}

#[cfg(windows)]
fn machine_value(key: &str, name: &str) -> Option<PolicyValue> {
    use winreg::enums::{HKEY_LOCAL_MACHINE, KEY_READ, REG_DWORD, REG_EXPAND_SZ, REG_QWORD, REG_SZ};
    use winreg::RegKey;
    let key = RegKey::predef(HKEY_LOCAL_MACHINE)
        .open_subkey_with_flags(key, KEY_READ)
        .ok()?;
    let raw = key.get_raw_value(name).ok()?;
    Some(match raw.vtype {
        REG_DWORD => key
            .get_value::<u32, _>(name)
            .map(|value| PolicyValue::Number(u64::from(value)))
            .unwrap_or(PolicyValue::Other),
        REG_QWORD => key
            .get_value::<u64, _>(name)
            .map(PolicyValue::Number)
            .unwrap_or(PolicyValue::Other),
        REG_SZ | REG_EXPAND_SZ => key
            .get_value::<String, _>(name)
            .map(PolicyValue::Text)
            .unwrap_or(PolicyValue::Other),
        _ => PolicyValue::Other,
    })
}

#[cfg(not(windows))]
fn service_is_running(_name: &str) -> bool {
    false
}

#[cfg(not(windows))]
fn machine_value(_key: &str, _name: &str) -> Option<PolicyValue> {
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn realtime_protection_needs_a_running_engine() {
        assert_eq!(
            defender_status(false, None),
            json!({ "serviceRunning": false, "realtimeEnabled": false })
        );
        assert_eq!(
            defender_status(true, None),
            json!({ "serviceRunning": true, "realtimeEnabled": true })
        );
    }

    #[test]
    fn only_a_policy_value_of_one_disables_realtime_protection() {
        for disabled in [PolicyValue::Number(1), PolicyValue::Text("1".into())] {
            assert_eq!(defender_status(true, Some(disabled))["realtimeEnabled"], false);
        }
        for enabled in [
            PolicyValue::Number(0),
            PolicyValue::Number(2),
            PolicyValue::Text("0".into()),
            PolicyValue::Other,
        ] {
            assert_eq!(defender_status(true, Some(enabled))["realtimeEnabled"], true);
        }
    }

    #[test]
    fn a_stored_pause_expiry_means_updates_are_paused() {
        assert_eq!(
            update_status(true, None),
            json!({ "serviceRunning": true, "paused": false, "pausedUntil": null })
        );
        assert_eq!(
            update_status(false, Some(PolicyValue::Text("2027-01-05T08:00:00Z".into()))),
            json!({ "serviceRunning": false, "paused": true, "pausedUntil": "2027-01-05T08:00:00Z" })
        );
        // The script reports a pause for an empty value too, and returns it as is.
        let empty = update_status(true, Some(PolicyValue::Text(String::new())));
        assert_eq!(empty["paused"], true);
        assert_eq!(empty["pausedUntil"], "");
    }

    #[test]
    fn other_commands_are_left_to_the_script_host() {
        assert!(read("Get-HardeningStatus").is_none());
        assert!(read("Enable-WindowsUpdate").is_none());
    }

    /// Compares both readings with the scripts they replace on this machine.
    #[cfg(windows)]
    #[test]
    #[ignore = "starts Windows PowerShell; run on demand to confirm parity"]
    fn native_readings_match_the_scripts_on_this_machine() {
        use std::os::windows::process::CommandExt;
        let module = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("scripts")
            .join("modules")
            .join("tweaks")
            .join("system.ps1");
        for command in ["Get-DefenderStatus", "Get-UpdateStatus"] {
            // ps-quoting: allow(test only: this crate's own script path and literal command names)
            let script = format!(
                "$source = [IO.File]::ReadAllText('{}', [Text.UTF8Encoding]::new($false)); \
                 $ast = [System.Management.Automation.Language.Parser]::ParseInput($source, [ref]$null, [ref]$null); \
                 $definition = $ast.Find({{ param($node) $node -is [System.Management.Automation.Language.FunctionDefinitionAst] -and $node.Name -eq '{command}' }}, $false); \
                 . ([scriptblock]::Create($definition.Extent.Text)); \
                 {command} | ConvertTo-Json -Compress",
                module.display()
            );
            let output = std::process::Command::new("powershell")
                .args(["-NoProfile", "-NonInteractive", "-Command", &script])
                .creation_flags(0x0800_0000)
                .output()
                .expect("run the reference script");
            let expected: Value =
                serde_json::from_slice(&output.stdout).expect("reference script JSON");
            assert_eq!(read(command), Some(expected), "{command}");
        }
    }
}
