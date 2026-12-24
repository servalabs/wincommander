// SPDX-License-Identifier: AGPL-3.0-or-later
//! Whether the person searching may list a folder, decided by Windows as that person.
//!
//! A directory is opened for `FILE_LIST_DIRECTORY` while this thread impersonates the
//! authenticated pipe client, so the answer includes the folder's ACL, group membership,
//! deny entries, filter drivers and anything else the file system applies. An `AccessCheck`
//! against the folder's descriptor was rejected: the service reads descriptors as SYSTEM,
//! which this product's own folders do not always grant, and it would miss everything that
//! lives outside the descriptor. Only the open is made, never a listing.
//!
//! Three choices keep the open honest:
//! - It is a native `NtOpenFile` without backup intent, so a caller whose token carries
//!   `SeBackupPrivilege` gets no bypass that Explorer would not give them.
//! - The path is rooted at `\GLOBAL??\`. Under impersonation `\??\C:` resolves through the
//!   caller's own device map, where a standard user can define a `C:` of their own and
//!   have the check run against a folder they can list.
//! - `FILE_OPEN_REPARSE_POINT` checks a cloud placeholder or link as it is, with no
//!   hydration and no provider callback.
//!
//! Ancestors are not checked: a caller who can list the parent but not the grandparent
//! passes, as they would in Explorer, because Windows grants traverse through ancestors by
//! default (`SeChangeNotifyPrivilege`). A token without that privilege fails the open, which
//! only hides more. Every failure of any kind is a refusal. Paths and names are never logged.
//!
//! The budget is wall-clock time from the first folder check of a search to the end of that
//! search, so it also covers any deeper re-scan the engine makes in between. The engine asks
//! `has_budget` before such a re-scan and does not start one once the budget is spent.
use std::time::{Duration, Instant};

use wincmd_fileindex::{FolderGate, Verdict};
use windows_sys::Wdk::Foundation::OBJECT_ATTRIBUTES;
use windows_sys::Wdk::Storage::FileSystem::{
    NtOpenFile, FILE_DIRECTORY_FILE, FILE_OPEN_REPARSE_POINT, FILE_SYNCHRONOUS_IO_NONALERT,
};
use windows_sys::Win32::Foundation::{
    CloseHandle, DuplicateHandle, DUPLICATE_SAME_ACCESS, HANDLE, OBJ_CASE_INSENSITIVE,
    UNICODE_STRING,
};
use windows_sys::Win32::Storage::FileSystem::{
    FILE_LIST_DIRECTORY, FILE_SHARE_DELETE, FILE_SHARE_READ, FILE_SHARE_WRITE, SYNCHRONIZE,
};
use windows_sys::Win32::System::Threading::GetCurrentProcess;
use windows_sys::Win32::System::IO::IO_STATUS_BLOCK;

use crate::vault_access::with_caller_impersonation;

#[cfg(test)]
#[path = "file_index_host_access_tests.rs"]
mod tests;

/// The longest one search spends on folder checks, counted from the first. Checks are
/// microseconds on a healthy disk; this bounds a stalled one.
pub(crate) const SEARCH_BUDGET: Duration = Duration::from_millis(1500);

/// A token handle this module owns, so it outlives the pipe peer it was copied from.
struct OwnedToken(HANDLE);

// SAFETY: a token handle is a kernel object reference; nothing here shares it unsynchronised.
unsafe impl Send for OwnedToken {}

impl Drop for OwnedToken {
    fn drop(&mut self) {
        unsafe { CloseHandle(self.0) };
    }
}

/// The time left for checks. It starts at the first check so a slow table refresh does not
/// spend it.
struct Budget {
    length: Duration,
    deadline: Option<Instant>,
}

impl Budget {
    /// Starts the clock if it has not started.
    fn is_spent(&mut self, now: Instant) -> bool {
        let length = self.length;
        now >= *self.deadline.get_or_insert(now + length)
    }

    /// Never starts the clock: a search that has not asked yet has spent nothing.
    fn has_run_out(&self, now: Instant) -> bool {
        self.deadline.is_some_and(|deadline| now >= deadline)
    }
}

pub(crate) struct CallerFolderGate {
    token: OwnedToken,
    budget: Budget,
}

impl CallerFolderGate {
    /// `token` is the authenticated pipe peer's token. It is copied, never borrowed: the
    /// search runs on another thread and may outlive the connection's reference to it.
    /// `None` when the copy fails, and the caller must then refuse the search.
    pub(crate) fn from_peer_token(token: HANDLE, budget: Duration) -> Option<Self> {
        if token.is_null() {
            return None;
        }
        let mut copy = std::ptr::null_mut();
        let copied = unsafe {
            DuplicateHandle(
                GetCurrentProcess(),
                token,
                GetCurrentProcess(),
                &mut copy,
                0,
                0,
                DUPLICATE_SAME_ACCESS,
            )
        };
        (copied != 0 && !copy.is_null()).then(|| Self {
            token: OwnedToken(copy),
            budget: Budget { length: budget, deadline: None },
        })
    }
}

impl FolderGate for CallerFolderGate {
    fn check(&mut self, folder: &str) -> Verdict {
        if self.budget.is_spent(Instant::now()) {
            return Verdict::Stop;
        }
        let Some(mut path) = global_path(folder) else {
            return Verdict::Deny;
        };
        match with_caller_impersonation(self.token.0, || Ok(can_list(&mut path))) {
            Ok(true) => Verdict::Allow,
            _ => Verdict::Deny,
        }
    }

    fn has_budget(&mut self) -> bool {
        !self.budget.has_run_out(Instant::now())
    }
}

/// `C:\Users\x` as `\GLOBAL??\C:\Users\x`, in UTF-16. Only drive-absolute folders exist on
/// an indexed volume; anything else, and anything too long for a native name, is `None`.
/// So is any path containing U+FFFD: the index decodes an unpaired surrogate in a file name
/// as U+FFFD, so such a path could name a different real folder than the one it came from.
pub(crate) fn global_path(folder: &str) -> Option<Vec<u16>> {
    let bytes = folder.as_bytes();
    let is_drive_absolute = bytes.len() >= 3
        && bytes[0].is_ascii_alphabetic()
        && bytes[1] == b':'
        && bytes[2] == b'\\';
    if !is_drive_absolute || folder.contains(['\0', '\u{FFFD}']) {
        return None;
    }
    let rooted = format!(r"\GLOBAL??\{}:{}", bytes[0].to_ascii_uppercase() as char, &folder[2..]);
    let wide: Vec<u16> = rooted.encode_utf16().collect();
    (wide.len() <= usize::from(u16::MAX) / 2).then_some(wide)
}

/// Runs on a thread that is impersonating the caller.
fn can_list(path: &mut [u16]) -> bool {
    let bytes = (path.len() * 2) as u16;
    let name = UNICODE_STRING { Length: bytes, MaximumLength: bytes, Buffer: path.as_mut_ptr() };
    let attributes = OBJECT_ATTRIBUTES {
        Length: std::mem::size_of::<OBJECT_ATTRIBUTES>() as u32,
        ObjectName: &name,
        Attributes: OBJ_CASE_INSENSITIVE,
        ..Default::default()
    };
    let mut handle = std::ptr::null_mut();
    let mut status = IO_STATUS_BLOCK::default();
    // SAFETY: every pointer stays valid for the call; a returned handle is closed below.
    let result = unsafe {
        NtOpenFile(
            &mut handle,
            FILE_LIST_DIRECTORY | SYNCHRONIZE,
            &attributes,
            &mut status,
            FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
            FILE_DIRECTORY_FILE | FILE_SYNCHRONOUS_IO_NONALERT | FILE_OPEN_REPARSE_POINT,
        )
    };
    if result >= 0 && !handle.is_null() {
        unsafe { CloseHandle(handle) };
        return true;
    }
    false
}
