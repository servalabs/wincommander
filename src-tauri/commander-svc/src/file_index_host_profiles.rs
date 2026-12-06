// SPDX-License-Identifier: AGPL-3.0-or-later
//! Other users' profile folders, hidden from a caller who is not an administrator.
//! The list comes from the machine's ProfileList, never from the request.

/// `profiles` is (SID key, expanded profile folder). An administrator gets no exclusions;
/// anyone else gets every folder except the entry whose key is their own SID. Service
/// profiles (S-1-5-18/19/20) are listed too: hiding them from a standard user is correct.
/// A folder another SID shares with the caller's own stays excluded: doubt hides.
pub(crate) fn excluded_profile_folders(
    profiles: &[(String, String)],
    caller_sid: &str,
    is_admin: bool,
) -> Vec<String> {
    if is_admin {
        return Vec::new();
    }
    let mut folders: Vec<String> = Vec::new();
    for (sid, path) in profiles {
        if sid.trim().eq_ignore_ascii_case(caller_sid.trim()) {
            continue;
        }
        let Some(folder) = normalise(path) else { continue };
        if !folders.iter().any(|known| known.eq_ignore_ascii_case(&folder)) {
            folders.push(folder);
        }
    }
    folders
}

/// Only drive-absolute folders can exist on an indexed volume; others cannot match.
fn normalise(path: &str) -> Option<String> {
    let trimmed = path.trim().trim_end_matches('\\');
    let bytes = trimmed.as_bytes();
    let drive_absolute = bytes.len() >= 3
        && bytes[0].is_ascii_alphabetic()
        && bytes[1] == b':'
        && bytes[2] == b'\\';
    (drive_absolute && !trimmed.contains('\0')).then(|| trimmed.to_owned())
}

/// Every `ProfileImagePath` under HKLM ProfileList, expanded. Any failure is an error: the
/// caller must refuse rather than search with an empty (open) exclusion list.
pub(crate) fn read_profile_list() -> Result<Vec<(String, String)>, ()> {
    registry::read()
}

mod registry {
    use windows_sys::Win32::Foundation::{ERROR_FILE_NOT_FOUND, ERROR_NO_MORE_ITEMS, ERROR_SUCCESS};
    use windows_sys::Win32::System::Environment::ExpandEnvironmentStringsW;
    use windows_sys::Win32::System::Registry::{
        RegCloseKey, RegEnumKeyExW, RegOpenKeyExW, RegQueryValueExW, HKEY, HKEY_LOCAL_MACHINE,
        KEY_READ, KEY_WOW64_64KEY, REG_EXPAND_SZ, REG_SZ,
    };

    const PROFILE_LIST: &str = r"SOFTWARE\Microsoft\Windows NT\CurrentVersion\ProfileList";
    /// More than any real machine; stops a hostile hive from looping the service.
    const MAX_PROFILES: u32 = 4096;

    struct Key(HKEY);
    impl Drop for Key {
        fn drop(&mut self) {
            unsafe { RegCloseKey(self.0) };
        }
    }

    fn wide(text: &str) -> Vec<u16> {
        text.encode_utf16().chain(Some(0)).collect()
    }

    fn open(parent: HKEY, name: &str) -> Result<Key, u32> {
        let mut key: HKEY = std::ptr::null_mut();
        let status =
            unsafe { RegOpenKeyExW(parent, wide(name).as_ptr(), 0, KEY_READ | KEY_WOW64_64KEY, &mut key) };
        if status == ERROR_SUCCESS { Ok(Key(key)) } else { Err(status) }
    }

    /// `Ok(None)`: the entry has no folder, so there is nothing to hide. Any other failure is an error.
    fn image_path(key: &Key) -> Result<Option<String>, ()> {
        let name = wide("ProfileImagePath");
        let (mut kind, mut bytes) = (0u32, 0u32);
        let probe = unsafe {
            RegQueryValueExW(key.0, name.as_ptr(), std::ptr::null(), &mut kind,
                std::ptr::null_mut(), &mut bytes)
        };
        if probe == ERROR_FILE_NOT_FOUND {
            return Ok(None);
        }
        if probe != ERROR_SUCCESS || (kind != REG_SZ && kind != REG_EXPAND_SZ) || bytes > 65_536 {
            return Err(());
        }
        let mut data = vec![0u16; bytes as usize / 2 + 1];
        let mut size = (data.len() * 2) as u32;
        let status = unsafe {
            RegQueryValueExW(key.0, name.as_ptr(), std::ptr::null(), &mut kind,
                data.as_mut_ptr().cast(), &mut size)
        };
        if status != ERROR_SUCCESS {
            return Err(());
        }
        let end = data.iter().position(|c| *c == 0).unwrap_or(data.len());
        let raw = String::from_utf16(&data[..end]).map_err(|_| ())?;
        if kind == REG_SZ { Ok(Some(raw)) } else { expand(&raw).map(Some).ok_or(()) }
    }

    fn expand(raw: &str) -> Option<String> {
        let source = wide(raw);
        let mut out = vec![0u16; 4096];
        let length = unsafe { ExpandEnvironmentStringsW(source.as_ptr(), out.as_mut_ptr(), out.len() as u32) };
        if length == 0 || length as usize > out.len() {
            return None;
        }
        String::from_utf16(&out[..length as usize - 1]).ok()
    }

    pub(super) fn read() -> Result<Vec<(String, String)>, ()> {
        let list = open(HKEY_LOCAL_MACHINE, PROFILE_LIST).map_err(|_| ())?;
        let mut found = Vec::new();
        for index in 0..MAX_PROFILES {
            let mut name = [0u16; 256];
            let mut length = name.len() as u32;
            let status = unsafe {
                RegEnumKeyExW(list.0, index, name.as_mut_ptr(), &mut length, std::ptr::null(),
                    std::ptr::null_mut(), std::ptr::null_mut(), std::ptr::null_mut())
            };
            if status == ERROR_NO_MORE_ITEMS {
                return Ok(found);
            }
            if status != ERROR_SUCCESS {
                return Err(());
            }
            let sid = String::from_utf16(&name[..length as usize]).map_err(|_| ())?;
            // A profile whose folder cannot be read cannot be hidden: refuse, do not skip.
            let sub = open(list.0, &sid).map_err(|_| ())?;
            if let Some(path) = image_path(&sub)? {
                found.push((sid, path));
            }
        }
        Err(())
    }
}

#[cfg(test)]
#[path = "file_index_host_profiles_tests.rs"]
mod tests;
