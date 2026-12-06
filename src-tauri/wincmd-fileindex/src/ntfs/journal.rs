// SPDX-License-Identifier: AGPL-3.0-or-later
//! Read the NTFS change journal (USN, version 2 records).
//!
//! A handle is opened for each call and closed after it. This module only ever queries and
//! reads a journal: whether a volume keeps one is the owner's choice (some tools clear it on
//! purpose), so no code here may ask Windows to create one.

pub const REASON_FILE_CREATE: u32 = 0x100;
pub const REASON_FILE_DELETE: u32 = 0x200;
pub const REASON_RENAME_OLD_NAME: u32 = 0x1000;
pub const REASON_RENAME_NEW_NAME: u32 = 0x2000;
pub const REASON_HARD_LINK_CHANGE: u32 = 0x10000;

const RECORD_NUMBER_MASK: u64 = 0x0000_FFFF_FFFF_FFFF;
const ERROR_JOURNAL_DELETE_IN_PROGRESS: u32 = 1178;
const ERROR_JOURNAL_NOT_ACTIVE: u32 = 1179;
const ERROR_JOURNAL_ENTRY_DELETED: u32 = 1181;
/// A read that returns this many records is not worth applying one by one.
const MAX_RECORDS_PER_READ: usize = 1_000_000;

/// What the journal says about itself.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct JournalState {
    pub id: u64,
    /// Oldest position still readable.
    pub first_usn: i64,
    /// Where the next change will be written.
    pub next_usn: i64,
}

/// Where to continue reading, tied to the journal that issued the position.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Cursor {
    pub journal_id: u64,
    pub usn: i64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Position {
    Active(JournalState),
    /// Never created, switched off, or being deleted.
    NoJournal,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UsnRecord {
    /// Record number of the file, without the sequence number.
    pub file: u64,
    /// Record number of the folder the name is in.
    pub parent: u64,
    pub usn: i64,
    pub reason: u32,
    pub attributes: u32,
    pub name: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum JournalRead {
    Batch {
        records: Vec<UsnRecord>,
        next: Cursor,
        /// Too much happened to apply record by record; the caller should rebuild.
        is_overflowed: bool,
    },
    /// The journal was replaced or its old part was discarded: changes were missed.
    Gap,
    NoJournal,
}

/// What a failed journal call means, when it means anything beyond "an error".
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Failure {
    NoJournal,
    Gap,
}

pub fn classify_error(code: u32) -> Option<Failure> {
    match code {
        ERROR_JOURNAL_NOT_ACTIVE | ERROR_JOURNAL_DELETE_IN_PROGRESS => Some(Failure::NoJournal),
        ERROR_JOURNAL_ENTRY_DELETED => Some(Failure::Gap),
        _ => None,
    }
}

/// Splits a read reply into the position to continue from and the records after it.
pub fn split_reply(reply: &[u8]) -> Option<(i64, &[u8])> {
    let next = i64::from_le_bytes(reply.get(..8)?.try_into().ok()?);
    Some((next, &reply[8..]))
}

fn u16_at(bytes: &[u8], at: usize) -> Option<u16> {
    Some(u16::from_le_bytes(bytes.get(at..at + 2)?.try_into().ok()?))
}

fn u32_at(bytes: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_le_bytes(bytes.get(at..at + 4)?.try_into().ok()?))
}

fn u64_at(bytes: &[u8], at: usize) -> Option<u64> {
    Some(u64::from_le_bytes(bytes.get(at..at + 8)?.try_into().ok()?))
}

/// Decodes version 2 records laid end to end; stops at the first damaged one and skips
/// other versions. File and parent numbers lose their sequence bits.
pub fn decode_records(mut bytes: &[u8]) -> Vec<UsnRecord> {
    let mut records = Vec::new();
    while let Some(length) = u32_at(bytes, 0).map(|length| length as usize) {
        if length < 60 || length > bytes.len() {
            break;
        }
        if let Some(record) = decode_one(&bytes[..length]) {
            records.push(record);
        }
        bytes = &bytes[length.next_multiple_of(8).min(bytes.len())..];
    }
    records
}

fn decode_one(record: &[u8]) -> Option<UsnRecord> {
    if u16_at(record, 4)? != 2 {
        return None;
    }
    let name_length = u16_at(record, 56)? as usize;
    let name_offset = u16_at(record, 58)? as usize;
    let raw = record.get(name_offset..name_offset + name_length)?;
    let units = raw
        .as_chunks::<2>()
        .0
        .iter()
        .map(|pair| u16::from_le_bytes(*pair));
    Some(UsnRecord {
        file: u64_at(record, 8)? & RECORD_NUMBER_MASK,
        parent: u64_at(record, 16)? & RECORD_NUMBER_MASK,
        usn: u64_at(record, 24)? as i64,
        reason: u32_at(record, 40)?,
        attributes: u32_at(record, 52)?,
        name: char::decode_utf16(units)
            .map(|unit| unit.unwrap_or(char::REPLACEMENT_CHARACTER))
            .collect(),
    })
}

#[cfg(windows)]
mod windows_calls {
    use std::io;

    use windows_sys::Win32::Foundation::{GetLastError, HANDLE};
    use windows_sys::Win32::System::Ioctl::{
        FSCTL_QUERY_USN_JOURNAL, FSCTL_READ_USN_JOURNAL, READ_USN_JOURNAL_DATA_V0,
        USN_JOURNAL_DATA_V0,
    };
    use windows_sys::Win32::System::IO::DeviceIoControl;

    use super::{
        classify_error, decode_records, split_reply, Cursor, Failure, JournalRead, JournalState,
        Position, MAX_RECORDS_PER_READ,
    };
    use crate::ntfs::volume::open_volume;

    const REPLY_WORDS: usize = 64 * 1024 / 8 * 4;

    enum Query {
        State(JournalState),
        /// No journal, or one being deleted.
        Failed,
    }

    fn query_state(volume: HANDLE) -> io::Result<Query> {
        let mut data: USN_JOURNAL_DATA_V0 = unsafe { std::mem::zeroed() };
        let mut returned = 0u32;
        let ok = unsafe {
            DeviceIoControl(
                volume,
                FSCTL_QUERY_USN_JOURNAL,
                std::ptr::null(),
                0,
                (&raw mut data).cast(),
                size_of::<USN_JOURNAL_DATA_V0>() as u32,
                &mut returned,
                std::ptr::null_mut(),
            )
        };
        if ok != 0 {
            return Ok(Query::State(JournalState {
                id: data.UsnJournalID,
                first_usn: data.FirstUsn,
                next_usn: data.NextUsn,
            }));
        }
        let code = unsafe { GetLastError() };
        match classify_error(code) {
            Some(_) => Ok(Query::Failed),
            None => Err(io::Error::from_raw_os_error(code as i32)),
        }
    }

    pub fn query(drive: char) -> io::Result<Position> {
        let volume = open_volume(drive)?;
        Ok(match query_state(volume.raw())? {
            Query::State(state) => Position::Active(state),
            Query::Failed => Position::NoJournal,
        })
    }

    pub fn read(drive: char, from: Cursor) -> io::Result<JournalRead> {
        let volume = open_volume(drive)?;
        let state = match query_state(volume.raw())? {
            Query::State(state) => state,
            Query::Failed => return Ok(JournalRead::NoJournal),
        };
        if state.id != from.journal_id || from.usn < state.first_usn || from.usn > state.next_usn {
            return Ok(JournalRead::Gap);
        }
        // u64 words keep the reply aligned for the 64-bit fields Windows writes into it.
        let mut reply = vec![0u64; REPLY_WORDS];
        let mut records = Vec::new();
        let mut at = from.usn;
        while at < state.next_usn {
            let request = READ_USN_JOURNAL_DATA_V0 {
                StartUsn: at,
                ReasonMask: u32::MAX,
                ReturnOnlyOnClose: 0,
                Timeout: 0,
                BytesToWaitFor: 0,
                UsnJournalID: state.id,
            };
            let mut returned = 0u32;
            let ok = unsafe {
                DeviceIoControl(
                    volume.raw(),
                    FSCTL_READ_USN_JOURNAL,
                    (&raw const request).cast(),
                    size_of::<READ_USN_JOURNAL_DATA_V0>() as u32,
                    reply.as_mut_ptr().cast(),
                    (reply.len() * 8) as u32,
                    &mut returned,
                    std::ptr::null_mut(),
                )
            };
            if ok == 0 {
                let code = unsafe { GetLastError() };
                return match classify_error(code) {
                    Some(Failure::Gap) => Ok(JournalRead::Gap),
                    Some(Failure::NoJournal) => Ok(JournalRead::NoJournal),
                    None => Err(io::Error::from_raw_os_error(code as i32)),
                };
            }
            let bytes = &reply_bytes(&reply)[..returned as usize];
            let Some((next, body)) = split_reply(bytes) else {
                break;
            };
            records.extend(decode_records(body));
            if next <= at {
                break;
            }
            at = next;
            if records.len() > MAX_RECORDS_PER_READ {
                return Ok(JournalRead::Batch {
                    records: Vec::new(),
                    next: Cursor {
                        journal_id: state.id,
                        usn: at,
                    },
                    is_overflowed: true,
                });
            }
        }
        Ok(JournalRead::Batch {
            records,
            next: Cursor {
                journal_id: state.id,
                usn: at,
            },
            is_overflowed: false,
        })
    }

    fn reply_bytes(words: &[u64]) -> &[u8] {
        // SAFETY: u64 has no padding or invalid bit patterns, and u8 needs no alignment.
        unsafe { std::slice::from_raw_parts(words.as_ptr().cast(), std::mem::size_of_val(words)) }
    }
}

#[cfg(windows)]
pub use windows_calls::{query, read};

#[cfg(test)]
#[path = "journal_tests.rs"]
mod tests;
