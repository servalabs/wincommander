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
        windows_impl::inspect(path)
    }
    #[cfg(not(windows))]
    {
        Ok(if path.exists() { FolderTrust::AdminOnly } else { FolderTrust::Missing })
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
        windows_impl::repair(path, is_root, users_may_read(path))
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
        windows_impl::adopt_file(path, users_read)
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
        windows_impl::handle_is_admin_only(file, mask)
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
        windows_impl::current_user_sid()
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
mod windows_impl {
    use super::{FolderTrust, OBJECT_WRITE_MASK, TRUSTED_INSTALLER_SID, WRITE_MASK};
    use std::fs::File;
    use std::os::windows::fs::{MetadataExt, OpenOptionsExt};
    use std::os::windows::io::AsRawHandle;
    use std::path::Path;
    use windows_sys::Win32::{
        Foundation::{CloseHandle, LocalFree, HANDLE, LUID},
        Security::{
            AdjustTokenPrivileges,
            Authorization::{
                ConvertSidToStringSidW, ConvertStringSecurityDescriptorToSecurityDescriptorW,
                ConvertStringSidToSidW, GetSecurityInfo, SE_FILE_OBJECT,
            },
            CreateWellKnownSid, EqualSid, GetAce, GetTokenInformation, IsValidSid,
            LookupPrivilegeValueW, SetKernelObjectSecurity, TokenUser, WinBuiltinAdministratorsSid,
            WinLocalSystemSid, ACCESS_ALLOWED_ACE, ACE_HEADER, ACL, DACL_SECURITY_INFORMATION,
            INHERIT_ONLY_ACE, LUID_AND_ATTRIBUTES, OWNER_SECURITY_INFORMATION,
            PROTECTED_DACL_SECURITY_INFORMATION, SE_PRIVILEGE_ENABLED, TOKEN_ADJUST_PRIVILEGES,
            TOKEN_PRIVILEGES, TOKEN_QUERY, TOKEN_USER,
        },
        Storage::FileSystem::{
            FILE_ATTRIBUTE_DIRECTORY, FILE_ATTRIBUTE_REPARSE_POINT, FILE_FLAG_BACKUP_SEMANTICS,
            FILE_FLAG_OPEN_REPARSE_POINT, FILE_READ_ATTRIBUTES, FILE_SHARE_DELETE, FILE_SHARE_READ,
            FILE_SHARE_WRITE,
        },
        System::Threading::{GetCurrentProcess, OpenProcessToken},
    };

    const READ_CONTROL: u32 = 0x0002_0000;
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

    struct Local(*mut core::ffi::c_void);
    impl Drop for Local {
        fn drop(&mut self) {
            unsafe { LocalFree(self.0) };
        }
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

    pub(super) fn inspect(path: &Path) -> Result<FolderTrust, String> {
        let file = match std::fs::OpenOptions::new()
            .access_mode(FILE_READ_ATTRIBUTES | READ_CONTROL)
            .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE)
            .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT)
            .open(path)
        {
            Ok(file) => file,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(FolderTrust::Missing),
            Err(error) => return Err(format!("cannot inspect {}: {error}", path.display())),
        };
        let attributes = file.metadata().map_err(|error| error.to_string())?.file_attributes();
        if attributes & FILE_ATTRIBUTE_DIRECTORY == 0 || attributes & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
            return Ok(FolderTrust::Untrusted);
        }
        Ok(if handle_is_admin_only(&file, WRITE_MASK)? { FolderTrust::AdminOnly } else { FolderTrust::Untrusted })
    }

    unsafe fn admin_only(owner: *mut core::ffi::c_void, acl: *mut ACL, mask: u32) -> Result<bool, String> {
        let mut system = [0u32; 17];
        let mut admins = [0u32; 17];
        let mut length = 68;
        if CreateWellKnownSid(WinLocalSystemSid, std::ptr::null_mut(), system.as_mut_ptr().cast(), &mut length) == 0 {
            return Err("SYSTEM SID unavailable".into());
        }
        length = 68;
        if CreateWellKnownSid(WinBuiltinAdministratorsSid, std::ptr::null_mut(), admins.as_mut_ptr().cast(), &mut length) == 0 {
            return Err("Administrators SID unavailable".into());
        }
        let text: Vec<u16> = TRUSTED_INSTALLER_SID.encode_utf16().chain(Some(0)).collect();
        let mut installer = std::ptr::null_mut();
        if ConvertStringSidToSidW(text.as_ptr(), &mut installer) == 0 {
            return Err("TrustedInstaller SID unavailable".into());
        }
        let _installer = Local(installer);
        let trusted = |sid: *mut core::ffi::c_void| {
            EqualSid(sid, system.as_ptr().cast_mut().cast()) != 0
                || EqualSid(sid, admins.as_ptr().cast_mut().cast()) != 0
                || EqualSid(sid, installer) != 0
        };
        // A null DACL grants everyone full access.
        if owner.is_null() || !trusted(owner) || acl.is_null() {
            return Ok(false);
        }
        for index in 0..(*acl).AceCount {
            let mut entry = std::ptr::null_mut();
            if GetAce(acl, index as u32, &mut entry) == 0 || entry.is_null() {
                return Ok(false);
            }
            let header = &*entry.cast::<ACE_HEADER>();
            if u32::from(header.AceFlags) & INHERIT_ONLY_ACE != 0 {
                continue;
            }
            match header.AceType {
                0 => {}
                // Deny ACEs only remove access.
                1 => continue,
                _ => return Ok(false),
            }
            let offset = std::mem::offset_of!(ACCESS_ALLOWED_ACE, SidStart);
            let size = usize::from(header.AceSize);
            if size < offset + 8 {
                return Ok(false);
            }
            let sid_bytes = entry.cast::<u8>().add(offset);
            if offset + 8 + usize::from(*sid_bytes.add(1)) * 4 > size {
                return Ok(false);
            }
            let ace = &*entry.cast::<ACCESS_ALLOWED_ACE>();
            let sid = std::ptr::addr_of!(ace.SidStart).cast_mut().cast();
            if IsValidSid(sid) == 0 {
                return Ok(false);
            }
            if ace.Mask & mask != 0 && !trusted(sid) {
                return Ok(false);
            }
        }
        Ok(true)
    }

    pub(super) fn handle_is_admin_only(file: &File, mask: u32) -> Result<bool, String> {
        // SAFETY: `file` keeps the handle open; the guard frees the descriptor.
        unsafe {
            let mut owner = std::ptr::null_mut();
            let mut acl: *mut ACL = std::ptr::null_mut();
            let mut descriptor = std::ptr::null_mut();
            if GetSecurityInfo(
                file.as_raw_handle(),
                SE_FILE_OBJECT,
                OWNER_SECURITY_INFORMATION | DACL_SECURITY_INFORMATION,
                &mut owner,
                std::ptr::null_mut(),
                &mut acl,
                std::ptr::null_mut(),
                &mut descriptor,
            ) != 0
            {
                return Err("cannot read the ACL of an opened file".into());
            }
            let _descriptor = Local(descriptor);
            admin_only(owner, acl, mask)
        }
    }

    pub(super) fn current_user_sid() -> Option<String> {
        // SAFETY: the token handle is closed on every path; the buffer is
        // sized by the first query and outlives every pointer into it.
        unsafe {
            let mut token: HANDLE = std::ptr::null_mut();
            if OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) == 0 {
                return None;
            }
            let mut needed = 0u32;
            GetTokenInformation(token, TokenUser, std::ptr::null_mut(), 0, &mut needed);
            let mut buffer = vec![0u64; (needed as usize).div_ceil(8).max(1)];
            let ok = GetTokenInformation(token, TokenUser, buffer.as_mut_ptr().cast(), needed, &mut needed) != 0;
            CloseHandle(token);
            if !ok {
                return None;
            }
            let user = &*buffer.as_ptr().cast::<TOKEN_USER>();
            let mut text = std::ptr::null_mut();
            if ConvertSidToStringSidW(user.User.Sid, &mut text) == 0 || text.is_null() {
                return None;
            }
            let _text = Local(text.cast());
            let length = (0..256).find(|&offset| *text.add(offset) == 0)?;
            String::from_utf16(std::slice::from_raw_parts(text, length))
                .ok()
                .filter(|sid| sid.starts_with("S-1-"))
        }
    }

    #[cfg(test)]
    pub(super) fn repair_for_test(path: &Path, users_read: bool) -> Result<(), String> {
        repair(path, false, users_read)
    }
}

#[cfg(all(test, windows))]
#[path = "paths_machine_security_tests.rs"]
mod tests;
