// SPDX-License-Identifier: AGPL-3.0-or-later
// src-tauri/commander-free/src/rollout_admin.rs
//
// LANE 4 owns this file: administrator mode for the 3.7.0 AD rollout.
// Contract: wincommander-pro/docs/rollout/INTERFACES.md section 9.
//
// How it works on a managed PC (any Hide* policy, UpdateSharePath or EnableMachineMode set):
//   * Staff run WinCommander as a standard user. They never see a password prompt from the app:
//     the old "ask for an administrator at launch" offer is switched off (see
//     `startup_elevation_suppressed`).
//   * "Unlock as administrator" asks Windows to start an elevated copy of the app. Windows shows
//     its own UAC prompt; an administrator signs in there. That copy runs as the administrator's
//     account, which is why the window says so.
//   * An elevated copy on a managed PC is an administrator session from its first status call. It
//     ends when the window is closed or hidden, the workstation locks (Win+L, calculator lock),
//     the idle limit passes, or "Lock again" is pressed. Ending an elevated copy also exits it, so
//     staff cannot reopen an administrator window from the tray or a hotkey.
//   * The session lives in memory only. It is never saved and never sent in a heartbeat.
//   * It reveals features hidden by policy. It never unlocks a value Group Policy or Fleet set.
//
// The state machine (`AdminSession`) is pure: every method takes the time, so tests drive it with
// an injected clock. The Tauri commands and the 1 s watcher thread are thin wrappers around it.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use wincmd_rollout::{AdminModeEnd, AdminModeStatus, EffectivePolicy};

mod session;
mod trace_wipes;
pub use trace_wipes::is_trace_wipe_call;
pub use session::{
    admin_mode_allowed, admin_mode_applies, feature_decision, idle_minutes, is_managed_profile, policy_flag,
    should_auto_start,
    AdminSession, HiddenFeature, Millis, Observation,
};
#[cfg(test)]
pub use session::{feature_hidden, HIDDEN_BY_POLICY_MESSAGE};
#[cfg(test)]
mod tests;

/// Tauri event the frontend listens to; the payload is an `AdminModeStatus`.
pub const ADMIN_MODE_EVENT: &str = "admin-mode-changed";

/// Lane 3's reader, in one place.
fn current_policy() -> EffectivePolicy {
    crate::rollout_policy::get_effective_policy()
}

// ---------------------------------------------------------------------------------------------
// Process-wide session and clock
// ---------------------------------------------------------------------------------------------

static SESSION: Mutex<AdminSession> = Mutex::new(AdminSession::new());
static CLOCK_START: OnceLock<Instant> = OnceLock::new();
static WATCHER_RUNNING: AtomicBool = AtomicBool::new(false);

fn now_ms() -> Millis {
    CLOCK_START.get_or_init(Instant::now).elapsed().as_millis() as Millis
}

fn with_session<T>(f: impl FnOnce(&mut AdminSession) -> T) -> T {
    // A poisoned lock still holds a coherent session (every method leaves it consistent).
    let mut guard = SESSION.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    f(&mut guard)
}

#[cfg(windows)]
fn process_is_elevated() -> bool {
    crate::startup_elevation::is_current_process_elevated()
}

#[cfg(not(windows))]
fn process_is_elevated() -> bool {
    false
}

/// Backend guard for the Lockdown, Shred and trace-wipe entry points.
pub fn require_feature_allowed(feature: HiddenFeature) -> Result<(), String> {
    let policy = current_policy();
    let admin_active = admin_mode_allowed(&policy) && with_session(|s| s.is_active(now_ms()));
    feature_decision(&policy, feature, admin_active)
}

/// Backend guard for the generic backend dispatcher (`run_backend_script`): a trace wipe, or a
/// schedule that would create one, is refused while policy `HideTraceWipes` hides trace wipes
/// from staff and no administrator session is active; a DNS-changing command is refused while
/// `ForceSecureDNS` owns the DNS settings; adding or removing a blocklist that `EnforcedBlocklists`
/// enforces is refused. Every other command passes untouched.
pub fn require_backend_call_allowed(
    command: &str,
    params: &std::collections::HashMap<String, String>,
) -> Result<(), String> {
    if is_trace_wipe_call(command, params) {
        require_feature_allowed(HiddenFeature::TraceWipes)
    } else if is_dns_change_call(command) {
        // Policy locks bind administrators too, so no administrator-session exception here.
        match crate::gpo_policy::dns_change_refusal() {
            Some(message) => Err(message),
            None => Ok(()),
        }
    } else if let Some(message) = crate::gpo_policy::network::blocklist_change_refusal(&current_policy(), command, params) {
        Err(message)
    } else {
        Ok(())
    }
}

/// Backend commands that change Windows DNS on the user's behalf. `Get-DNSStatus` is not one.
pub fn is_dns_change_call(command: &str) -> bool {
    ["Set-SecureDNS", "Clear-SecureDNS", "Enable-DNSCensorshipProtection", "Disable-DNSCensorshipProtection"]
        .iter()
        .any(|name| name.eq_ignore_ascii_case(command))
}

/// True when a foreground launch must not offer the "sign in as an administrator" prompt. Staff
/// on a managed PC use "Unlock as administrator" instead; they are never asked for a password
/// when the app starts.
pub fn startup_elevation_suppressed() -> bool {
    is_managed_profile(&current_policy())
}

// ---------------------------------------------------------------------------------------------
// Windows probes
// ---------------------------------------------------------------------------------------------

#[cfg(windows)]
fn workstation_is_locked() -> bool {
    use windows_sys::Win32::Foundation::HANDLE;
    use windows_sys::Win32::System::RemoteDesktop::{
        WTSFreeMemory, WTSQuerySessionInformationW, WTSSessionInfoEx, WTSINFOEXW,
        WTS_CURRENT_SERVER_HANDLE, WTS_CURRENT_SESSION, WTS_SESSIONSTATE_LOCK,
    };

    let mut buffer: *mut u16 = std::ptr::null_mut();
    let mut bytes: u32 = 0;
    // SAFETY: the sentinel server handle means "this machine"; on success `buffer` holds a
    // WTSINFOEXW that wtsapi32 allocated and that is freed below after one read.
    let ok = unsafe {
        WTSQuerySessionInformationW(
            WTS_CURRENT_SERVER_HANDLE as HANDLE,
            WTS_CURRENT_SESSION,
            WTSSessionInfoEx,
            &mut buffer,
            &mut bytes,
        )
    };
    if ok == 0 || buffer.is_null() {
        // Unknown is not "locked": ending a session on a probe failure would end it for everyone.
        return false;
    }
    // SAFETY: success means `buffer` points to a valid WTSINFOEXW.
    let flags = unsafe { (*(buffer as *const WTSINFOEXW)).Data.WTSInfoExLevel1.SessionFlags };
    unsafe { WTSFreeMemory(buffer as *mut core::ffi::c_void) };
    flags as u32 == WTS_SESSIONSTATE_LOCK
}

#[cfg(not(windows))]
fn workstation_is_locked() -> bool {
    false
}

/// Ask Windows to start an elevated copy of this app. Windows shows the consent or credential
/// prompt; declining or failing returns an error and starts nothing.
#[cfg(windows)]
fn launch_elevated_copy() -> Result<(), String> {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::{
        Foundation::{CloseHandle, GetLastError, ERROR_CANCELLED},
        UI::{
            Shell::{
                ShellExecuteExW, SEE_MASK_FLAG_NO_UI, SEE_MASK_NOASYNC, SEE_MASK_NOCLOSEPROCESS,
                SHELLEXECUTEINFOW,
            },
            WindowsAndMessaging::SW_SHOWNORMAL,
        },
    };

    let executable = std::env::current_exe()
        .map_err(|error| format!("WinCommander could not find its own program: {error}"))?;
    let verb: Vec<u16> = "runas\0".encode_utf16().collect();
    let file: Vec<u16> = executable.as_os_str().encode_wide().chain(Some(0)).collect();
    // The same sentinel the launch-time elevation uses, so the existing hand-off rules apply.
    let parameters: Vec<u16> = "--elevated-relaunch\0".encode_utf16().collect();
    let mut request = SHELLEXECUTEINFOW {
        cbSize: std::mem::size_of::<SHELLEXECUTEINFOW>() as u32,
        fMask: SEE_MASK_FLAG_NO_UI | SEE_MASK_NOASYNC | SEE_MASK_NOCLOSEPROCESS,
        lpVerb: verb.as_ptr(),
        lpFile: file.as_ptr(),
        lpParameters: parameters.as_ptr(),
        nShow: SW_SHOWNORMAL,
        ..Default::default()
    };
    // SAFETY: `request` and the three wide strings outlive the call.
    if unsafe { ShellExecuteExW(&mut request) } == 0 {
        let code = unsafe { GetLastError() };
        return Err(if code == ERROR_CANCELLED {
            "Administrator approval was cancelled.".to_string()
        } else {
            format!("Windows could not start the administrator window (error {code}).")
        });
    }
    if !request.hProcess.is_null() {
        // SAFETY: the handle came from SEE_MASK_NOCLOSEPROCESS and is ours to close.
        unsafe { CloseHandle(request.hProcess) };
    }
    Ok(())
}

#[cfg(not(windows))]
fn launch_elevated_copy() -> Result<(), String> {
    Err("Administrator mode needs Windows.".to_string())
}

// ---------------------------------------------------------------------------------------------
// Commands and the watcher
// ---------------------------------------------------------------------------------------------

fn emit_status(app: &tauri::AppHandle, status: &AdminModeStatus) {
    use tauri::Emitter;
    let _ = app.emit(ADMIN_MODE_EVENT, status);
}

fn main_window_visible(app: &tauri::AppHandle) -> bool {
    use tauri::Manager;
    app.get_webview_window("main")
        .and_then(|window| window.is_visible().ok())
        .unwrap_or(false)
}

/// One-second watcher. Runs for the life of an elevated copy on a managed PC. It ends the session
/// (and exits the elevated copy) when the window closes, the PC locks or the idle limit passes.
fn ensure_watcher(app: &tauri::AppHandle) {
    if WATCHER_RUNNING.swap(true, Ordering::AcqRel) {
        return;
    }
    let app = app.clone();
    std::thread::spawn(move || {
        let mut policy_age = 0u32;
        let mut idle = idle_minutes(&current_policy());
        loop {
            std::thread::sleep(Duration::from_secs(1));
            policy_age += 1;
            if policy_age >= 15 {
                policy_age = 0;
                idle = idle_minutes(&current_policy());
            }
            let seen = Observation {
                window_visible: main_window_visible(&app),
                workstation_locked: workstation_is_locked(),
            };
            let now = now_ms();
            let (ended, status) = with_session(|session| {
                session.set_idle_minutes(idle);
                let ended = session.tick(now, seen);
                (ended, session.status(now, true))
            });
            if let Some(reason) = ended {
                crate::log_message_src(
                    "info",
                    "core",
                    &format!("[AdminMode] session ended ({reason:?}); exiting the elevated copy"),
                );
                emit_status(&app, &status);
                // An elevated copy must not outlive its session: staff could reopen it.
                std::thread::sleep(Duration::from_millis(300));
                app.exit(0);
                return;
            }
        }
    });
}

/// Status for the frontend. `activity` = true when the person used the keyboard or mouse since the
/// last call (that is what keeps the idle clock from running out).
#[tauri::command]
pub fn admin_mode_status(app: tauri::AppHandle, activity: Option<bool>) -> AdminModeStatus {
    let policy = current_policy();
    let allowed = admin_mode_allowed(&policy);
    let elevated = process_is_elevated();
    // An elevated copy is an administrator session wherever policy hides something from staff.
    let managed = admin_mode_applies(&policy);
    let idle = idle_minutes(&policy);
    let now = now_ms();
    let status = with_session(|session| {
        if should_auto_start(elevated, managed) && !session.started_once() {
            session.start(now, idle);
        }
        session.set_idle_minutes(idle);
        if activity == Some(true) {
            session.touch(now);
        }
        // A policy that turns administrator mode off applies to a running session at once.
        if !allowed {
            session.end(AdminModeEnd::Manual);
        }
        session.status(now, allowed)
    });
    if should_auto_start(elevated, managed) {
        ensure_watcher(&app);
    }
    status
}

/// Staff press "Unlock as administrator". Windows shows its own prompt; an administrator signs
/// in there. On success a separate elevated window opens, running as that administrator. This
/// window stays as it is: nothing in a staff window is ever unlocked in place.
#[tauri::command]
pub async fn admin_mode_unlock(app: tauri::AppHandle) -> Result<AdminModeStatus, String> {
    let policy = current_policy();
    if !admin_mode_allowed(&policy) {
        return Err("Administrator mode is turned off by your organisation.".to_string());
    }
    if !process_is_elevated() {
        tokio::task::spawn_blocking(launch_elevated_copy)
            .await
            .map_err(|error| format!("The administrator prompt could not run: {error}"))??;
    }
    Ok(admin_mode_status(app, Some(true)))
}

/// End the session now ("Lock again", or the frontend reporting a calculator lock). An elevated
/// copy then exits. In a standard window there is no session to end.
#[tauri::command]
pub fn admin_mode_lock(app: tauri::AppHandle, reason: Option<AdminModeEnd>) -> Result<AdminModeStatus, String> {
    // The frontend may only report the two causes it can observe itself.
    let reason = match reason {
        Some(AdminModeEnd::Locked) => AdminModeEnd::Locked,
        _ => AdminModeEnd::Manual,
    };
    let policy = current_policy();
    let now = now_ms();
    let (ended, status) = with_session(|session| {
        (session.end(reason), session.status(now, admin_mode_allowed(&policy)))
    });
    if ended {
        emit_status(&app, &status);
        if process_is_elevated() {
            let app = app.clone();
            std::thread::spawn(move || {
                std::thread::sleep(Duration::from_millis(300));
                app.exit(0);
            });
        }
    }
    Ok(status)
}
