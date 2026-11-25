// SPDX-License-Identifier: AGPL-3.0-or-later
//! The installed-apps entry follows the same concealment as the shared links.

use windows_sys::Win32::Foundation::{ERROR_FILE_NOT_FOUND, ERROR_SUCCESS};
use windows_sys::Win32::System::Registry::{
    RegCloseKey, RegDeleteValueW, RegOpenKeyExW, RegSetValueExW, HKEY, HKEY_LOCAL_MACHINE,
    KEY_SET_VALUE, KEY_WOW64_64KEY, REG_DWORD,
};

pub(super) const FAILED: &str =
    "The WinCommander installed-apps entry needs administrator attention.";
const UNINSTALL_KEY: &str = r"SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall\WinCommander";

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(Some(0)).collect()
}

pub(super) fn reconcile(concealed: bool) -> bool {
    // Hide mode stays in force until the desktop restore removes its own flag.
    let hidden =
        concealed || super::store::hide_flag().is_ok_and(|flag| super::entry_exists(&flag));
    set_system_component(HKEY_LOCAL_MACHINE, UNINSTALL_KEY, hidden)
}

fn set_system_component(root: HKEY, subkey: &str, hidden: bool) -> bool {
    let mut key: HKEY = std::ptr::null_mut();
    let status = unsafe {
        RegOpenKeyExW(
            root,
            wide(subkey).as_ptr(),
            0,
            KEY_SET_VALUE | KEY_WOW64_64KEY,
            &mut key,
        )
    };
    if status == ERROR_FILE_NOT_FOUND {
        return true;
    }
    if status != ERROR_SUCCESS {
        return false;
    }
    let name = wide("SystemComponent");
    let one: u32 = 1;
    let status = unsafe {
        let status = if hidden {
            RegSetValueExW(
                key,
                name.as_ptr(),
                0,
                REG_DWORD,
                std::ptr::addr_of!(one).cast(),
                4,
            )
        } else {
            RegDeleteValueW(key, name.as_ptr())
        };
        RegCloseKey(key);
        status
    };
    status == ERROR_SUCCESS || (!hidden && status == ERROR_FILE_NOT_FOUND)
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows_sys::Win32::System::Registry::{
        RegCreateKeyExW, RegDeleteTreeW, RegQueryValueExW, HKEY_CURRENT_USER, KEY_ALL_ACCESS,
        REG_OPTION_NON_VOLATILE, REG_SZ,
    };

    fn read_dword(key: HKEY, name: &str) -> Option<u32> {
        let mut value = 0u32;
        let mut size = 4u32;
        let status = unsafe {
            RegQueryValueExW(
                key,
                wide(name).as_ptr(),
                std::ptr::null(),
                std::ptr::null_mut(),
                std::ptr::addr_of_mut!(value).cast(),
                &mut size,
            )
        };
        (status == ERROR_SUCCESS).then_some(value)
    }

    #[test]
    fn concealment_hides_and_restores_only_the_installed_apps_flag() {
        let parent = format!(
            r"Software\WinCommanderUninstallTest-{:032x}",
            rand::random::<u128>()
        );
        let subkey = format!(r"{parent}\WinCommander");
        let mut key: HKEY = std::ptr::null_mut();
        assert_eq!(
            unsafe {
                RegCreateKeyExW(
                    HKEY_CURRENT_USER,
                    wide(&subkey).as_ptr(),
                    0,
                    std::ptr::null(),
                    REG_OPTION_NON_VOLATILE,
                    KEY_ALL_ACCESS,
                    std::ptr::null(),
                    &mut key,
                    std::ptr::null_mut(),
                )
            },
            ERROR_SUCCESS
        );
        let display = wide("WinCommander");
        unsafe {
            RegSetValueExW(
                key,
                wide("DisplayName").as_ptr(),
                0,
                REG_SZ,
                display.as_ptr().cast(),
                (display.len() * 2) as u32,
            );
        }
        assert!(set_system_component(HKEY_CURRENT_USER, &subkey, true));
        assert_eq!(read_dword(key, "SystemComponent"), Some(1));
        // Repeated reconciliation is idempotent in both directions.
        assert!(set_system_component(HKEY_CURRENT_USER, &subkey, true));
        assert!(set_system_component(HKEY_CURRENT_USER, &subkey, false));
        assert_eq!(read_dword(key, "SystemComponent"), None);
        assert!(set_system_component(HKEY_CURRENT_USER, &subkey, false));
        let mut name = [0u16; 32];
        let mut size = (name.len() * 2) as u32;
        assert_eq!(
            unsafe {
                RegQueryValueExW(
                    key,
                    wide("DisplayName").as_ptr(),
                    std::ptr::null(),
                    std::ptr::null_mut(),
                    name.as_mut_ptr().cast(),
                    &mut size,
                )
            },
            ERROR_SUCCESS
        );
        assert_eq!(
            String::from_utf16_lossy(&name[..(size as usize / 2).saturating_sub(1)]),
            "WinCommander"
        );
        unsafe {
            RegCloseKey(key);
            RegDeleteTreeW(HKEY_CURRENT_USER, wide(&parent).as_ptr());
        }
        // An absent entry (not installed) has nothing to conceal.
        assert!(set_system_component(HKEY_CURRENT_USER, &subkey, true));
    }
}
