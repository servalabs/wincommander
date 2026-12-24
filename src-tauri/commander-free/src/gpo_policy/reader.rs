// SPDX-License-Identifier: AGPL-3.0-or-later
// src-tauri/commander-free/src/gpo_policy/reader.rs
//
// Registry access for the policy engine. Read-only: nothing in this module
// (or the crate's policy code) ever writes to a policy key.
//
// The reader is a trait so the engine is tested with an in-memory fake and no
// test ever touches the real registry.

use super::model::{FLEET_KEY, GP_KEY, LOCKED_SETTINGS_SUBKEY};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RawValue {
    Dword(u32),
    Str(String),
    /// Binary, QWORD, multi-string, truncated DWORD, ... Kept (not dropped) so a
    /// wrongly-typed policy value reads as malformed instead of as absent.
    Unsupported,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PolicyRoot {
    GroupPolicy,
    Fleet,
}

impl PolicyRoot {
    pub fn key(self) -> &'static str {
        match self {
            PolicyRoot::GroupPolicy => GP_KEY,
            PolicyRoot::Fleet => FLEET_KEY,
        }
    }
}

/// The key could not be read (as opposed to being absent).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReadError(pub String);

/// `Ok(empty)` means the key does not exist (unmanaged source); `Err` means
/// the state could not be determined.
pub trait PolicyReader: Send + Sync {
    fn read_values(
        &self,
        root: PolicyRoot,
        locked_settings: bool,
    ) -> Result<Vec<(String, RawValue)>, ReadError>;
}

#[derive(Clone, Copy)]
pub struct RegistryReader;

impl PolicyReader for RegistryReader {
    fn read_values(
        &self,
        root: PolicyRoot,
        locked_settings: bool,
    ) -> Result<Vec<(String, RawValue)>, ReadError> {
        let subkey = if locked_settings {
            format!("{}\\{}", root.key(), LOCKED_SETTINGS_SUBKEY)
        } else {
            root.key().to_string()
        };
        read_hklm_values(&subkey)
    }
}

#[cfg(not(windows))]
fn read_hklm_values(_subkey: &str) -> Result<Vec<(String, RawValue)>, ReadError> {
    Ok(Vec::new())
}

#[cfg(windows)]
fn read_hklm_values(subkey: &str) -> Result<Vec<(String, RawValue)>, ReadError> {
    use crate::runtime_visibility::registry::{enum_value, EnumStep};
    use windows_sys::Win32::Foundation::{
        ERROR_FILE_NOT_FOUND, ERROR_PATH_NOT_FOUND, ERROR_SUCCESS,
    };
    use windows_sys::Win32::System::Registry::{
        RegCloseKey, RegOpenKeyExW, HKEY, HKEY_LOCAL_MACHINE, KEY_READ, KEY_WOW64_64KEY,
        REG_DWORD, REG_EXPAND_SZ, REG_SZ,
    };

    const MAX_VALUES: u32 = 4096;
    const MAX_RETRIES: u32 = 4;
    const MAX_CAP: usize = 1 << 20;

    let wide: Vec<u16> = subkey.encode_utf16().chain(std::iter::once(0)).collect();
    let mut hkey: HKEY = std::ptr::null_mut();
    // SAFETY: `wide` is NUL-terminated and outlives the call; `hkey` is a valid out-pointer.
    let rc = unsafe {
        RegOpenKeyExW(
            HKEY_LOCAL_MACHINE,
            wide.as_ptr(),
            0,
            KEY_READ | KEY_WOW64_64KEY,
            &mut hkey,
        )
    };
    if rc == ERROR_FILE_NOT_FOUND || rc == ERROR_PATH_NOT_FOUND {
        return Ok(Vec::new());
    }
    if rc != ERROR_SUCCESS {
        return Err(ReadError(format!("open HKLM\\{subkey}: error {rc}")));
    }

    let mut out = Vec::new();
    let mut index = 0u32;
    let mut cap = 0usize;
    let mut retries = 0u32;
    let result = loop {
        if index >= MAX_VALUES {
            break Err(ReadError(format!("HKLM\\{subkey}: too many values")));
        }
        match enum_value(hkey, index, cap) {
            EnumStep::Item((name, ty, data)) => {
                let value = match ty {
                    REG_SZ | REG_EXPAND_SZ => {
                        let units: Vec<u16> = data
                            .as_chunks::<2>()
                            .0
                            .iter()
                            .map(|b| u16::from_le_bytes(*b))
                            .collect();
                        let end = units.iter().position(|&c| c == 0).unwrap_or(units.len());
                        RawValue::Str(String::from_utf16_lossy(&units[..end]))
                    }
                    REG_DWORD if data.len() >= 4 => {
                        RawValue::Dword(u32::from_le_bytes([data[0], data[1], data[2], data[3]]))
                    }
                    _ => RawValue::Unsupported,
                };
                out.push((name, value));
                index += 1;
                cap = 0;
                retries = 0;
            }
            EnumStep::NoMoreItems => break Ok(()),
            EnumStep::MoreData(need) => {
                retries += 1;
                if retries > MAX_RETRIES || need > MAX_CAP {
                    break Err(ReadError(format!("HKLM\\{subkey}: value too large")));
                }
                cap = need.max(cap.saturating_mul(2)).max(1);
            }
            // The shared cursor skips a failing index, which would make a
            // policy value look absent. A policy read must not do that.
            EnumStep::Error(rc) => {
                break Err(ReadError(format!("enumerate HKLM\\{subkey}: error {rc}")));
            }
        }
    };
    // SAFETY: `hkey` was opened above and is closed exactly once.
    unsafe { RegCloseKey(hkey) };
    result.map(|()| out)
}
