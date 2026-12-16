// SPDX-License-Identifier: AGPL-3.0-or-later
//! Ownership and ACL checks for machine folders that hold executables.
//!
//! ProgramData lets a standard user create folders. A user who pre-creates
//! `WinCommander\bin` (or another executable folder) owns it and keeps
//! WRITE_DAC even after the installer resets the root, so anything the
//! service or an elevated process later runs from it would be theirs. Like the
//! Pro guard installer's `Assert-GuardDataRoot`, a folder is accepted only
//! when its owner is SYSTEM, Administrators or TrustedInstaller and no other
//! account has write access. An elevated or SYSTEM process repairs a
//! non-compliant folder; any other process refuses to use it.
//!
//! The repair never lets a path-based tool recurse: `takeown /R` and
//! `icacls /T` follow junctions, so a link planted inside the folder would
//! have made the elevated process re-own or re-permission whatever it points
//! at. Instead every object is opened with `FILE_FLAG_OPEN_REPARSE_POINT`,
//! its type is read from that same handle, and its security descriptor is set
//! through that handle (`SetKernelObjectSecurity`, which does not propagate).
//! A folder is locked before its children are listed, so a standard user
//! cannot add or swap entries while the walk runs. Reparse points are deleted
//! (the link, never its target). A child is kept only when it is itself owned
//! by an administrator account with no foreign write access, which shows a
//! standard user could not have created or edited it; everything else is
//! deleted, so a planted file does not become trusted by the folder's new
//! owner.

use std::path::{Path, PathBuf};

/// Executable folders below the machine root (relative, `\`-separated).
pub(crate) const MACHINE_EXECUTABLE_SUBDIRS: [&str; 6] = [
    "bin",
    r"bin\engine",
    "fleet-tools",
    "remote-support",
    "Scanner",
    "ShellPriority",
];

/// Folders whose consumers require SYSTEM and Administrators only, with no
/// `Users` entry at all (Pro's Scanner setup refuses any other account on its
/// root; Fleet-tools and ShellPriority are written and run only by SYSTEM or
/// an administrator). Every other folder gives `Users` read and execute, as
/// the machine root does.
const ADMIN_ONLY_FOLDERS: [&str; 3] = ["fleet-tools", "Scanner", "ShellPriority"];

fn users_may_read(path: &Path) -> bool {
    !path
        .file_name()
        .is_some_and(|name| ADMIN_ONLY_FOLDERS.iter().any(|folder| name.eq_ignore_ascii_case(folder)))
}

/// Write-class rights: GENERIC_ALL/WRITE, WRITE_OWNER, WRITE_DAC, DELETE,
/// FILE_WRITE_DATA/ADD_FILE, APPEND_DATA/ADD_SUBDIRECTORY, WRITE_EA,
/// DELETE_CHILD and WRITE_ATTRIBUTES. Mirrors commander-svc's verifier.
#[cfg(windows)]
const WRITE_MASK: u32 = OBJECT_WRITE_MASK;
#[cfg(windows)]
const TRUSTED_INSTALLER_SID: &str =
    "S-1-5-80-956008885-3418522649-1831038044-1853292631-2271478464";

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum FolderTrust {
    Missing,
    AdminOnly,
    Untrusted,
}

static REPAIR_FAILURES: std::sync::Mutex<Vec<String>> = std::sync::Mutex::new(Vec::new());

fn note_failure(message: String) {
    // Not log_message: logging reads settings, which re-enters machine_data_dir.
    eprintln!("[Paths] machine folder repair: {message}");
    if let Ok(mut failures) = REPAIR_FAILURES.lock() {
        if failures.len() < 32 {
            failures.push(message);
        }
    }
}

/// Failures recorded by earlier repair attempts in this process.
pub(crate) fn repair_failures() -> Vec<String> {
    REPAIR_FAILURES.lock().map(|failures| failures.clone()).unwrap_or_default()
}

/// Verify `path`; repair it when this process may, otherwise refuse.
pub(crate) fn require_admin_only_dir(path: &Path) -> Result<(), String> {
    match inspect(path)? {
        FolderTrust::Missing | FolderTrust::AdminOnly => Ok(()),
        FolderTrust::Untrusted if process_may_repair() => {
            repair(path)?;
            match inspect(path)? {
                FolderTrust::AdminOnly => Ok(()),
                _ => Err(format!("{} is still not administrator-only after repair", path.display())),
            }
        }
        FolderTrust::Untrusted => Err(format!(
            "{} is not owned by an administrator; open WinCommander as administrator once to repair it",
            path.display()
        )),
    }
}

/// Elevated/SYSTEM startup pass over the root and every executable folder.
pub(crate) fn repair_machine_folders(root: &Path) {
    if !process_may_repair() {
        return;
    }
    // The root goes first and gates the rest: until it is locked, a standard
    // user who owns it can still swap the folders below it.
    if let Err(error) = require_admin_only_dir(root) {
        note_failure(error);
        return;
    }
    for dir in subdirs(root) {
        if let Err(error) = require_admin_only_dir(&dir) {
            note_failure(error);
        }
    }
}

fn process_may_repair() -> bool {
    #[cfg(windows)]
    {
        crate::process_privileges::current_process_elevation() == Ok(true)
    }
    #[cfg(not(windows))]
    {
        false
    }
}

pub(crate) fn inspect(path: &Path) -> Result<FolderTrust, String> {
    #[cfg(windows)]
    {
        windows_acl::inspect(path, WRITE_MASK)
    }
    #[cfg(not(windows))]
    {
        Ok(if path.exists() { FolderTrust::AdminOnly } else { FolderTrust::Missing })
    }
}

/// Every access right: any other account holding any of them breaks a private folder or file.
#[cfg(windows)]
const ANY_RIGHT_MASK: u32 = u32::MAX;

/// Like `inspect`, for a folder with its own consumers: `users_read` false = SYSTEM and
/// Administrators only, with no right at all for anyone else (secrets live there).
pub(crate) fn inspect_dir(path: &Path, users_read: bool) -> Result<FolderTrust, String> {
    #[cfg(windows)]
    {
        windows_acl::inspect(path, if users_read { WRITE_MASK } else { ANY_RIGHT_MASK })
    }
    #[cfg(not(windows))]
    {
        let _ = users_read;
        inspect(path)
    }
}

/// Elevated or SYSTEM: may take a folder over.
pub(crate) fn can_repair() -> bool {
    process_may_repair()
}

/// Reset one folder's owner and rights to SYSTEM and Administrators (plus Users read when
/// `users_read`), delete links and every child that was not already administrator-only.
pub(crate) fn repair_dir(path: &Path, users_read: bool) -> Result<(), String> {
    #[cfg(windows)]
    {
        windows_repair::repair(path, false, users_read)
    }
    #[cfg(not(windows))]
    {
        let _ = (path, users_read);
        Ok(())
    }
}

/// A file opened without following links is trusted when it is a plain, single-link file whose
/// owner is SYSTEM or an administrator and that no other account can write (`private`: or read).
pub(crate) fn file_is_trusted(file: &std::fs::File, private: bool) -> bool {
    #[cfg(windows)]
    {
        use windows_sys::Win32::Storage::FileSystem::{FILE_ATTRIBUTE_DIRECTORY, FILE_ATTRIBUTE_REPARSE_POINT};
        let Ok((attributes, links)) = windows_acl::file_attributes_and_links(file) else { return false };
        attributes & (FILE_ATTRIBUTE_DIRECTORY | FILE_ATTRIBUTE_REPARSE_POINT) == 0
            && links == 1
            && handle_is_admin_only(file, if private { ANY_RIGHT_MASK } else { WRITE_MASK }).unwrap_or(false)
    }
    #[cfg(not(windows))]
    {
        let _ = (file, private);
        false
    }
}

/// The root keeps its user data: only its own owner and ACL are reset. An
/// executable folder is walked through handles (see the module comment).
fn repair(path: &Path) -> Result<(), String> {
    let is_root = path
        .file_name()
        .is_some_and(|name| name.eq_ignore_ascii_case(crate::paths::APP_DIR_NAME));
    #[cfg(windows)]
    {
        windows_repair::repair(path, is_root, users_may_read(path))
    }
    #[cfg(not(windows))]
    {
        let _ = (path, is_root);
        Ok(())
    }
}

/// Give a file this elevated process just wrote the administrator-only owner
/// and ACL. A token whose default owner is the user would otherwise leave
/// it as untrusted as a planted file.
pub(crate) fn adopt_admin_file(path: &Path, users_read: bool) -> Result<(), String> {
    #[cfg(windows)]
    {
        windows_repair::adopt_file(path, users_read)
    }
    #[cfg(not(windows))]
    {
        let _ = (path, users_read);
        Ok(())
    }
}

/// Rights that would let a non-administrator replace or rename an object
/// through an ancestor folder: GENERIC_ALL/WRITE, WRITE_OWNER, WRITE_DAC,
/// DELETE and DELETE_CHILD. Creating new sibling folders (as `C:\` and
/// ProgramData allow) is not among them.
pub(crate) const ANCESTOR_WRITE_MASK: u32 = 0x500d_0040;
/// Every write-class right; used for an executable and its own folder.
pub(crate) const OBJECT_WRITE_MASK: u32 = 0x500d_0156;

/// True when the opened object is owned by SYSTEM/Administrators/
/// TrustedInstaller and no other account holds a right in `mask`.
pub(crate) fn handle_is_admin_only(file: &std::fs::File, mask: u32) -> Result<bool, String> {
    #[cfg(windows)]
    {
        windows_acl::handle_is_admin_only(file, mask)
    }
    #[cfg(not(windows))]
    {
        let _ = (file, mask);
        Ok(true)
    }
}

/// `S-1-5-…` of the process token's user, never `%USERNAME%`.
pub(crate) fn current_user_sid() -> Option<String> {
    #[cfg(windows)]
    {
        windows_acl::current_user_sid()
    }
    #[cfg(not(windows))]
    {
        None
    }
}

pub(crate) fn subdirs(root: &Path) -> Vec<PathBuf> {
    MACHINE_EXECUTABLE_SUBDIRS.iter().map(|sub| root.join(sub)).collect()
}

#[cfg(windows)]
#[path = "paths_machine_security_acl.rs"]
mod windows_acl;
#[cfg(windows)]
#[path = "paths_machine_security_repair.rs"]
mod windows_repair;

#[cfg(all(test, windows))]
#[path = "paths_machine_security_tests.rs"]
mod tests;
