//! 3.7.0 rollout: the Explorer verb runs this helper, not the app, so the app's own backend guard
//! never sees it. When Group Policy or Fleet hides Shred from staff (`HideShred`), the helper
//! refuses too. Administrator mode lives in the app process only, so an administrator who needs
//! Shred uses the in-app one.
//!
//! Same rule as the app: Group Policy decides when it sets the value (even to 0), otherwise
//! Fleet's value, otherwise Shred is not hidden. A key that cannot be read for any reason other
//! than "not there" or "not a DWORD" refuses (a destructive action does not run on a guess). A
//! value of the wrong type counts as not set, as it does in the app (INTERFACES.md section 2).

/// What one policy key said about `HideShred`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Lookup {
    /// The value is not set (key or value missing).
    NotSet,
    /// A DWORD, as stored.
    Dword(u32),
    /// The key exists but could not be read.
    Unreadable,
}

/// True when Shred must be refused. `group` is Group Policy's answer, `fleet` is Fleet's.
pub fn shred_hidden(group: Lookup, fleet: Lookup) -> bool {
    for layer in [group, fleet] {
        match layer {
            Lookup::NotSet => {}
            Lookup::Dword(value) => return value != 0,
            Lookup::Unreadable => return true,
        }
    }
    false
}

pub const REFUSAL: &str = "This feature is turned off by your organisation. Ask your administrator.";

#[cfg(windows)]
const GROUP_KEY: &str = "SOFTWARE\\Policies\\ServaLabs\\WinCommander";
#[cfg(windows)]
const FLEET_KEY: &str = "SOFTWARE\\ServaLabs\\WinCommander\\FleetPolicy";

#[cfg(windows)]
fn read_hide_shred(subkey: &str) -> Lookup {
    use windows_sys::Win32::Foundation::{
        ERROR_FILE_NOT_FOUND, ERROR_PATH_NOT_FOUND, ERROR_SUCCESS, ERROR_UNSUPPORTED_TYPE,
    };
    use windows_sys::Win32::System::Registry::{RegGetValueW, HKEY_LOCAL_MACHINE, RRF_RT_REG_DWORD, RRF_SUBKEY_WOW6464KEY};

    let subkey: Vec<u16> = subkey.encode_utf16().chain(Some(0)).collect();
    let name: Vec<u16> = "HideShred".encode_utf16().chain(Some(0)).collect();
    let mut data: u32 = 0;
    let mut size = std::mem::size_of::<u32>() as u32;
    // SAFETY: both strings are NUL-terminated and outlive the call; `data` and `size` describe a
    // 4-byte buffer.
    let status = unsafe {
        RegGetValueW(
            HKEY_LOCAL_MACHINE,
            subkey.as_ptr(),
            name.as_ptr(),
            RRF_RT_REG_DWORD | RRF_SUBKEY_WOW6464KEY,
            std::ptr::null_mut(),
            (&mut data as *mut u32).cast(),
            &mut size,
        )
    };
    match status {
        ERROR_SUCCESS => Lookup::Dword(data),
        ERROR_FILE_NOT_FOUND | ERROR_PATH_NOT_FOUND | ERROR_UNSUPPORTED_TYPE => Lookup::NotSet,
        _ => Lookup::Unreadable,
    }
}

/// `Err(REFUSAL)` while policy hides Shred. Reads the registry (read-only) on every call.
pub fn refuse_if_hidden() -> Result<(), &'static str> {
    #[cfg(windows)]
    {
        if shred_hidden(read_hide_shred(GROUP_KEY), read_hide_shred(FLEET_KEY)) {
            return Err(REFUSAL);
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nothing_set_means_not_hidden() {
        assert!(!shred_hidden(Lookup::NotSet, Lookup::NotSet));
    }

    #[test]
    fn group_policy_decides_even_at_zero_and_fleet_fills_the_gap() {
        assert!(shred_hidden(Lookup::Dword(1), Lookup::NotSet));
        assert!(shred_hidden(Lookup::Dword(5), Lookup::Dword(0)));
        assert!(!shred_hidden(Lookup::Dword(0), Lookup::Dword(1)), "Group Policy's 0 beats Fleet's 1");
        assert!(shred_hidden(Lookup::NotSet, Lookup::Dword(1)));
        assert!(!shred_hidden(Lookup::NotSet, Lookup::Dword(0)));
    }

    #[test]
    fn an_unreadable_key_refuses() {
        assert!(shred_hidden(Lookup::Unreadable, Lookup::NotSet));
        assert!(shred_hidden(Lookup::NotSet, Lookup::Unreadable));
    }
}
