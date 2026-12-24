// src-tauri/commander-free/src/session_instance.rs
//
// ═══════════════════════════════════════════════════════════════════════════
// PER-SESSION SINGLE-INSTANCE GUARD
// ═══════════════════════════════════════════════════════════════════════════
//
// Problem tauri-plugin-single-instance solved poorly for Windows Server /
// Remote Desktop hosts:
//
//   The plugin creates a named mutex "{bundle-id}-sim".  Although Windows
//   automatically scopes un-prefixed objects to the calling process's logon
//   session, the hidden event window the plugin creates uses FindWindowW,
//   which on some Windows Server + RDS configurations can find windows across
//   sessions.  The net result is that User A's running instance prevents
//   User B from launching the app at all.
//
// This module replaces the plugin with an implementation that:
//
//   • Embeds the Windows Terminal Services session ID in EVERY kernel object
//     name (mutex + named pipe).  This is belt-AND-suspenders: explicit
//     session scoping on top of the OS's default session-namespace routing.
//
//   • Allows each RDP / TS user to run their own independent instance.
//
//   • Preserves the single-instance guarantee WITHIN a session (a user
//     double-launching the app focuses the existing window instead of
//     opening a second one).
//
//   • Preserves full arg forwarding so context-menu launches (--scrub,
//     --shred) still reach the already-running instance.
//
// ── Lifecycle ───────────────────────────────────────────────────────────────
//
//   run() resolves the optional UAC relaunch, then calls acquire() BEFORE the
//   Tauri builder:
//     Primary instance   → owns mutex, returns true,  startup continues.
//     Duplicate instance → forwards args via pipe, returns false → exit(0).
//
//   setup() calls start_pipe_listener(app_handle):
//     Async Tokio loop that accepts one forwarded-args message per connection,
//     focuses the main window, and emits the appropriate Tauri event.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;
use std::sync::OnceLock;

use tauri::{Emitter, Manager};
use windows_sys::Win32::{
    Foundation::{
        CloseHandle, GetLastError, ERROR_ALREADY_EXISTS, ERROR_FILE_NOT_FOUND, STILL_ACTIVE,
    },
    System::{
        RemoteDesktop::ProcessIdToSessionId,
        Threading::{
            CreateMutexW, GetCurrentProcessId, GetExitCodeProcess, OpenMutexW, OpenProcess,
            ReleaseMutex, PROCESS_QUERY_LIMITED_INFORMATION,
        },
    },
};

/// Mutex HANDLE kept alive for the whole process lifetime so it stays owned.
static MUTEX_HANDLE: OnceLock<isize> = OnceLock::new();

/// Set true once setup() has finished and the window+frontend can accept a
/// reveal. Until then, forwarded args are queued instead of acted on, so a
/// hotkey/reopen relaunch during a slow cold-start neither no-ops nor races.
static APP_READY: AtomicBool = AtomicBool::new(false);
/// Payloads forwarded over the pipe before the app was ready, replayed on ready.
static PENDING_FORWARDS: Mutex<Vec<String>> = Mutex::new(Vec::new());
/// Safe Paste requests survive until the webview has explicitly collected
/// them. Tauri events are lossy when emitted before a React effect subscribes;
/// a cold context-menu launch used to rely on a timing delay and could copy
/// without ever reaching the scrub/commit workflow.
static PENDING_SAFE_PASTES: Mutex<Vec<Vec<String>>> = Mutex::new(Vec::new());

pub fn is_app_ready() -> bool {
    APP_READY.load(Ordering::SeqCst)
}

/// Called at the very end of setup(). Marks ready and drains queued forwards.
pub fn set_app_ready(app: &tauri::AppHandle) {
    APP_READY.store(true, Ordering::SeqCst);
    let queued: Vec<String> = {
        let mut g = PENDING_FORWARDS.lock().unwrap();
        std::mem::take(&mut *g)
    };
    for payload in queued {
        handle_forwarded_args(app, &payload);
    }
}

/// Queue a Safe Paste request and wake an already-mounted frontend. The event
/// is only a wake-up signal: the frontend atomically drains this queue, so an
/// event emitted before its listener exists cannot lose a request.
pub(crate) fn queue_safe_paste_request(app: &tauri::AppHandle, paths: Vec<String>) {
    if paths.is_empty() {
        return;
    }
    PENDING_SAFE_PASTES.lock().unwrap().push(paths);
    let _ = app.emit("safe-paste-requested", ());
}

#[tauri::command]
pub fn take_safe_paste_requests() -> Vec<Vec<String>> {
    take_pending_safe_pastes(&PENDING_SAFE_PASTES)
}

fn take_pending_safe_pastes(pending: &Mutex<Vec<Vec<String>>>) -> Vec<Vec<String>> {
    let mut pending = pending.lock().unwrap();
    std::mem::take(&mut *pending)
}

// ── Helpers ─────────────────────────────────────────────────────────────────

fn encode_wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

// A development build must be able to coexist with the installed release while
// `tauri dev` is being exercised. The build script emits this cfg only for
// Cargo's debug profile. Release object names remain byte-for-byte compatible
// with existing installations.
#[cfg(wincommander_dev_profile)]
const INSTANCE_CHANNEL: &str = "Dev_";
#[cfg(not(wincommander_dev_profile))]
const INSTANCE_CHANNEL: &str = "";

fn instance_object_name(sid: u32, purpose: &str) -> String {
    format!("WinCommander_{}S{}_{}", INSTANCE_CHANNEL, sid, purpose)
}

fn primary_pid_value_name(sid: u32) -> String {
    #[cfg(wincommander_dev_profile)]
    {
        format!("DevelopmentPrimaryPid_S{sid}")
    }
    #[cfg(not(wincommander_dev_profile))]
    {
        format!("PrimaryPid_S{sid}")
    }
}

/// Returns the Windows Terminal Services session ID for the current process.
/// On a workstation this is typically 1; on RDP servers each user gets a
/// unique value (e.g. 2, 3, …).
pub fn current_session_id() -> u32 {
    let mut sid: u32 = 0;
    unsafe { ProcessIdToSessionId(GetCurrentProcessId(), &mut sid) };
    sid
}

/// Named-pipe path for arg forwarding in the given session.
/// Named pipes are in a GLOBAL namespace on Windows, so we embed the session
/// ID to give each user their own private channel.
pub fn pipe_path(sid: u32) -> String {
    format!(r"\\.\pipe\{}", instance_object_name(sid, "args"))
}

fn is_elevated_desktop_process(pid: u32, session: u32, executable: &std::path::Path) -> bool {
    use std::os::windows::ffi::OsStringExt;
    use windows_sys::Win32::System::Threading::QueryFullProcessImageNameW;

    let mut actual_session = 0;
    if unsafe { ProcessIdToSessionId(pid, &mut actual_session) } == 0 || actual_session != session {
        return false;
    }
    let process = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid) };
    if process.is_null() {
        return false;
    }
    let mut image = vec![0u16; 32_768];
    let mut length = image.len() as u32;
    let read = unsafe { QueryFullProcessImageNameW(process, 0, image.as_mut_ptr(), &mut length) };
    let verified = read != 0
        && std::ffi::OsString::from_wide(&image[..length as usize])
            .eq_ignore_ascii_case(executable.as_os_str())
        && crate::process_privileges::process_elevation(process) == Ok(true);
    unsafe { CloseHandle(process) };
    verified
}

/// A verified elevated primary can handle a normal reopen without prompting again.
pub(crate) fn reveal_elevated_primary(executable: &std::path::Path) -> bool {
    use std::{io::Write as _, os::windows::io::AsRawHandle as _};
    use windows_sys::Win32::{System::Pipes::GetNamedPipeServerProcessId, UI::WindowsAndMessaging::AllowSetForegroundWindow};

    let session = current_session_id();
    let Ok(mut pipe) = std::fs::OpenOptions::new().write(true).open(pipe_path(session)) else {
        return false;
    };
    let mut pid = 0;
    if unsafe { GetNamedPipeServerProcessId(pipe.as_raw_handle(), &mut pid) } == 0
        || !is_elevated_desktop_process(pid, session, executable)
    {
        return false;
    }
    unsafe { AllowSetForegroundWindow(pid) };
    pipe.write_all(b"--focus").is_ok()
}

// ── Public API ───────────────────────────────────────────────────────────────

/// Another instance (any account) already owns this session's lock.
pub(crate) fn primary_running() -> bool {
    let name = encode_wide(&instance_object_name(current_session_id(), "lock"));
    let handle = unsafe { OpenMutexW(0x00100000, 0, name.as_ptr()) }; // SYNCHRONIZE
    if handle.is_null() {
        return unsafe { GetLastError() } != ERROR_FILE_NOT_FOUND;
    }
    unsafe { CloseHandle(handle) };
    true
}

/// The update relaunch counts as automatic: beside a live primary it must
/// neither prompt nor reveal, or one update would surface a second copy.
fn is_automatic_launch_marker(arg: &str) -> bool {
    matches!(
        arg,
        "--autostart" | "--minimized" | crate::startup_elevation::AFTER_UPDATE_FLAG
    )
}

/// Background duplicates must not ask Scheduler for a fresh elevated GUI.
pub fn is_background_duplicate(args: &[String]) -> bool {
    args.iter().any(|arg| is_automatic_launch_marker(arg)) && primary_running()
}

fn duplicate_forward_arguments(args: &[String]) -> Option<Vec<String>> {
    let background = args.iter().any(|arg| is_automatic_launch_marker(arg));
    let meaningful: Vec<_> = args
        .iter()
        .skip(1)
        .filter(|arg| {
            !is_automatic_launch_marker(arg)
                && !(background && arg.as_str() == "--elevated-relaunch")
        })
        .cloned()
        .collect();
    if !meaningful.is_empty() {
        Some(meaningful)
    } else if background {
        None
    } else {
        Some(vec!["--focus".to_string()])
    }
}

/// Attempt to become the primary instance for this Windows logon session.
///
/// Returns `true`  → caller is the primary; proceed with normal startup.
/// Returns `false` → another instance already owns this session; args have
///                   been forwarded; caller should call `std::process::exit(0)`.
pub fn acquire(cli_args: &[String], calculator_lock: Option<bool>) -> bool {
    let sid = current_session_id();

    // The name has NO "Global\" prefix (stays in the session-local object
    // directory) AND contains the session ID for belt-and-suspenders safety.
    let mutex_name = encode_wide(&instance_object_name(sid, "lock"));

    let hmutex = unsafe {
        CreateMutexW(
            std::ptr::null(), // default security — accessible by same user only
            1,                // bInitialOwner = TRUE
            mutex_name.as_ptr(),
        )
    };

    if hmutex.is_null() {
        crate::log_message_src(
            "error",
            "core",
            &format!(
                "[SessionInstance] CreateMutexW failed; refusing to create an unguarded GUI instance (error={})",
                unsafe { GetLastError() }
            ),
        );
        return false;
    }

    if unsafe { GetLastError() } == ERROR_ALREADY_EXISTS {
        if crate::startup_elevation::can_promote_existing_instance(
            cli_args,
            crate::startup_elevation::is_current_process_elevated(),
        ) {
            unsafe { CloseHandle(hmutex) };
            if std::env::current_exe().is_ok_and(|exe| reveal_elevated_primary(&exe)) {
                return false;
            }
            let calculator_lock = calculator_lock.or_else(read_calculator_lock);
            if !calculator_allows_elevation_handoff(calculator_lock) {
                focus_preserved_primary(sid, read_stored_primary_pid());
                return false;
            }
            return acquire_after_cooperative_elevation_handoff(sid, &mutex_name);
        }

        // Another instance is already running in this session.
        // Decide what — if anything — to forward to the primary:
        //
        //  • Startup duplicate (HKCU\Run or HKLM\Run fired alongside each
        //    other at login): args carry only an autostart marker or are empty.
        //    Forward nothing — the primary is already starting.
        //  • Bare double-click (no args at all): user explicitly wants to
        //    open the window. Send --focus so handle_forwarded_args shows it.
        //  • Context-menu launch (--shred / --scrub + paths): forward as-is
        //    so the primary can handle the file operation.
        //
        // Startup markers are not user-intent signals and must not bring an
        // already-running instance to the foreground.
        let payload = duplicate_forward_arguments(cli_args);

        if let Some(args) = payload {
            // The duplicate was launched by the user and is therefore allowed
            // to make a foreground activation request. Explicitly transfer
            // that permission to the primary before it receives --focus.
            // Without this handoff Windows may accept the named-pipe message
            // yet silently reject the primary window's SetForegroundWindow,
            // leaving an already-running WinCommander hidden behind the app
            // the user was using.
            if args.iter().any(|arg| arg == "--focus") {
                if let Some(primary_pid) = read_stored_primary_pid() {
                    unsafe {
                        use windows_sys::Win32::UI::WindowsAndMessaging::AllowSetForegroundWindow;
                        let granted = AllowSetForegroundWindow(primary_pid) != 0;
                        crate::log_message_src(
                            "info",
                            "core",
                            &format!(
                                "[SessionInstance] foreground permission {} for primary pid {}",
                                if granted { "granted" } else { "not granted" },
                                primary_pid
                            ),
                        );
                    }
                }
            }
            // KT: generous 3s timeout so a busy-but-alive primary is never
            // falsely declared dead. Only after exhausting it do we check PID.
            let (delivered, primary_pid) = forward_args_with_liveness(sid, &args);
            if !delivered {
                crate::log_message_src(
                    "warn",
                    "core",
                    &format!(
                        "[SessionInstance] primary did not answer pipe within 3s \
                        (stored pid={:?}) — checking liveness",
                        primary_pid
                    ),
                );
                unsafe { CloseHandle(hmutex) };

                let can_takeover = match primary_pid {
                    None => {
                        // No stored PID — conservatively decline takeover.
                        crate::log_message_src(
                            "warn",
                            "core",
                            "[SessionInstance] no stored PrimaryPid; cannot verify — aborting takeover",
                        );
                        false
                    }
                    Some(pid) if !is_pid_alive(pid) => {
                        // A dead process cannot retain a mutex indefinitely.
                        // Retry acquisition, but never terminate a live process
                        // merely because its IPC listener is unavailable.
                        crate::log_message_src(
                            "info",
                            "core",
                            &format!(
                                "[SessionInstance] PID {} is dead — retrying mutex acquisition",
                                pid
                            ),
                        );
                        true
                    }
                    Some(pid) => {
                        crate::log_message_src(
                            "warn",
                            "core",
                            &format!(
                                "[SessionInstance] PID {} is alive but pipe-silent — preserving it and declining takeover",
                                pid
                            ),
                        );
                        false
                    }
                };

                if !can_takeover {
                    return false;
                }

                // Brief yield so the OS releases the exited/killed process's mutex.
                std::thread::sleep(std::time::Duration::from_millis(300));
                let hmutex2 = unsafe { CreateMutexW(std::ptr::null(), 1, mutex_name.as_ptr()) };
                if unsafe { GetLastError() } != ERROR_ALREADY_EXISTS && !hmutex2.is_null() {
                    crate::log_message_src(
                        "info",
                        "core",
                        "[SessionInstance] acquired mutex after zombie takeover — we are the new primary",
                    );
                    persist_primary_pid();
                    MUTEX_HANDLE.set(hmutex2 as isize).ok();
                    return true;
                }
                unsafe { CloseHandle(hmutex2) };
                crate::log_message_src(
                    "warn",
                    "core",
                    "[SessionInstance] takeover mutex re-create failed — another instance beat us",
                );
                return false;
            }
        }

        unsafe { CloseHandle(hmutex) };
        return false;
    }

    // We are the primary instance — keep the handle alive for our lifetime.
    // Leaking via OnceLock<isize> is intentional: the OS releases the mutex
    // automatically when the process exits (we also call release() on Exit).
    persist_primary_pid();
    MUTEX_HANDLE.set(hmutex as isize).ok();
    true
}

/// Release the session mutex.  Call from the Tauri Exit event handler or
/// at any clean-shutdown point.  Idempotent — safe to call multiple times.
pub fn release() {
    if let Some(&h) = MUTEX_HANDLE.get() {
        unsafe {
            ReleaseMutex(h as _);
            CloseHandle(h as _);
        }
    }
}

/// Ask the normal primary to exit through its Tauri event loop, then wait for
/// its mutex to be released. This is a controlled restart for elevation, not a
/// liveness recovery path: a non-responsive primary is deliberately preserved.
fn acquire_after_cooperative_elevation_handoff(sid: u32, mutex_name: &[u16]) -> bool {
    let handoff = ["--elevated-relaunch".to_string()];
    // An already-elevated primary will reveal instead of exiting. Give that
    // existing process the same foreground permission as a normal relaunch.
    if let Some(primary_pid) = read_stored_primary_pid() {
        unsafe {
            windows_sys::Win32::UI::WindowsAndMessaging::AllowSetForegroundWindow(primary_pid);
        }
    }
    // At sign-in the normal router can acquire the mutex a little before the
    // Tauri setup path creates its pipe listener.  Wait for that bounded
    // readiness window instead of treating a slow cold start as a failed
    // handoff and leaving a second elevation route to create a blank GUI.
    let (delivered, primary_pid) = forward_args_with_attempts(sid, &handoff, 100);
    if !delivered {
        crate::log_message_src(
            "warn",
            "core",
            &format!(
                "[SessionInstance] cannot request elevation handoff from primary pid {:?}; preserving the existing instance",
                primary_pid
            ),
        );
        focus_or_explain_elevation_failure(sid, primary_pid);
        return false;
    }

    // app.exit() releases the mutex after sidecar shutdown. Ten seconds covers
    // a normal clean exit without turning a slow or hung process into a target
    // for forced termination.
    for _ in 0..100 {
        std::thread::sleep(std::time::Duration::from_millis(100));
        let hmutex = unsafe { CreateMutexW(std::ptr::null(), 1, mutex_name.as_ptr()) };
        if !hmutex.is_null() && unsafe { GetLastError() } != ERROR_ALREADY_EXISTS {
            persist_primary_pid();
            MUTEX_HANDLE.set(hmutex as isize).ok();
            crate::log_message_src(
                "info",
                "core",
                "[SessionInstance] acquired mutex after cooperative elevation handoff",
            );
            return true;
        }
        if !hmutex.is_null() {
            unsafe { CloseHandle(hmutex) };
        }
    }

    crate::log_message_src(
        "warn",
        "core",
        "[SessionInstance] primary did not exit for elevation handoff; preserving it",
    );
    focus_or_explain_elevation_failure(sid, primary_pid);
    false
}

fn focus_preserved_primary(sid: u32, pid: Option<u32>) -> bool {
    if let Some(pid) = pid {
        unsafe { windows_sys::Win32::UI::WindowsAndMessaging::AllowSetForegroundWindow(pid) };
    }
    let (delivered, _) = forward_args_with_liveness(sid, &["--focus".into()]);
    if !delivered {
        crate::log_message_src(
            "warn",
            "core",
            "[SessionInstance] the preserved desktop could not receive a focus request",
        );
    }
    delivered
}

fn read_calculator_lock() -> Option<bool> {
    // A cold elevated child can need far more than 2 s for the settings read;
    // a timeout here silently keeps the non-elevated primary.
    crate::settings::read_startup_calculator_lock(std::time::Duration::from_secs(15))
}

fn calculator_allows_elevation_handoff(calculator_lock: Option<bool>) -> bool {
    calculator_lock == Some(false)
}

fn focus_or_explain_elevation_failure(sid: u32, pid: Option<u32>) {
    // A PIN may have been enabled while the elevated desktop waited for handoff.
    if !focus_preserved_primary(sid, pid)
        && calculator_allows_elevation_handoff(read_calculator_lock())
    {
        crate::startup_window::show_error_dialog(
            "WinCommander startup",
            "WinCommander is already running. It could not switch to the administrator window or bring the current window forward. Try opening WinCommander again. If it stays unresponsive, close it from the tray before retrying.",
        );
    }
}

/// Spawn the async named-pipe server in the Tauri async runtime.
/// Must be called from `setup()` so we have a valid `AppHandle`.
///
/// The server runs for the process lifetime, accepting one client per
/// loop iteration.  Each client sends a `|`-delimited arg string; the
/// handler focuses the main window and re-emits the appropriate Tauri event.
pub fn start_pipe_listener(app: tauri::AppHandle) {
    let sid = current_session_id();
    let path = pipe_path(sid);

    tauri::async_runtime::spawn(async move {
        use tokio::io::AsyncReadExt as _;
        use tokio::net::windows::named_pipe::ServerOptions;

        // KT: first_pipe_instance(true) on the INITIAL create only. If another
        // listener already owns the pipe name, CreateNamedPipe returns
        // ERROR_ALREADY_EXISTS — meaning a prior start_pipe_listener is alive
        // (e.g. a zombie from a previous process that hasn't fully exited).
        // Bail loudly rather than creating a silent duplicate server.
        let first_server = match ServerOptions::new().first_pipe_instance(true).create(&path) {
            Ok(s) => s,
            Err(e) => {
                crate::log_message_src(
                    "error",
                    "core",
                    &format!(
                        "[SessionInstance] pipe listener startup failed (another listener alive?): {}",
                        e
                    ),
                );
                return;
            }
        };

        // Hand the already-created first instance into the loop so the loop body
        // only needs to handle "wait for client → read → recreate".
        let mut server = first_server;
        loop {
            // Wait for a client to connect; recreate on error and try again.
            if server.connect().await.is_err() {
                match ServerOptions::new().create(&path) {
                    Ok(s) => {
                        server = s;
                    }
                    Err(e) => {
                        crate::log_message(
                            "error",
                            &format!("[SessionInstance] pipe recreate failed: {}", e),
                        );
                        tokio::time::sleep(tokio::time::Duration::from_secs(2)).await;
                    }
                }
                continue;
            }

            // Read the forwarded payload (max 8 KiB — more than enough for
            // a list of file paths).
            let mut buf = vec![0u8; 8192];
            match server.read(&mut buf).await {
                Ok(n) if n > 0 => {
                    use std::os::windows::io::AsRawHandle as _;
                    use windows_sys::Win32::System::Pipes::GetNamedPipeClientProcessId;

                    let payload = String::from_utf8_lossy(&buf[..n]);
                    let handoff = payload.split('|').any(|part| part == "--elevated-relaunch");
                    let mut pid = 0;
                    let is_authorized = !handoff
                        || (unsafe { GetNamedPipeClientProcessId(server.as_raw_handle(), &mut pid) } != 0
                            && std::env::current_exe().is_ok_and(|exe| is_elevated_desktop_process(pid, sid, &exe)));
                    if is_authorized {
                        handle_forwarded_args(&app, &payload);
                    }
                }
                _ => {}
            }
            // Recreate the server instance so we're ready for the next client.
            // Successive iterations are NOT the first instance.
            match ServerOptions::new().create(&path) {
                Ok(s) => {
                    server = s;
                }
                Err(e) => {
                    crate::log_message(
                        "error",
                        &format!("[SessionInstance] pipe recreate failed after client: {}", e),
                    );
                    tokio::time::sleep(tokio::time::Duration::from_secs(2)).await;
                    // Try once more before looping — the pipe name should still be ours.
                    if let Ok(s) = ServerOptions::new().create(&path) {
                        server = s;
                    }
                }
            }
        }
    });
}

// ── Private helpers ──────────────────────────────────────────────────────────

/// Persist our own PID to HKCU\SOFTWARE\WinCommander so a future
/// duplicate-instance can verify whether the mutex-holder is alive. Sessions
/// and build channels use distinct value names. HKCU avoids any
/// elevation requirement. Non-fatal on failure — logged only.
fn persist_primary_pid() {
    use windows_sys::Win32::System::Registry::{
        RegCloseKey, RegCreateKeyExW, RegSetValueExW, HKEY_CURRENT_USER, KEY_SET_VALUE, REG_DWORD,
        REG_OPTION_NON_VOLATILE,
    };
    let key_path: Vec<u16> = "SOFTWARE\\WinCommander\0".encode_utf16().collect();
    let mut hkey: windows_sys::Win32::System::Registry::HKEY = std::ptr::null_mut();
    unsafe {
        let r = RegCreateKeyExW(
            HKEY_CURRENT_USER,
            key_path.as_ptr(),
            0,
            std::ptr::null_mut(),
            REG_OPTION_NON_VOLATILE,
            KEY_SET_VALUE,
            std::ptr::null(),
            &mut hkey,
            std::ptr::null_mut(),
        );
        if r != 0 {
            crate::log_message_src(
                "warn",
                "core",
                &format!(
                    "[SessionInstance] persist_primary_pid: RegCreateKeyEx failed: {}",
                    r
                ),
            );
            return;
        }
        let pid = GetCurrentProcessId();
        let vn: Vec<u16> = format!("{}\0", primary_pid_value_name(current_session_id()))
            .encode_utf16()
            .collect();
        let _ = RegSetValueExW(
            hkey,
            vn.as_ptr(),
            0,
            REG_DWORD,
            &pid as *const u32 as *const u8,
            4,
        );
        let _ = RegCloseKey(hkey);
    }
    crate::log_message_src(
        "info",
        "core",
        &format!("[SessionInstance] persisted PrimaryPid={}", unsafe {
            GetCurrentProcessId()
        }),
    );
}

/// Read the stored primary PID for this build channel and session from
/// HKCU\SOFTWARE\WinCommander.
/// Returns None if the key or value doesn't exist.
fn read_stored_primary_pid() -> Option<u32> {
    use windows_sys::Win32::System::Registry::{
        RegCloseKey, RegOpenKeyExW, RegQueryValueExW, HKEY_CURRENT_USER, KEY_QUERY_VALUE, REG_DWORD,
    };
    let key_path: Vec<u16> = "SOFTWARE\\WinCommander\0".encode_utf16().collect();
    let mut hkey: windows_sys::Win32::System::Registry::HKEY = std::ptr::null_mut();
    unsafe {
        let r = RegOpenKeyExW(
            HKEY_CURRENT_USER,
            key_path.as_ptr(),
            0,
            KEY_QUERY_VALUE,
            &mut hkey,
        );
        if r != 0 {
            return None;
        }
        let session_id = current_session_id();
        let vn: Vec<u16> = format!("{}\0", primary_pid_value_name(session_id))
            .encode_utf16()
            .collect();
        let mut data: u32 = 0;
        let mut data_size: u32 = 4;
        let mut reg_type: u32 = 0;
        let r2 = RegQueryValueExW(
            hkey,
            vn.as_ptr(),
            std::ptr::null_mut(),
            &mut reg_type,
            &mut data as *mut u32 as *mut u8,
            &mut data_size,
        );
        let _ = RegCloseKey(hkey);
        if r2 == 0 && reg_type == REG_DWORD && data_size == 4 {
            Some(data)
        } else {
            None
        }
    }
}

/// Check whether a process with the given PID is still alive.
fn is_pid_alive(pid: u32) -> bool {
    unsafe {
        let h = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if h.is_null() {
            return false;
        }
        let mut exit_code: u32 = 0;
        let ok = GetExitCodeProcess(h, &mut exit_code);
        let _ = CloseHandle(h);
        ok != 0 && exit_code == STILL_ACTIVE as u32
    }
}

/// Write the CLI args to the running instance's named pipe so it can handle
/// them (e.g. open the scrubber / shredder with the supplied paths).
/// Returns (delivered, stored_primary_pid).
/// Delivered=false means the pipe never answered within ~3 000 ms.
fn forward_args_with_liveness(sid: u32, args: &[String]) -> (bool, Option<u32>) {
    forward_args_with_attempts(sid, args, 30)
}

fn forward_args_with_attempts(sid: u32, args: &[String], attempts: usize) -> (bool, Option<u32>) {
    use std::io::Write as _;
    let path = pipe_path(sid);
    let stored_pid = read_stored_primary_pid();
    let payload = args.join("|");
    // Each attempt is 100ms. Ordinary forwards get 3 seconds; the controlled
    // elevation handoff gets 10 seconds while the cold primary creates its
    // listener. Both remain bounded and never replace a live pipe-silent app.
    for _ in 0..attempts {
        if std::fs::OpenOptions::new()
            .write(true)
            .open(&path)
            .and_then(|mut pipe| pipe.write_all(payload.as_bytes()))
            .is_ok()
        {
            return (true, stored_pid);
        }
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
    // Pipe did not open within 3s → primary is silent; return stored PID for
    // the caller to decide whether to take over.
    (false, stored_pid)
}

/// Single source of truth for context-menu verb → Tauri event resolution.
/// BOTH the warm-forward path (`handle_forwarded_args` below, parsed from the
/// pipe payload) and the cold-start path (`lib.rs`'s `setup()`, parsed from
/// process argv) MUST route through this — a verb flag added to one call
/// site's arg-parsing but not the other used to be able to silently regress
/// to the default. The default for an unrecognized/absent verb is
/// intentionally "shred-requested" (the plain in-app secure-delete flow), so
/// every non-shred verb MUST be listed explicitly here or it silently
/// shreds (a missing branch SECURE-DELETES the target)
/// — a known gotcha. `has_flag` lets each caller supply its own membership check
/// (`Vec<&str>::contains` here, `Vec<String>::iter().any` in lib.rs) without
/// this function caring about the caller's storage type.
pub(crate) fn resolve_context_menu_event(has_flag: impl Fn(&str) -> bool) -> &'static str {
    if has_flag("--safe-paste") {
        // Safe Paste forwards the destination FOLDER as a path — it must
        // never fall through to shred-requested, which would secure-delete
        // the paste target.
        "safe-paste-requested"
    } else if has_flag("--scrub") {
        "scrub-requested"
    } else {
        "shred-requested"
    }
}

/// Parse a forwarded arg payload and emit the appropriate Tauri event.
/// Format: `path1|--flag|path2` (same separator as the original plugin used).
fn handle_forwarded_args(app: &tauri::AppHandle, payload: &str) {
    let parts: Vec<&str> = payload.split('|').collect();
    let primary_is_elevated = crate::startup_elevation::is_current_process_elevated();
    let handoff_requested = parts.contains(&"--elevated-relaunch")
        && !parts.contains(&"--autostart")
        && !parts.contains(&"--minimized");
    let calculator_locked = handoff_requested && crate::calc_mode_active(app);
    if should_exit_for_elevation_handoff(handoff_requested, primary_is_elevated, calculator_locked) {
        crate::log_message_src(
            "info",
            "core",
            "[SessionInstance] cooperative elevation handoff requested",
        );
        app.exit(0);
        return;
    }
    if calculator_locked {
        handle_forwarded_args(app, "--focus");
        return;
    }
    // If the app is still initializing, queue the payload — showing the window
    // or re-entering calc mode before the frontend has booted produces a black
    // frame and races the startup window-decision. set_app_ready() replays it.
    if !is_app_ready() {
        PENDING_FORWARDS.lock().unwrap().push(payload.to_string());
        crate::log_message_src(
            "info",
            "core",
            "[SessionInstance] forward queued — app not ready yet",
        );
        return;
    }
    if parts.contains(&"--elevated-relaunch") {
        crate::log_message_src(
            "info",
            "core",
            "[SessionInstance] elevation relaunch is revealing the existing elevated instance",
        );
    }
    // Win32 ShowWindow (which desynced Tauri's window state and crashed on
    // maximize). A dead app can't toggle — it cold-starts and reveals instead.
    // --focus is the sentinel sent by a bare double-click of the exe — an
    // explicit "show me", never a hide.
    let is_focus = should_reveal_existing_instance(&parts, primary_is_elevated);
    // Safe Paste must never bring the window forward — see lib.rs's setup()
    // cold-start dispatch for the mirrored guard. The event still emits below
    // (paths carries the destination folder) so the frontend can run the
    // paste headlessly; only the toast in RightSidebar.tsx's
    // safe-paste-requested listener surfaces (success/error), and it doesn't
    // need the window shown.
    let is_safe_paste = parts.contains(&"--safe-paste");
    let is_direct_context_shred = parts.contains(&"--context-shred");
    let paths: Vec<String> = parts
        .iter()
        .filter(|&&p| !p.starts_with("--"))
        .map(|&p| p.to_string())
        .collect();

    if let Some(win) = app.get_webview_window("main") {
        // Keyed on the runtime lock flag, not "PIN configured": a locked
        // calculator gate is never hidden by the hotkey (its visible state IS
        // the disguise) and reveals re-show the calc UI, not the real window.
        let calculator_mode = crate::calc_mode_active(app);
        if is_safe_paste || is_direct_context_shred {
            // Skip both the hide and reveal branches below entirely — the
            // window must stay hidden/backgrounded for the whole Safe Paste
            // operation, success or failure.
        } else if is_focus || !paths.is_empty() {
            // Reveal branch: explicit user intent to see the window.
            if calculator_mode {
                // enter_calculator_mode handles AUMID, icon, tray hide, and show.
                let _ = crate::startup_auth::enter_calculator_mode_with(win.clone(), true);
            } else {
                // Use the same complete reveal path as the tray. The previous
                // bare show/unminimize sequence could report success while a
                // hidden/minimized WebView remained behind the foreground app.
                // A second launch is explicit user intent, so it must restore,
                // maximize, and force foreground the already-running window.
                crate::reveal_main_window(app);
                // Tray should be visible in non-calculator, non-hidden mode.
                let is_hidden = crate::wincommander_is_hidden();
                if let Some(tray) = app.tray_by_id("tray") {
                    let _ = tray.set_visible(!is_hidden);
                }
            }
            crate::log_message_src(
                "info",
                "core",
                &format!(
                    "[SessionInstance] relaunch show: calculator={} focus={}",
                    calculator_mode, is_focus
                ),
            );
        }
    }

    if is_direct_context_shred {
        let app_handle = app.clone();
        tauri::async_runtime::spawn(async move {
            crate::context_menu_shred::log_result(
                crate::context_menu_shred::execute(app_handle, paths).await,
            );
        });
    } else if !paths.is_empty() {
        let event = resolve_context_menu_event(|flag| parts.contains(&flag));
        if event == "safe-paste-requested" {
            queue_safe_paste_request(app, paths);
        } else {
            let _ = app.emit(event, &paths);
        }
    }
}

fn should_exit_for_elevation_handoff(
    requested: bool,
    primary_is_elevated: bool,
    calculator_locked: bool,
) -> bool {
    requested && !primary_is_elevated && !calculator_locked
}

fn should_reveal_existing_instance(parts: &[&str], primary_is_elevated: bool) -> bool {
    parts.contains(&"--focus")
        || (primary_is_elevated
            && parts.contains(&"--elevated-relaunch")
            && !parts.contains(&"--autostart")
            && !parts.contains(&"--minimized"))
}

#[cfg(test)]
mod resolve_context_menu_event_tests {
    use super::{
        duplicate_forward_arguments, instance_object_name, pipe_path, primary_pid_value_name,
        resolve_context_menu_event, should_exit_for_elevation_handoff,
        should_reveal_existing_instance, take_pending_safe_pastes,
    };
    use std::sync::Mutex;

    #[test]
    fn desktop_handoff_checks_the_real_image_session_and_token() {
        let pid = super::GetCurrentProcessId;
        let pid = unsafe { pid() };
        let session = super::current_session_id();
        let executable = std::env::current_exe().unwrap();
        assert_eq!(
            super::is_elevated_desktop_process(pid, session, &executable),
            crate::startup_elevation::is_current_process_elevated()
        );
        assert!(!super::is_elevated_desktop_process(pid, session ^ 1, &executable));
        assert!(!super::is_elevated_desktop_process(pid, session, &executable.with_extension("other")));
    }

    #[tokio::test]
    async fn failed_handoff_fallback_requests_normal_focus_on_the_preserved_pipe() {
        use tokio::{io::AsyncReadExt as _, net::windows::named_pipe::ServerOptions};

        let sid = u32::MAX;
        let mut server = ServerOptions::new().first_pipe_instance(true).create(pipe_path(sid)).unwrap();
        let request = tokio::task::spawn_blocking(move || super::focus_preserved_primary(sid, None));
        tokio::time::timeout(std::time::Duration::from_secs(5), async {
            server.connect().await.unwrap();
            let mut payload = [0; 16];
            let size = server.read(&mut payload).await.unwrap();
            assert_eq!(&payload[..size], b"--focus");
            assert!(request.await.unwrap());
        }).await.unwrap();
    }

    #[cfg(wincommander_dev_profile)]
    #[test]
    fn development_instance_channel_isolated_from_installed_release() {
        assert_eq!(instance_object_name(7, "lock"), "WinCommander_Dev_S7_lock");
        assert_eq!(pipe_path(7), r"\\.\pipe\WinCommander_Dev_S7_args");
        assert_eq!(primary_pid_value_name(7), "DevelopmentPrimaryPid_S7");
    }

    #[cfg(not(wincommander_dev_profile))]
    #[test]
    fn release_instance_channel_remains_backward_compatible() {
        assert_eq!(instance_object_name(7, "lock"), "WinCommander_S7_lock");
        assert_eq!(pipe_path(7), r"\\.\pipe\WinCommander_S7_args");
        assert_eq!(primary_pid_value_name(7), "PrimaryPid_S7");
    }

    #[test]
    fn three_simultaneous_sessions_have_independent_instance_channels_and_pid_records() {
        let sessions = [1, 2, 3];
        for (index, session) in sessions.iter().enumerate() {
            for other in &sessions[index + 1..] {
                assert_ne!(
                    instance_object_name(*session, "lock"),
                    instance_object_name(*other, "lock")
                );
                assert_ne!(pipe_path(*session), pipe_path(*other));
                assert_ne!(
                    primary_pid_value_name(*session),
                    primary_pid_value_name(*other)
                );
            }
        }
    }

    #[test]
    fn safe_paste_flag_maps_to_safe_paste_event() {
        assert_eq!(
            resolve_context_menu_event(|f| f == "--safe-paste"),
            "safe-paste-requested"
        );
    }

    #[test]
    fn scrub_flag_maps_to_scrub_event() {
        assert_eq!(
            resolve_context_menu_event(|f| f == "--scrub"),
            "scrub-requested"
        );
    }

    #[test]
    fn no_recognized_flag_falls_through_to_shred() {
        assert_eq!(resolve_context_menu_event(|_| false), "shred-requested");
    }

    #[test]
    fn only_a_normal_primary_exits_for_an_elevation_handoff() {
        assert!(should_exit_for_elevation_handoff(true, false, false));
        assert!(!should_exit_for_elevation_handoff(true, true, false));
        assert!(!should_exit_for_elevation_handoff(false, false, false));
        assert!(!should_exit_for_elevation_handoff(true, false, true));
    }

    #[test]
    fn pin_or_unknown_settings_keep_the_elevation_handoff_and_diagnostic_hidden() {
        assert!(super::calculator_allows_elevation_handoff(Some(false)));
        assert!(!super::calculator_allows_elevation_handoff(Some(true)));
        assert!(!super::calculator_allows_elevation_handoff(None));
    }

    #[test]
    fn elevated_relaunch_reveals_existing_elevated_primary_without_replacing_it() {
        let parts = ["--elevated-relaunch"];
        assert!(!should_exit_for_elevation_handoff(true, true, false));
        assert!(should_reveal_existing_instance(&parts, true));
        assert!(should_exit_for_elevation_handoff(true, false, false));
        assert!(!should_reveal_existing_instance(&parts, false));
    }

    #[test]
    fn ordinary_background_duplicates_do_not_become_explicit_reveals() {
        for elevated in [false, true] {
            for flags in [
                vec!["--autostart"],
                vec!["--minimized"],
                vec!["--elevated-relaunch", "--autostart"],
                vec![],
            ] {
                assert!(!should_reveal_existing_instance(&flags, elevated));
            }
            assert!(should_reveal_existing_instance(&["--focus"], elevated));
        }
    }

    #[test]
    fn elevated_logon_duplicates_do_not_forward_a_handoff_or_reveal() {
        assert_eq!(
            duplicate_forward_arguments(&[
                "app.exe".into(),
                "--elevated-relaunch".into(),
                "--autostart".into()
            ]),
            None
        );
        assert_eq!(
            duplicate_forward_arguments(&["app.exe".into()]),
            Some(vec!["--focus".into()])
        );
        assert_eq!(
            duplicate_forward_arguments(&["app.exe".into(), "--scrub".into(), "file.txt".into()]),
            Some(vec!["--scrub".into(), "file.txt".into()])
        );
    }

    #[test]
    fn update_relaunch_beside_a_running_primary_neither_reveals_nor_hands_off() {
        for args in [
            vec!["app.exe".to_string(), "--after-update".into()],
            vec![
                "app.exe".to_string(),
                "--elevated-relaunch".into(),
                "--after-update".into(),
            ],
        ] {
            assert_eq!(duplicate_forward_arguments(&args), None);
        }
    }

    #[test]
    fn safe_paste_takes_priority_if_both_flags_present() {
        // Should never occur in practice (mutually exclusive verbs), but if
        // it ever did, pasting into a folder must never shred it.
        assert_eq!(
            resolve_context_menu_event(|f| f == "--safe-paste" || f == "--scrub"),
            "safe-paste-requested"
        );
    }

    #[test]
    fn safe_paste_queue_drains_each_pending_request_exactly_once() {
        let pending = Mutex::new(vec![
            vec![r"C:\Drop".to_string()],
            vec![r"D:\Transfer".to_string(), r"D:\Archive".to_string()],
        ]);

        assert_eq!(
            take_pending_safe_pastes(&pending),
            vec![
                vec![r"C:\Drop".to_string()],
                vec![r"D:\Transfer".to_string(), r"D:\Archive".to_string()],
            ]
        );
        assert!(
            take_pending_safe_pastes(&pending).is_empty(),
            "a second drain must not run the same Safe Paste again"
        );
    }
}
