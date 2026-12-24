// SPDX-License-Identifier: AGPL-3.0-or-later
//! Which volumes the service indexes. Only the service decides; any doubt means "no".
use wincmd_fileindex::EligibleVolume;

/// What `wincmd_volume::inspect_path` told us about one volume.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Inspected {
    pub(crate) is_private: bool,
    /// Stable identity; changes if the letter is reused by another volume.
    pub(crate) identity: String,
}

/// Facts about drive letters, injectable so the decision is testable without drives.
pub(crate) trait VolumeProbe {
    /// Letters that currently exist, in the service's own namespace.
    fn letters(&self) -> Vec<char>;
    fn is_fixed_disk(&self, letter: char) -> bool;
    fn file_system(&self, letter: char) -> Option<String>;
    fn inspect(&self, letter: char) -> Result<Inspected, ()>;
}

/// Cheapest checks first; every failed probe makes the volume ineligible.
pub(crate) fn decide(probe: &dyn VolumeProbe) -> Vec<EligibleVolume> {
    let mut found = Vec::new();
    for letter in probe.letters() {
        let letter = letter.to_ascii_uppercase();
        if !letter.is_ascii_uppercase() || !probe.is_fixed_disk(letter) {
            continue;
        }
        if !probe
            .file_system(letter)
            .is_some_and(|name| name.eq_ignore_ascii_case("NTFS"))
        {
            continue;
        }
        // Private (encrypted) volumes must never be searched by the SYSTEM service.
        let Ok(inspected) = probe.inspect(letter) else { continue };
        if inspected.is_private || inspected.identity.is_empty() {
            continue;
        }
        found.push(EligibleVolume { drive: letter, identity: inspected.identity });
    }
    found.dedup_by_key(|volume| volume.drive);
    found
}

/// The closure given to the engine; it is called on every search.
pub(crate) fn eligible_volumes() -> Vec<EligibleVolume> {
    decide(&windows_probe::WindowsProbe)
}

mod windows_probe {
    use std::path::Path;

    use windows_sys::Win32::Storage::FileSystem::{
        GetDriveTypeW, GetLogicalDrives, GetVolumeInformationW,
    };

    use super::{Inspected, VolumeProbe};

    /// DRIVE_FIXED (winbase.h); windows-sys keeps it in a feature this crate does not enable.
    const DRIVE_FIXED: u32 = 3;

    pub(super) struct WindowsProbe;

    fn root(letter: char) -> Vec<u16> {
        format!("{letter}:\\").encode_utf16().chain(Some(0)).collect()
    }

    impl VolumeProbe for WindowsProbe {
        fn letters(&self) -> Vec<char> {
            let mask = unsafe { GetLogicalDrives() };
            ('A'..='Z').filter(|c| mask & (1 << (*c as u32 - 'A' as u32)) != 0).collect()
        }

        fn is_fixed_disk(&self, letter: char) -> bool {
            unsafe { GetDriveTypeW(root(letter).as_ptr()) == DRIVE_FIXED }
        }

        fn file_system(&self, letter: char) -> Option<String> {
            let mut name = [0u16; 64];
            let ok = unsafe {
                GetVolumeInformationW(
                    root(letter).as_ptr(),
                    std::ptr::null_mut(),
                    0,
                    std::ptr::null_mut(),
                    std::ptr::null_mut(),
                    std::ptr::null_mut(),
                    name.as_mut_ptr(),
                    name.len() as u32,
                )
            };
            if ok == 0 {
                return None;
            }
            let end = name.iter().position(|c| *c == 0)?;
            String::from_utf16(&name[..end]).ok()
        }

        fn inspect(&self, letter: char) -> Result<Inspected, ()> {
            let info = wincmd_volume::inspect_path(Path::new(&format!("{letter}:\\")))
                .map_err(|_| ())?;
            Ok(Inspected { is_private: info.is_private, identity: info.identity })
        }
    }
}

#[cfg(test)]
#[path = "file_index_host_volumes_tests.rs"]
mod tests;
