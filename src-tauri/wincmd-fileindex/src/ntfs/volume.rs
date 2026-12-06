// SPDX-License-Identifier: AGPL-3.0-or-later
//! Read-only access to an NTFS volume's file table through documented Windows calls.
use std::io;
use std::os::windows::ffi::OsStrExt;

use windows_sys::Win32::Foundation::{
    CloseHandle, GetLastError, ERROR_MORE_DATA, GENERIC_READ, HANDLE, INVALID_HANDLE_VALUE,
};
use windows_sys::Win32::Storage::FileSystem::{
    CreateFileW, ReadFile, FILE_READ_ATTRIBUTES, FILE_SHARE_DELETE, FILE_SHARE_READ,
    FILE_SHARE_WRITE, OPEN_EXISTING,
};
use windows_sys::Win32::System::Ioctl::{
    FSCTL_GET_NTFS_VOLUME_DATA, FSCTL_GET_RETRIEVAL_POINTERS, NTFS_VOLUME_DATA_BUFFER,
};
use windows_sys::Win32::System::IO::{DeviceIoControl, OVERLAPPED};

const EXTENT_BUFFER_WORDS: usize = 8192;
const UNALLOCATED: i64 = -1;

pub struct Handle(HANDLE);

// A kernel handle is a plain token; every call below passes its own offset.
unsafe impl Send for Handle {}
unsafe impl Sync for Handle {}

impl Handle {
    pub fn raw(&self) -> HANDLE {
        self.0
    }
}

impl Drop for Handle {
    fn drop(&mut self) {
        unsafe { CloseHandle(self.0) };
    }
}

fn open(path: &str, access: u32) -> io::Result<Handle> {
    let wide: Vec<u16> = std::ffi::OsStr::new(path)
        .encode_wide()
        .chain(Some(0))
        .collect();
    let handle = unsafe {
        CreateFileW(
            wide.as_ptr(),
            access,
            FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
            std::ptr::null(),
            OPEN_EXISTING,
            0,
            std::ptr::null_mut(),
        )
    };
    if handle == INVALID_HANDLE_VALUE {
        return Err(io::Error::last_os_error());
    }
    Ok(Handle(handle))
}

/// Sizes that say where the file table is and how to cut it into records.
#[derive(Debug, Clone, Copy)]
pub struct Geometry {
    pub bytes_per_cluster: u64,
    pub record_size: usize,
    pub table_bytes: u64,
}

/// One run of the file table on disk.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Extent {
    pub first_cluster: u64,
    pub clusters: u64,
}

pub fn open_volume(drive: char) -> io::Result<Handle> {
    open(&format!(r"\\.\{drive}:"), GENERIC_READ)
}

pub fn geometry(volume: &Handle) -> io::Result<Geometry> {
    let mut data: NTFS_VOLUME_DATA_BUFFER = unsafe { std::mem::zeroed() };
    let mut returned = 0u32;
    let ok = unsafe {
        DeviceIoControl(
            volume.0,
            FSCTL_GET_NTFS_VOLUME_DATA,
            std::ptr::null(),
            0,
            (&raw mut data).cast(),
            size_of::<NTFS_VOLUME_DATA_BUFFER>() as u32,
            &mut returned,
            std::ptr::null_mut(),
        )
    };
    if ok == 0 {
        return Err(io::Error::last_os_error());
    }
    let geometry = Geometry {
        bytes_per_cluster: data.BytesPerCluster as u64,
        record_size: data.BytesPerFileRecordSegment as usize,
        table_bytes: data.MftValidDataLength.max(0) as u64,
    };
    if geometry.bytes_per_cluster == 0 || !geometry.record_size.is_power_of_two() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "unexpected NTFS geometry",
        ));
    }
    Ok(geometry)
}

/// Ask Windows where the file table lives instead of decoding its run list by hand.
pub fn table_extents(drive: char) -> io::Result<Vec<Extent>> {
    let table = open(&format!(r"\\.\{drive}:\$MFT"), FILE_READ_ATTRIBUTES)?;
    let mut extents = Vec::new();
    let mut next_start = 0i64;
    // u64 words keep the buffer aligned for the 64-bit fields Windows writes into it.
    let mut buffer = vec![0u64; EXTENT_BUFFER_WORDS];
    loop {
        let mut returned = 0u32;
        let ok = unsafe {
            DeviceIoControl(
                table.0,
                FSCTL_GET_RETRIEVAL_POINTERS,
                (&raw const next_start).cast(),
                size_of::<i64>() as u32,
                buffer.as_mut_ptr().cast(),
                (buffer.len() * 8) as u32,
                &mut returned,
                std::ptr::null_mut(),
            )
        };
        let more = ok == 0 && unsafe { GetLastError() } == ERROR_MORE_DATA;
        if ok == 0 && !more {
            return Err(io::Error::last_os_error());
        }
        let count = (buffer[0] & 0xFFFF_FFFF) as usize;
        let mut previous = buffer[1] as i64;
        for pair in buffer[2..].as_chunks::<2>().0.iter().take(count) {
            let (next, cluster) = (pair[0] as i64, pair[1] as i64);
            if cluster != UNALLOCATED && next > previous {
                extents.push(Extent {
                    first_cluster: cluster as u64,
                    clusters: (next - previous) as u64,
                });
            }
            previous = next;
        }
        if !more || count == 0 {
            return Ok(extents);
        }
        next_start = previous;
    }
}

pub fn read_at(volume: &Handle, mut offset: u64, mut buffer: &mut [u8]) -> io::Result<()> {
    while !buffer.is_empty() {
        let mut overlapped: OVERLAPPED = unsafe { std::mem::zeroed() };
        overlapped.Anonymous.Anonymous.Offset = offset as u32;
        overlapped.Anonymous.Anonymous.OffsetHigh = (offset >> 32) as u32;
        let wanted = buffer.len().min(u32::MAX as usize & !0xFFF) as u32;
        let mut read = 0u32;
        let ok = unsafe {
            ReadFile(
                volume.0,
                buffer.as_mut_ptr(),
                wanted,
                &mut read,
                &mut overlapped,
            )
        };
        if ok == 0 {
            return Err(io::Error::last_os_error());
        }
        if read == 0 {
            return Err(io::ErrorKind::UnexpectedEof.into());
        }
        offset += read as u64;
        buffer = &mut buffer[read as usize..];
    }
    Ok(())
}
