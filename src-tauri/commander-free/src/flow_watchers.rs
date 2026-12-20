// SPDX-License-Identifier: AGPL-3.0-or-later
//! The PowerShell host and OS watchers behind flow triggers and shell actions.

use std::ffi::c_void;
use std::process::Stdio;
use tokio::io::AsyncWriteExt;
use tokio::sync::mpsc;
use windows_sys::core::GUID;

/// Compiles all of stdin and runs it as one script. `-Command -` instead reads it
/// like typed input and silently drops a multi-line statement that no blank line
/// closes. The appended line keeps a failing last statement a failing exit code.
const WHOLE_SCRIPT_BOOTSTRAP: &str = concat!(
    "$wcSource = [IO.StreamReader]::new([Console]::OpenStandardInput(), ",
    "[Text.UTF8Encoding]::new($false)).ReadToEnd(); ",
    ". ([scriptblock]::Create($wcSource + [char]10 + 'if (-not $?) { exit 1 }'))"
);

fn whole_script_command() -> tokio::process::Command {
    let mut command = tokio::process::Command::new("powershell.exe");
    command
        .kill_on_drop(true)
        .args([
            "-NoProfile",
            "-NonInteractive",
            "-Command",
            WHOLE_SCRIPT_BOOTSTRAP,
        ])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .creation_flags(0x08000000); // CREATE_NO_WINDOW
    command
}

async fn send_script(child: &mut tokio::process::Child, script: &str) -> Result<(), String> {
    child
        .stdin
        .take()
        .ok_or("PowerShell has no input pipe")?
        .write_all(script.as_bytes())
        .await
        .map_err(|e| format!("Failed to send the script to PowerShell: {e}"))
}

/// Run a flow's shell action to completion.
pub(super) async fn run_shell_script(script: &str) -> Result<(), String> {
    let mut child = whole_script_command()
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| e.to_string())?;
    send_script(&mut child, script).await?;
    let output = child.wait_with_output().await.map_err(|e| e.to_string())?;
    if output.status.success() {
        return Ok(());
    }
    let error = String::from_utf8_lossy(&output.stderr).into_owned();
    Err(if error.trim().is_empty() {
        format!("PowerShell exited with {}", output.status)
    } else {
        error
    })
}

/// A long-running trigger script. Its values arrive in `WC_FLOW_*` variables, so
/// nothing from a flow definition is spliced into PowerShell source.
pub(super) struct Watcher {
    script: &'static str,
    query: String,
    device_name: String,
}

impl Watcher {
    pub(super) async fn spawn(&self) -> Result<tokio::process::Child, String> {
        let mut child = whole_script_command()
            .env("WC_FLOW_QUERY", &self.query)
            .env("WC_FLOW_NAME", &self.device_name)
            .spawn()
            .map_err(|e| e.to_string())?;
        send_script(&mut child, self.script).await?;
        Ok(child)
    }
}

/// A value inside a single-quoted WQL literal.
fn wql_literal(value: &str) -> String {
    value.replace('\\', "\\\\").replace('\'', "\\'")
}

const USB_EVENT_SCRIPT: &str = r#"
$watcher = New-Object System.Management.ManagementEventWatcher($env:WC_FLOW_QUERY)
$watcher.Options.Timeout = [timespan]::MaxValue
while ($true) {
    try {
        $evt = $watcher.WaitForNextEvent()
        $dev = $evt.TargetInstance
        $devId = $dev.DeviceID
        $devName = $dev.Name
        if (-not $env:WC_FLOW_NAME -or $devName -like "*$env:WC_FLOW_NAME*") {
            Write-Output ("FLOW_TRIGGER|" + $devId + "|" + $devName)
            [Console]::Out.Flush()
        }
    } catch {
        if (-not $reported) { Write-Output ("FLOW_ERROR|" + $_.Exception.Message); $reported = $true }
        Start-Sleep -Seconds 1
    }
}
"#;

const USB_DELAY_SCRIPT: &str = r#"
$watcher = New-Object System.Management.ManagementEventWatcher($env:WC_FLOW_QUERY)
$watcher.Options.Timeout = [timespan]::MaxValue
while ($true) {
    try {
        $evt = $watcher.WaitForNextEvent()
        $cls = $evt.__CLASS
        if ($cls -ne '__InstanceCreationEvent' -and $cls -ne '__InstanceDeletionEvent') { continue }
        $dev = $evt.TargetInstance
        $devId = $dev.DeviceID
        $devName = $dev.Name
        if (-not $env:WC_FLOW_NAME -or $devName -like "*$env:WC_FLOW_NAME*") {
            $kind = if ($cls -eq '__InstanceCreationEvent') { 'insert' } else { 'remove' }
            Write-Output ("FLOW_TRIGGER|" + $kind + "|" + $devId + "|" + $devName)
            [Console]::Out.Flush()
        }
    } catch {
        if (-not $reported) { Write-Output ("FLOW_ERROR|" + $_.Exception.Message); $reported = $true }
        Start-Sleep -Seconds 1
    }
}
"#;

/// With a delay, both directions are watched so the opposite event can cancel it.
pub(super) fn usb_watcher(
    mode: &str,
    delay_seconds: u64,
    device_instance_id: Option<&str>,
    device_name: Option<&str>,
) -> Watcher {
    // A blank value from an imported flow is no filter, not "match every device".
    let chosen = |value: Option<&str>| value.filter(|v| !v.trim().is_empty()).map(str::to_string);
    let (device_instance_id, device_name) = (chosen(device_instance_id), chosen(device_name));
    let event = match (delay_seconds, mode) {
        (1.., _) => "__InstanceOperationEvent",
        (0, "insert") => "__InstanceCreationEvent",
        _ => "__InstanceDeletionEvent",
    };
    // With no device chosen at all, stay with USB devices: the class also carries
    // Bluetooth, audio and virtual devices that come and go on their own. A
    // composite device's interfaces (&MI_) are skipped so one unplug fires once.
    // A chosen name may sit on a USBSTOR or HID node, so it is not narrowed.
    let device = match (device_instance_id.as_deref(), device_name.as_deref()) {
        (Some(id), _) => format!(" AND TargetInstance.DeviceID LIKE '%{}%'", wql_literal(id)),
        (None, Some(_)) => String::new(),
        (None, None) => {
            r" AND TargetInstance.DeviceID LIKE 'USB\\%' AND NOT TargetInstance.DeviceID LIKE '%&MI[_]%'"
                .to_string()
        }
    };
    Watcher {
        script: if delay_seconds > 0 {
            USB_DELAY_SCRIPT
        } else {
            USB_EVENT_SCRIPT
        },
        query: format!(
            "SELECT * FROM {event} WITHIN 2 WHERE TargetInstance ISA 'Win32_PnPEntity'{device}"
        ),
        device_name: device_name.unwrap_or_default(),
    }
}

const PROCESS_SCRIPT: &str = r#"
try {
    Register-CimIndicationEvent -Query $env:WC_FLOW_QUERY -SourceIdentifier "ProcWatch" -ErrorAction Stop
} catch {
    Write-Output ("FLOW_ERROR|" + $_.Exception.Message)
    exit 1
}
while ($true) {
    $processEvent = Wait-Event -SourceIdentifier "ProcWatch" -Timeout 86400
    if ($processEvent) {
        Remove-Event -EventIdentifier $processEvent.EventIdentifier
        Write-Output "FLOW_TRIGGER|Process"
        [Console]::Out.Flush()
    }
}
"#;

/// The process trace classes need administrator rights; the script says so if refused.
pub(super) fn process_watcher(process_name: &str, event_type: &str) -> Watcher {
    let class = if event_type == "started" {
        "Win32_ProcessStartTrace"
    } else {
        "Win32_ProcessStopTrace"
    };
    Watcher {
        script: PROCESS_SCRIPT,
        query: format!(
            "SELECT * FROM {class} WHERE ProcessName = '{}'",
            wql_literal(process_name)
        ),
        device_name: String::new(),
    }
}

// The lid switch is read from Windows' own power-setting notification. It fires
// whatever the lid action is, so no power plan is ever changed to watch it.

const GUID_LIDSWITCH_STATE_CHANGE: GUID = GUID::from_u128(0xba3e0f4d_b817_4094_a2d1_d56379e6a0f3);
const DEVICE_NOTIFY_CALLBACK: u32 = 2;
const PBT_POWERSETTINGCHANGE: u32 = 0x8013;

/// `POWERBROADCAST_SETTING` carrying the lid's one `DWORD`: 0 closed, 1 open.
#[repr(C)]
struct LidSetting {
    setting: GUID,
    data_length: u32,
    lid_open: u32,
}

type NotifyRoutine = unsafe extern "system" fn(*const c_void, u32, *const c_void) -> u32;

#[repr(C)]
struct SubscribeParameters {
    callback: NotifyRoutine,
    context: *const c_void,
}

#[link(name = "powrprof")]
extern "system" {
    fn PowerSettingRegisterNotification(
        setting: *const GUID,
        flags: u32,
        recipient: *const SubscribeParameters,
        registration: *mut *mut c_void,
    ) -> u32;
    fn PowerSettingUnregisterNotification(registration: *mut c_void) -> u32;
}

/// # Safety
/// `context` is null or a live `UnboundedSender<bool>`; `setting` is null or a
/// `POWERBROADCAST_SETTING`.
unsafe extern "system" fn on_lid_setting(
    context: *const c_void,
    kind: u32,
    setting: *const c_void,
) -> u32 {
    if kind == PBT_POWERSETTINGCHANGE && !context.is_null() && !setting.is_null() {
        let setting = &*setting.cast::<LidSetting>();
        if setting.data_length >= 4 {
            let sender = &*context.cast::<mpsc::UnboundedSender<bool>>();
            let _ = sender.send(setting.lid_open != 0);
        }
    }
    0
}

/// A lid-switch subscription that ends when dropped.
pub(super) struct LidWatch(usize);

impl LidWatch {
    /// Sends `true` for open and `false` for closed, starting with the current state.
    pub(super) fn register(sender: mpsc::UnboundedSender<bool>) -> Result<Self, String> {
        // Never freed: Windows may still be inside the callback after unregistering,
        // and one sender per flow reload is a few bytes.
        let context: &'static mpsc::UnboundedSender<bool> = Box::leak(Box::new(sender));
        let parameters = SubscribeParameters {
            callback: on_lid_setting,
            context: std::ptr::from_ref(context).cast(),
        };
        let mut registration = std::ptr::null_mut();
        // SAFETY: Windows copies `parameters` during the call; the context is 'static.
        let status = unsafe {
            PowerSettingRegisterNotification(
                &GUID_LIDSWITCH_STATE_CHANGE,
                DEVICE_NOTIFY_CALLBACK,
                &parameters,
                &mut registration,
            )
        };
        if status != 0 {
            return Err(format!(
                "Windows refused the lid notification (error {status})"
            ));
        }
        Ok(Self(registration as usize))
    }
}

impl Drop for LidWatch {
    fn drop(&mut self) {
        // SAFETY: the handle came from a successful registration and is released once.
        unsafe { PowerSettingUnregisterNotification(self.0 as *mut c_void) };
    }
}

/// True only when an open lid closes. Windows reports the current state first,
/// which is not a lid close.
pub(super) fn lid_just_closed(previous: &mut Option<bool>, open: bool) -> bool {
    previous.replace(open) == Some(true) && !open
}

#[cfg(test)]
#[path = "flow_watchers_tests.rs"]
mod tests;
