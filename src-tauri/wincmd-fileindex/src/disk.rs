// SPDX-License-Identifier: AGPL-3.0-or-later
//! What the live index needs from a real volume, behind a trait so tests can script a disk.
use std::io;

use crate::build::Built;
use crate::ntfs::journal::{Cursor, JournalRead, Position};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct StatInfo {
    pub size: u64,
    /// Seconds since 1970, UTC.
    pub modified: u32,
    pub attributes: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Stat {
    Found(StatInfo),
    NotFound,
    /// Anything but "not found": access denied, sharing trouble, odd names. Says nothing
    /// about whether the file exists, so it never removes a row.
    Failed,
}

pub(crate) trait Disk: Send + Sync {
    /// Reads the whole file table and builds the name table.
    fn scan(&self, drive: char) -> io::Result<Built>;
    fn journal_position(&self, drive: char) -> io::Result<Position>;
    fn read_journal(&self, drive: char, from: Cursor) -> io::Result<JournalRead>;
    /// Asks the file system about one absolute path such as `C:\Users\x\a.txt`.
    fn stat(&self, path: &str) -> Stat;
}

#[cfg(windows)]
pub(crate) use real::WindowsDisk;

#[cfg(windows)]
mod real {
    use std::io;
    use std::os::windows::ffi::OsStrExt;

    use windows_sys::Win32::Foundation::{ERROR_FILE_NOT_FOUND, ERROR_PATH_NOT_FOUND};
    use windows_sys::Win32::Storage::FileSystem::{
        GetFileAttributesExW, GetFileExInfoStandard, WIN32_FILE_ATTRIBUTE_DATA,
    };

    use super::{Disk, Stat, StatInfo};
    use crate::build::{build_table, Built};
    use crate::index::filetime_to_unix;
    use crate::ntfs::journal::{self, Cursor, JournalRead, Position};
    use crate::ntfs::scan_volume;

    pub(crate) struct WindowsDisk;

    impl Disk for WindowsDisk {
        fn scan(&self, drive: char) -> io::Result<Built> {
            let scan = scan_volume(drive)?;
            Ok(build_table(&format!("{drive}:"), &scan))
        }

        fn journal_position(&self, drive: char) -> io::Result<Position> {
            journal::query(drive)
        }

        fn read_journal(&self, drive: char, from: Cursor) -> io::Result<JournalRead> {
            journal::read(drive, from)
        }

        fn stat(&self, path: &str) -> Stat {
            let wide: Vec<u16> = std::ffi::OsStr::new(&format!(r"\\?\{path}"))
                .encode_wide()
                .chain(Some(0))
                .collect();
            let mut data: WIN32_FILE_ATTRIBUTE_DATA = unsafe { std::mem::zeroed() };
            let ok = unsafe {
                GetFileAttributesExW(wide.as_ptr(), GetFileExInfoStandard, (&raw mut data).cast())
            };
            if ok == 0 {
                return match io::Error::last_os_error().raw_os_error().map(|c| c as u32) {
                    Some(ERROR_FILE_NOT_FOUND | ERROR_PATH_NOT_FOUND) => Stat::NotFound,
                    _ => Stat::Failed,
                };
            }
            let written = &data.ftLastWriteTime;
            Stat::Found(StatInfo {
                size: (u64::from(data.nFileSizeHigh) << 32) | u64::from(data.nFileSizeLow),
                modified: filetime_to_unix(
                    (u64::from(written.dwHighDateTime) << 32) | u64::from(written.dwLowDateTime),
                ),
                attributes: data.dwFileAttributes,
            })
        }
    }
}
