//! Rewriting a folder's owner and ACL (the repair half of
//! `paths_machine_security.rs`).

use super::windows_acl::{handle_is_admin_only, Local, READ_CONTROL};
use super::OBJECT_WRITE_MASK;
use std::fs::File;
use std::os::windows::fs::{MetadataExt, OpenOptionsExt};
use std::os::windows::io::AsRawHandle;
use std::path::Path;
use windows_sys::Win32::{
    Foundation::{CloseHandle, HANDLE, LUID},
    Security::{
        AdjustTokenPrivileges,
        Authorization::ConvertStringSecurityDescriptorToSecurityDescriptorW,
        LookupPrivilegeValueW, SetKernelObjectSecurity, DACL_SECURITY_INFORMATION,
        LUID_AND_ATTRIBUTES, OWNER_SECURITY_INFORMATION, PROTECTED_DACL_SECURITY_INFORMATION,
        SE_PRIVILEGE_ENABLED, TOKEN_ADJUST_PRIVILEGES, TOKEN_PRIVILEGES, TOKEN_QUERY,
    },
    Storage::FileSystem::{
        FILE_ATTRIBUTE_DIRECTORY, FILE_ATTRIBUTE_REPARSE_POINT, FILE_FLAG_BACKUP_SEMANTICS,
        FILE_FLAG_OPEN_REPARSE_POINT, FILE_READ_ATTRIBUTES, FILE_SHARE_DELETE, FILE_SHARE_READ,
        FILE_SHARE_WRITE,
    },
    System::Threading::{GetCurrentProcess, OpenProcessToken},
};

const WRITE_DAC: u32 = 0x0004_0000;
const WRITE_OWNER: u32 = 0x0008_0000;
const SDDL_REVISION_1: u32 = 1;
/// Deeper than any real executable folder; a deeper tree is hostile.
const MAX_DEPTH: usize = 24;

/// Owner Administrators, protected DACL: SYSTEM and Administrators full
/// control (0x1f01ff) and, where the folder allows it, Users read and
/// execute (0x1200a9). Folders inherit to new children; files do not.
fn descriptor(directory: bool, users_read: bool) -> String {
    let inherit = if directory { "OICI" } else { "" };
    let users = if users_read { format!("(A;{inherit};0x1200a9;;;BU)") } else { String::new() };
    format!("O:BAD:P(A;{inherit};0x1f01ff;;;SY)(A;{inherit};0x1f01ff;;;BA){users}")
}

/// Enables the privileges that let an administrator open and re-own
/// another account's folder, and switches them off again afterwards.
struct Privileges(Vec<LUID>);

impl Privileges {
    fn enable() -> Self {
        let mut enabled = Vec::new();
        for name in ["SeTakeOwnershipPrivilege", "SeRestorePrivilege", "SeBackupPrivilege"] {
            let wide: Vec<u16> = name.encode_utf16().chain(Some(0)).collect();
            let mut luid = LUID { LowPart: 0, HighPart: 0 };
            // SAFETY: `wide` is NUL-terminated and `luid` is a valid out parameter.
            if unsafe { LookupPrivilegeValueW(std::ptr::null(), wide.as_ptr(), &mut luid) } != 0
                && Self::set(&luid, SE_PRIVILEGE_ENABLED)
            {
                enabled.push(luid);
            }
        }
        Self(enabled)
    }

    fn set(luid: &LUID, attributes: u32) -> bool {
        // SAFETY: the token handle is closed on every path and the
        // privilege structure lives for the call.
        unsafe {
            let mut token: HANDLE = std::ptr::null_mut();
            if OpenProcessToken(GetCurrentProcess(), TOKEN_ADJUST_PRIVILEGES | TOKEN_QUERY, &mut token) == 0 {
                return false;
            }
            let privileges = TOKEN_PRIVILEGES {
                PrivilegeCount: 1,
                Privileges: [LUID_AND_ATTRIBUTES { Luid: *luid, Attributes: attributes }],
            };
            let ok = AdjustTokenPrivileges(token, 0, &privileges, 0, std::ptr::null_mut(), std::ptr::null_mut()) != 0;
            CloseHandle(token);
            ok
        }
    }
}

impl Drop for Privileges {
    fn drop(&mut self) {
        for luid in &self.0 {
            Self::set(luid, 0);
        }
    }
}

fn open_for_repair(path: &Path, share: u32) -> std::io::Result<File> {
    std::fs::OpenOptions::new()
        .access_mode(FILE_READ_ATTRIBUTES | READ_CONTROL | WRITE_DAC | WRITE_OWNER)
        .share_mode(share)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT)
        .open(path)
}

fn attributes(file: &File) -> std::io::Result<u32> {
    file.metadata().map(|metadata| metadata.file_attributes())
}

/// Replace the owner and DACL through the open handle. This does not
/// propagate to children, so it cannot reach anything the handle does not.
fn lock(file: &File, directory: bool, users_read: bool) -> Result<(), String> {
    let text: Vec<u16> = descriptor(directory, users_read).encode_utf16().chain(Some(0)).collect();
    let mut sd = std::ptr::null_mut();
    // SAFETY: `text` is NUL-terminated; Windows allocates `sd`, freed by the guard.
    if unsafe {
        ConvertStringSecurityDescriptorToSecurityDescriptorW(text.as_ptr(), SDDL_REVISION_1, &mut sd, std::ptr::null_mut())
    } == 0
    {
        return Err("could not build the folder security descriptor".into());
    }
    let _sd = Local(sd);
    // SAFETY: the handle is open with WRITE_DAC/WRITE_OWNER; `sd` is a valid descriptor.
    let applied = unsafe {
        SetKernelObjectSecurity(
            file.as_raw_handle(),
            OWNER_SECURITY_INFORMATION | DACL_SECURITY_INFORMATION | PROTECTED_DACL_SECURITY_INFORMATION,
            sd,
        )
    };
    if applied == 0 {
        return Err(format!("could not set owner and permissions: {}", std::io::Error::last_os_error()));
    }
    Ok(())
}

fn remove_entry(path: &Path, attributes: u32) -> std::io::Result<()> {
    // A link (file or directory) is removed itself; its target is untouched.
    if attributes & FILE_ATTRIBUTE_DIRECTORY != 0 {
        std::fs::remove_dir(path)
    } else {
        std::fs::remove_file(path)
    }
}

/// Open `path` as a real, non-link directory this process may lock. A link
/// or file squatting on the name is deleted and a fresh folder created.
fn open_plain_dir(path: &Path) -> Result<File, String> {
    for _ in 0..3 {
        match open_for_repair(path, FILE_SHARE_READ | FILE_SHARE_WRITE) {
            Ok(file) => {
                let attributes = attributes(&file).map_err(|error| error.to_string())?;
                if attributes & FILE_ATTRIBUTE_DIRECTORY != 0 && attributes & FILE_ATTRIBUTE_REPARSE_POINT == 0 {
                    return Ok(file);
                }
                drop(file);
                remove_entry(path, attributes)
                    .map_err(|error| format!("cannot remove {}: {error}", path.display()))?;
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                std::fs::create_dir(path).map_err(|error| format!("cannot create {}: {error}", path.display()))?;
            }
            Err(error) => return Err(format!("cannot open {}: {error}", path.display())),
        }
    }
    Err(format!("{} could not be replaced by a plain folder", path.display()))
}

pub(super) fn repair(path: &Path, is_root: bool, users_read: bool) -> Result<(), String> {
    let _privileges = Privileges::enable();
    let dir = open_plain_dir(path)?;
    lock(&dir, true, users_read).map_err(|error| format!("{}: {error}", path.display()))?;
    if is_root {
        return Ok(());
    }
    let mut errors = Vec::new();
    walk(path, users_read, false, 0, &mut errors);
    drop(dir);
    if errors.is_empty() {
        Ok(())
    } else {
        Err(errors.join("; "))
    }
}

pub(super) fn adopt_file(path: &Path, users_read: bool) -> Result<(), String> {
    let _privileges = Privileges::enable();
    let file = open_for_repair(path, FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE)
        .map_err(|error| format!("cannot open {}: {error}", path.display()))?;
    let attributes = attributes(&file).map_err(|error| error.to_string())?;
    if attributes & (FILE_ATTRIBUTE_DIRECTORY | FILE_ATTRIBUTE_REPARSE_POINT) != 0 {
        return Err(format!("{} is not a plain file", path.display()));
    }
    lock(&file, false, users_read).map_err(|error| format!("{}: {error}", path.display()))
}

/// `purge` deletes everything below `dir`; otherwise a child survives only
/// if it was administrator-only before this repair touched it.
fn walk(dir: &Path, users_read: bool, purge: bool, depth: usize, errors: &mut Vec<String>) {
    if depth > MAX_DEPTH {
        errors.push(format!("{} is nested too deeply", dir.display()));
        return;
    }
    let entries = match std::fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(error) => {
            errors.push(format!("cannot list {}: {error}", dir.display()));
            return;
        }
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if let Err(error) = visit(&path, users_read, purge, depth, errors) {
            errors.push(format!("{}: {error}", path.display()));
        }
    }
}

fn visit(path: &Path, users_read: bool, purge: bool, depth: usize, errors: &mut Vec<String>) -> Result<(), String> {
    let listed = match std::fs::symlink_metadata(path) {
        Ok(metadata) => metadata.file_attributes(),
        // Removed by its own owner since it was listed; nothing to repair.
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(error.to_string()),
    };
    if listed & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
        return remove_entry(path, listed).map_err(|error| format!("cannot remove link: {error}"));
    }
    let directory = listed & FILE_ATTRIBUTE_DIRECTORY != 0;
    // A directory is held without delete sharing while it is walked, so it
    // cannot be renamed away and replaced under the path being listed.
    let share = if directory {
        FILE_SHARE_READ | FILE_SHARE_WRITE
    } else {
        FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE
    };
    let file = open_for_repair(path, share).map_err(|error| format!("cannot open: {error}"))?;
    let opened = attributes(&file).map_err(|error| error.to_string())?;
    if opened & FILE_ATTRIBUTE_REPARSE_POINT != 0 || (opened & FILE_ATTRIBUTE_DIRECTORY != 0) != directory {
        // Swapped between the listing and the open: do not touch it.
        return Err("changed while it was being repaired".into());
    }
    let keep = !purge && handle_is_admin_only(&file, OBJECT_WRITE_MASK).unwrap_or(false);
    if directory {
        lock(&file, true, users_read)?;
        walk(path, users_read, !keep, depth + 1, errors);
        if !keep {
            drop(file);
            std::fs::remove_dir(path).map_err(|error| format!("cannot remove folder: {error}"))?;
        }
    } else if keep {
        lock(&file, false, users_read)?;
    } else {
        drop(file);
        std::fs::remove_file(path).map_err(|error| format!("cannot remove file: {error}"))?;
    }
    Ok(())
}

#[cfg(test)]
pub(super) fn repair_for_test(path: &Path, users_read: bool) -> Result<(), String> {
    repair(path, false, users_read)
}
