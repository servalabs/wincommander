// SPDX-License-Identifier: AGPL-3.0-or-later
// src-tauri/commander-free/src/rollout_admin/os_probes.rs
//
// Windows probes for administrator mode, moved out of rollout_admin.rs unchanged: whether the
// workstation is locked, and the elevated relaunch. Non-Windows builds get inert stubs.

// ---------------------------------------------------------------------------------------------
// Windows probes
// ---------------------------------------------------------------------------------------------

#[cfg(windows)]
pub(super) fn workstation_is_locked() -> bool {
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
pub(super) fn workstation_is_locked() -> bool {
    false
}

/// Ask Windows to start an elevated copy of this app. Windows shows the consent or credential
/// prompt; declining or failing returns an error and starts nothing.
#[cfg(windows)]
pub(super) fn launch_elevated_copy() -> Result<(), String> {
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
pub(super) fn launch_elevated_copy() -> Result<(), String> {
    Err("Administrator mode needs Windows.".to_string())
}
