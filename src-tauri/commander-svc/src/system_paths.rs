// SPDX-License-Identifier: AGPL-3.0-or-later
//! Absolute System32 paths for helper programs spawned by the SYSTEM service.
//! A bare program name must never be resolved through the process search path.
use std::path::PathBuf;
use windows_sys::Win32::System::SystemInformation::GetSystemDirectoryW;

pub(crate) fn system_directory() -> Result<PathBuf, &'static str> {
    const UNAVAILABLE: &str = "Windows system directory is unavailable";
    let mut buffer = vec![0u16; 32768];
    // The buffer is valid and writable for the whole call.
    let count = unsafe { GetSystemDirectoryW(buffer.as_mut_ptr(), buffer.len() as u32) } as usize;
    if count == 0 || count >= buffer.len() {
        return Err(UNAVAILABLE);
    }
    let path = PathBuf::from(String::from_utf16(&buffer[..count]).map_err(|_| UNAVAILABLE)?);
    if !path.is_absolute() {
        return Err(UNAVAILABLE);
    }
    Ok(path)
}

/// `%ProgramData%` from the shell known-folder registry, never the environment.
pub(crate) fn program_data_dir() -> Result<PathBuf, &'static str> {
    use std::{ffi::OsString, os::windows::ffi::OsStringExt};
    use windows_sys::Win32::{
        System::Com::CoTaskMemFree,
        UI::Shell::{FOLDERID_ProgramData, SHGetKnownFolderPath},
    };
    const UNAVAILABLE: &str = "ProgramData directory is unavailable";
    let mut value: *mut u16 = std::ptr::null_mut();
    // Windows allocates the buffer; it is freed below on every path.
    let result =
        unsafe { SHGetKnownFolderPath(&FOLDERID_ProgramData, 0, std::ptr::null_mut(), &mut value) };
    let path = (result >= 0 && !value.is_null()).then(|| {
        let length = (0..32768).find(|&offset| unsafe { *value.add(offset) } == 0).unwrap_or(0);
        PathBuf::from(OsString::from_wide(unsafe { std::slice::from_raw_parts(value, length) }))
    });
    if !value.is_null() {
        unsafe { CoTaskMemFree(value.cast()) };
    }
    path.filter(|path| path.is_absolute()).ok_or(UNAVAILABLE)
}

#[cfg(test)]
mod tests {
    #[test]
    fn program_data_is_absolute() {
        assert!(super::program_data_dir().unwrap().is_absolute());
    }

    #[test]
    fn system_directory_is_absolute_and_contains_cmd() {
        let dir = super::system_directory().unwrap();
        assert!(dir.is_absolute());
        assert!(dir.join("cmd.exe").is_file());
    }
}
