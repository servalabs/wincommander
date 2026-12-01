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
//! non-compliant folder by taking ownership and resetting its ACL; any other
//! process refuses to use it.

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

/// Same SIDs and rights as the machine root: SYSTEM/Administrators full,
/// Users read and execute. The `/inheritance:r` makes the DACL protected.
pub(crate) const ADMIN_ONLY_GRANTS: [&str; 3] = [
    "*S-1-5-18:(OI)(CI)F",
    "*S-1-5-32-544:(OI)(CI)F",
    "*S-1-5-32-545:(OI)(CI)RX",
];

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
    for dir in std::iter::once(root.to_path_buf()).chain(subdirs(root)) {
        if let Err(error) = require_admin_only_dir(&dir) {
            // Not log_message: logging reads settings, which re-enters machine_data_dir.
            eprintln!("[Paths] machine folder repair failed: {error}");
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

/// The root keeps its user data; only its own owner/ACL is reset. Executable
/// folders are reset recursively so planted files lose foreign ACEs too.
fn repair(path: &Path) -> Result<(), String> {
    let target = path.to_string_lossy().to_string();
    let is_root = path
        .file_name()
        .is_some_and(|name| name.eq_ignore_ascii_case(crate::paths::APP_DIR_NAME));
    let mut takeown = vec![target.clone(), "/A".into()];
    let mut owner = vec![target.clone(), "/setowner".into(), "*S-1-5-32-544".into(), "/C".into(), "/Q".into()];
    if !is_root {
        takeown.extend(["/R".into(), "/D".into(), "Y".into()]);
        owner.push("/T".into());
    }
    let mut takeown_args = vec!["/F".to_string()];
    takeown_args.extend(takeown);
    run_system32("takeown.exe", &takeown_args)?;
    run_system32("icacls.exe", &owner)?;
    if !is_root {
        // Drop every explicit ACE below the folder; children then inherit.
        run_system32("icacls.exe", &[target.clone(), "/reset".into(), "/T".into(), "/C".into(), "/Q".into()])?;
    }
    let mut grant = vec![target, "/inheritance:r".into(), "/grant:r".into()];
    grant.extend(ADMIN_ONLY_GRANTS.iter().map(|grant| grant.to_string()));
    run_system32("icacls.exe", &grant)
}

fn run_system32(program: &str, args: &[String]) -> Result<(), String> {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        let exe = crate::paths::system_directory()?.join(program);
        let output = std::process::Command::new(exe)
            .args(args)
            .creation_flags(0x0800_0000)
            .stdin(std::process::Stdio::null())
            .output()
            .map_err(|error| format!("{program} could not start: {error}"))?;
        if output.status.success() {
            Ok(())
        } else {
            Err(format!("{program} failed ({})", output.status))
        }
    }
    #[cfg(not(windows))]
    {
        let _ = (program, args);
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
    use super::{FolderTrust, TRUSTED_INSTALLER_SID, WRITE_MASK};
    use std::os::windows::{fs::OpenOptionsExt, io::AsRawHandle};
    use std::path::Path;
    use windows_sys::Win32::{
        Foundation::{CloseHandle, LocalFree, HANDLE},
        Security::{
            Authorization::{ConvertSidToStringSidW, ConvertStringSidToSidW, GetSecurityInfo, SE_FILE_OBJECT},
            CreateWellKnownSid, EqualSid, GetAce, GetTokenInformation, IsValidSid, TokenUser,
            WinBuiltinAdministratorsSid, WinLocalSystemSid, ACCESS_ALLOWED_ACE, ACE_HEADER, ACL,
            DACL_SECURITY_INFORMATION, INHERIT_ONLY_ACE, OWNER_SECURITY_INFORMATION, TOKEN_QUERY,
            TOKEN_USER,
        },
        Storage::FileSystem::{
            FILE_ATTRIBUTE_DIRECTORY, FILE_ATTRIBUTE_REPARSE_POINT, FILE_FLAG_BACKUP_SEMANTICS,
            FILE_FLAG_OPEN_REPARSE_POINT, FILE_READ_ATTRIBUTES, FILE_SHARE_DELETE, FILE_SHARE_READ,
            FILE_SHARE_WRITE,
        },
        System::Threading::{GetCurrentProcess, OpenProcessToken},
    };

    const READ_CONTROL: u32 = 0x0002_0000;

    struct Local(*mut core::ffi::c_void);
    impl Drop for Local {
        fn drop(&mut self) {
            unsafe { LocalFree(self.0) };
        }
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
        let attributes = std::os::windows::fs::MetadataExt::file_attributes(
            &file.metadata().map_err(|error| error.to_string())?,
        );
        if attributes & FILE_ATTRIBUTE_DIRECTORY == 0 || attributes & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
            return Ok(FolderTrust::Untrusted);
        }
        // SAFETY: the handle stays open for the call; `descriptor` owns the
        // owner/ACL pointers and is freed by the guard after inspection.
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
                return Err(format!("cannot read the ACL of {}", path.display()));
            }
            let _descriptor = Local(descriptor);
            Ok(if admin_only(owner, acl, WRITE_MASK)? { FolderTrust::AdminOnly } else { FolderTrust::Untrusted })
        }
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

    pub(super) fn handle_is_admin_only(file: &std::fs::File, mask: u32) -> Result<bool, String> {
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
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;

    #[test]
    fn token_sid_is_a_real_sid() {
        assert!(current_user_sid().unwrap().starts_with("S-1-5-"));
    }

    #[test]
    fn user_owned_or_user_writable_folder_is_untrusted() {
        // Created by the test process: owned by (or writable for) its user,
        // the same state as a folder pre-created by a standard account.
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(inspect(dir.path()).unwrap(), FolderTrust::Untrusted);
    }

    #[test]
    fn windows_system_folder_is_admin_only() {
        assert_eq!(inspect(&crate::paths::system_directory().unwrap()).unwrap(), FolderTrust::AdminOnly);
    }

    #[test]
    fn missing_folder_is_reported_missing() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(inspect(&dir.path().join("absent")).unwrap(), FolderTrust::Missing);
    }

    #[test]
    fn executable_folders_cover_every_machine_binary_location() {
        let names: Vec<_> = subdirs(Path::new(r"C:\ProgramData\WinCommander"))
            .into_iter()
            .map(|path| path.to_string_lossy().to_string())
            .collect();
        for expected in ["bin", r"bin\engine", "fleet-tools", "remote-support", "Scanner", "ShellPriority"] {
            assert!(names.contains(&format!(r"C:\ProgramData\WinCommander\{expected}")));
        }
    }
}
