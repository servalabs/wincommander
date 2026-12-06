// SYSTEM-context "unattended session guard" Scheduled Task.
//
// WinCommander's in-app RDP idle/dismount loops live in the WebView, so they
// only run while the GUI process is alive. This task runs the embedded
// `attend-watch.ps1` as SYSTEM on a 1-minute repeating trigger plus
// logoff(23)/disconnect(24) event triggers, so the "dismount local vaults once
// no one is attending" policy is enforced even when the app is closed.
//
// We verified empirically that SYSTEM (session 0) can both SEE and force-
// dismount the user-session VeraCrypt mounts (they land in the global object
// namespace and the VeraCrypt service runs as System), so the mount path needs
// no change — only this independent trigger. Gated on `incoming_dismount_on_empty`
// so it is a no-op for users who have not opted into the feature.
//
// Mirrors `autostart.rs`: a Rust fn emits a `Register-ScheduledTask` script and
// runs it via powershell.exe; idempotent via `-Force`; safe to call on every
// launch (it re-deploys the script + refreshes the configured threshold).

#[path = "task_presence.rs"]
mod task_presence;

#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x08000000;

#[cfg(windows)]
const TASK_NAME: &str = "WinCommander Session Guard";

#[cfg(windows)]
const TASK_DESCRIPTION: &str = "WinCommander Session Guard: dismounts WinCommander vaults after the configured idle time when no one is attending the session (opt-in RDP setting).";

/// Admin/SYSTEM-only folder shared by every WinCommander task. Authenticated
/// users may read task state but cannot create tasks in it.
#[cfg(windows)]
const TASK_FOLDER_SDDL: &str =
    "D:P(A;CI;FA;;;BA)(A;OI;0x1f019f;;;BA)(A;CI;FA;;;SY)(A;OI;0x1f019f;;;SY)(A;OICI;FR;;;AU)(A;OICIIO;FA;;;CO)";

#[cfg(windows)]
const LEGACY_TASK_PATH: &str = r"\System Maintenance\";
#[cfg(windows)]
const LEGACY_TASK_NAME: &str = "SM-SG";

#[cfg(windows)]
fn known_folder(id: &windows_sys::core::GUID) -> Result<std::path::PathBuf, String> {
    use std::os::windows::ffi::OsStringExt;
    use windows_sys::Win32::{System::Com::CoTaskMemFree, UI::Shell::SHGetKnownFolderPath};
    let mut raw = std::ptr::null_mut();
    let result = unsafe { SHGetKnownFolderPath(id, 0, std::ptr::null_mut(), &mut raw) };
    if result != 0 || raw.is_null() {
        if !raw.is_null() {
            unsafe { CoTaskMemFree(raw.cast()) };
        }
        return Err(format!("known folder lookup failed (0x{result:08X})"));
    }
    let mut length = 0;
    unsafe {
        while *raw.add(length) != 0 {
            length += 1;
        }
    }
    let path = std::path::PathBuf::from(unsafe {
        std::ffi::OsString::from_wide(std::slice::from_raw_parts(raw, length))
    });
    unsafe { CoTaskMemFree(raw.cast()) };
    Ok(path)
}

/// Where the embedded watcher is deployed. Resolved through the known-folder
/// API so an inherited `%ProgramData%` can never redirect a SYSTEM script.
#[cfg(windows)]
fn script_path() -> Result<std::path::PathBuf, String> {
    use windows_sys::Win32::UI::Shell::FOLDERID_ProgramData;
    let dir = known_folder(&FOLDERID_ProgramData)?.join(crate::paths::APP_DIR_NAME);
    if !dir.is_dir() {
        // Creates and hardens the directory; it must be the same directory.
        let created = crate::paths::machine_data_dir()?;
        if !created.eq(&dir) {
            return Err("machine data directory does not match the ProgramData known folder".into());
        }
    }
    Ok(dir.join("attend-watch.ps1"))
}

#[cfg(windows)]
fn windows_powershell() -> Result<std::path::PathBuf, String> {
    use windows_sys::Win32::UI::Shell::FOLDERID_System;
    Ok(known_folder(&FOLDERID_System)?.join(r"WindowsPowerShell\v1.0\powershell.exe"))
}

/// Builds the task's argument string. The path is quoted for the Windows
/// command-line parser; a quote can never appear in a valid Windows path, but
/// one is rejected explicitly rather than trusted.
///
/// `-ExecutionPolicy Bypass` stays: the watcher is written from the embedded
/// copy at runtime and is unsigned, so the default policy would refuse it. The
/// file lives in the admin-only machine data directory; execution policy is not
/// a security boundary there.
#[cfg_attr(not(windows), allow(dead_code))]
fn task_arguments(script: &std::path::Path, idle_secs: u64, sign_off: bool) -> Result<String, String> {
    let path = script.to_str().ok_or("script path is not valid Unicode")?;
    if path.contains('"') || path.ends_with('\\') {
        return Err("script path cannot be quoted safely".into());
    }
    Ok(format!(
        "-NonInteractive -NoProfile -ExecutionPolicy Bypass -File \"{path}\" -IdleThresholdSeconds {idle_secs} -SettleSeconds 25 -DismountVaults{}",
        if sign_off { " -SignOffStale" } else { "" }
    ))
}

/// Registration script. Every caller-supplied value arrives through the child
/// process environment set below, never as PowerShell source text.
#[cfg(windows)]
const REGISTER_SCRIPT: &str = r#"$ErrorActionPreference = 'Stop'
$a = New-ScheduledTaskAction -Execute $env:WC_TASK_EXECUTE -Argument $env:WC_TASK_ARGUMENT
$tPoll = New-ScheduledTaskTrigger -Once -At (Get-Date) -RepetitionInterval (New-TimeSpan -Minutes 1) -RepetitionDuration (New-TimeSpan -Days 3650)
$cls = Get-CimClass MSFT_TaskEventTrigger -Namespace Root/Microsoft/Windows/TaskScheduler
$tEvt = New-CimInstance -CimClass $cls -ClientOnly -Property @{ Enabled = $true; Delay = 'PT3S'; Subscription = '<QueryList><Query Id="0"><Select Path="Microsoft-Windows-TerminalServices-LocalSessionManager/Operational">*[System[(EventID=23 or EventID=24)]]</Select></Query></QueryList>' }
$p = New-ScheduledTaskPrincipal -UserId 'SYSTEM' -LogonType ServiceAccount -RunLevel Highest
$set = New-ScheduledTaskSettingsSet -AllowStartIfOnBatteries -DontStopIfGoingOnBatteries -StartWhenAvailable -ExecutionTimeLimit (New-TimeSpan -Minutes 3) -MultipleInstances IgnoreNew
$scheduler = New-Object -ComObject Schedule.Service
$scheduler.Connect()
try { $folder = $scheduler.GetFolder($env:WC_TASK_FOLDER) } catch { $folder = $null }
if ($null -eq $folder) { [void]$scheduler.GetFolder('\').CreateFolder($env:WC_TASK_FOLDER.TrimStart('\'), $env:WC_TASK_FOLDER_SDDL) }
else { $folder.SetSecurityDescriptor($env:WC_TASK_FOLDER_SDDL, 0) }
Register-ScheduledTask -TaskPath ($env:WC_TASK_FOLDER + '\') -TaskName $env:WC_TASK_NAME -Description $env:WC_TASK_DESCRIPTION -Action $a -Trigger $tPoll, $tEvt -Principal $p -Settings $set -Force | Out-Null
"#;

#[cfg(windows)]
const REMOVE_CURRENT: &str = r#"Unregister-ScheduledTask -TaskPath ($env:WC_TASK_FOLDER + '\') -TaskName $env:WC_TASK_NAME -Confirm:$false -ErrorAction SilentlyContinue
"#;

#[cfg(windows)]
fn run_task_script(script: &str, extra_env: &[(&str, &str)]) -> Result<std::process::Output, String> {
    use std::os::windows::process::CommandExt;
    let mut command = std::process::Command::new(windows_powershell()?);
    command
        .args(["-NoProfile", "-NonInteractive", "-Command", script])
        .env("WC_TASK_FOLDER", r"\WinCommander")
        .env("WC_TASK_NAME", TASK_NAME)
        .env("WC_LEGACY_TASK_PATH", LEGACY_TASK_PATH)
        .env("WC_LEGACY_TASK_NAME", LEGACY_TASK_NAME)
        .creation_flags(CREATE_NO_WINDOW);
    for (key, value) in extra_env {
        command.env(key, value);
    }
    command.output().map_err(|e| format!("spawn powershell: {e}"))
}

/// Create/refresh (or remove) the SYSTEM unattended-guard task to match
/// settings. Idempotent; safe to call on every launch.
#[cfg(windows)]
#[tauri::command]
pub fn ensure_attend_watch_task() -> Result<(), String> {
    // If settings can't be read, do nothing rather than guess.
    let s = match crate::settings::read_settings() {
        Ok(s) => s,
        Err(_) => return Ok(()),
    };
    let rdp = &s.ideal.tweaks.rdp;

    // Feature off → make sure no stale task lingers.
    if !rdp.incoming_dismount_on_empty.unwrap_or(false) {
        return remove_attend_watch_task();
    }

    let idle_secs = rdp
        .incoming_idle_timeout_seconds
        .or_else(|| rdp.incoming_idle_timeout_minutes.map(|m| m * 60))
        .unwrap_or(900)
        .clamp(10, 86_400);
    let sign_off = rdp.incoming_sign_off_on_disconnect.unwrap_or(false);

    // Deploy the embedded script to ProgramData (self-heals if moved/edited).
    let path = script_path()?;
    std::fs::write(&path, wincmd_shared::ATTEND_WATCH_PS_MODULE)
        .map_err(|e| format!("write attend-watch.ps1: {e}"))?;

    let task_args = task_arguments(&path, idle_secs as u64, sign_off)?;
    let execute = windows_powershell()?;
    let execute = execute.to_str().ok_or("powershell path is not valid Unicode")?;

    // Two triggers, same action: a 1-minute repetition (the only thing that can
    // catch the IDLE transition, which raises no event) + logoff/disconnect
    // events (low latency). MultipleInstances IgnoreNew prevents overlap.
    let out = run_task_script(
        &format!("{REGISTER_SCRIPT}{REMOVE_LEGACY_ONLY}"),
        &[
            ("WC_TASK_EXECUTE", execute),
            ("WC_TASK_ARGUMENT", &task_args),
            ("WC_TASK_DESCRIPTION", TASK_DESCRIPTION),
            ("WC_TASK_FOLDER_SDDL", TASK_FOLDER_SDDL),
        ],
    )?;
    if out.status.success() {
        Ok(())
    } else {
        Err(format!(
            "attend-watch task registration failed: {}",
            String::from_utf8_lossy(&out.stderr).trim()
        ))
    }
}

/// After a successful registration, retire the names older releases used.
#[cfg(windows)]
const REMOVE_LEGACY_ONLY: &str = r#"Unregister-ScheduledTask -TaskPath $env:WC_LEGACY_TASK_PATH -TaskName $env:WC_LEGACY_TASK_NAME -Confirm:$false -ErrorAction SilentlyContinue
Unregister-ScheduledTask -TaskPath '\' -TaskName $env:WC_TASK_NAME -Confirm:$false -ErrorAction SilentlyContinue
"#;

/// Remove the SYSTEM unattended-guard task.
#[cfg(windows)]
#[tauri::command]
pub fn remove_attend_watch_task() -> Result<(), String> {
    // The three tasks REMOVE_CURRENT and REMOVE_LEGACY_ONLY unregister. When the
    // scheduler's own registry shows none of them, starting PowerShell on every
    // launch only to remove nothing is wasted work.
    let current = format!(r"WinCommander\{TASK_NAME}");
    let legacy = format!("{}{LEGACY_TASK_NAME}", LEGACY_TASK_PATH.trim_start_matches('\\'));
    if !task_presence::tasks_may_exist(&[&current, &legacy, TASK_NAME]) {
        return Ok(());
    }
    let _ = run_task_script(&format!("{REMOVE_CURRENT}{REMOVE_LEGACY_ONLY}"), &[]);
    Ok(())
}

#[cfg(not(windows))]
#[tauri::command]
pub fn ensure_attend_watch_task() -> Result<(), String> {
    Ok(())
}

#[cfg(not(windows))]
#[tauri::command]
pub fn remove_attend_watch_task() -> Result<(), String> {
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::task_arguments;
    use std::path::Path;

    #[test]
    fn task_argument_quotes_a_path_with_spaces() {
        let args = task_arguments(Path::new(r"C:\Program Data X\WinCommander\attend-watch.ps1"), 900, false).unwrap();
        assert!(args.contains(r#"-File "C:\Program Data X\WinCommander\attend-watch.ps1" -IdleThresholdSeconds 900"#));
        assert!(!args.contains("-WindowStyle"));
        assert!(!args.contains("-SignOffStale"));
    }

    #[test]
    fn task_argument_refuses_a_path_that_cannot_be_quoted() {
        assert!(task_arguments(Path::new("C:\\x\" -Command calc \"\\a.ps1"), 900, true).is_err());
        assert!(task_arguments(Path::new("C:\\dir\\"), 900, true).is_err());
    }

    #[cfg(windows)]
    #[test]
    fn registration_scripts_take_values_only_from_the_child_environment() {
        for script in [super::REGISTER_SCRIPT, super::REMOVE_CURRENT, super::REMOVE_LEGACY_ONLY] {
            assert!(!script.contains("ProgramData"));
            assert!(!script.contains("System Maintenance"));
            assert!(!script.contains("-WindowStyle"));
        }
        assert!(super::TASK_FOLDER_SDDL.starts_with("D:P("));
        assert!(!super::TASK_FOLDER_SDDL.contains(";FW;;;AU"));
    }
}
