//! Reading a folder's owner and ACL, and the current user's SID.
//! Split from `paths_machine_security.rs`; see that file for the policy.

use super::{FolderTrust, TRUSTED_INSTALLER_SID};
use std::fs::File;
use std::os::windows::fs::{MetadataExt, OpenOptionsExt};
use std::os::windows::io::AsRawHandle;
use std::path::Path;
use windows_sys::Win32::{
    Foundation::{CloseHandle, LocalFree, HANDLE},
    Security::{
        Authorization::{
            ConvertSidToStringSidW, ConvertStringSidToSidW, GetSecurityInfo, SE_FILE_OBJECT,
        },
        CreateWellKnownSid, EqualSid, GetAce, GetTokenInformation, IsValidSid, TokenUser,
        WinBuiltinAdministratorsSid, WinLocalSystemSid, ACCESS_ALLOWED_ACE, ACE_HEADER, ACL,
        DACL_SECURITY_INFORMATION, INHERIT_ONLY_ACE, OWNER_SECURITY_INFORMATION, TOKEN_QUERY,
        TOKEN_USER,
    },
    Storage::FileSystem::{
        GetFileInformationByHandle, BY_HANDLE_FILE_INFORMATION, FILE_ATTRIBUTE_DIRECTORY, FILE_ATTRIBUTE_REPARSE_POINT, FILE_FLAG_BACKUP_SEMANTICS,
        FILE_FLAG_OPEN_REPARSE_POINT, FILE_READ_ATTRIBUTES, FILE_SHARE_DELETE, FILE_SHARE_READ,
        FILE_SHARE_WRITE,
    },
    System::Threading::{GetCurrentProcess, OpenProcessToken},
};

pub(super) const READ_CONTROL: u32 = 0x0002_0000;

pub(super) struct Local(pub(super) *mut core::ffi::c_void);
impl Drop for Local {
    fn drop(&mut self) {
        unsafe { LocalFree(self.0) };
    }
}

pub(super) fn inspect(path: &Path, mask: u32) -> Result<FolderTrust, String> {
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
    Ok(if handle_is_admin_only(&file, mask)? { FolderTrust::AdminOnly } else { FolderTrust::Untrusted })
}

pub(super) unsafe fn admin_only(owner: *mut core::ffi::c_void, acl: *mut ACL, mask: u32) -> Result<bool, String> {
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

/// Attributes and hard-link count of an open file.
pub(super) fn file_attributes_and_links(file: &File) -> Result<(u32, u32), String> {
    // SAFETY: `file` keeps the handle open; the structure is a plain out parameter.
    unsafe {
        let mut info: BY_HANDLE_FILE_INFORMATION = std::mem::zeroed();
        if GetFileInformationByHandle(file.as_raw_handle(), &mut info) == 0 {
            return Err("cannot read the attributes of an opened file".into());
        }
        Ok((info.dwFileAttributes, info.nNumberOfLinks))
    }
}
