// SPDX-License-Identifier: AGPL-3.0-or-later
//! Decode one NTFS file record into the few fields the name index keeps.

const ATTRIBUTE_STANDARD_INFORMATION: u32 = 0x10;
const ATTRIBUTE_FILE_NAME: u32 = 0x30;
const ATTRIBUTE_DATA: u32 = 0x80;
const ATTRIBUTE_END: u32 = 0xFFFF_FFFF;
const RECORD_IN_USE: u16 = 0x1;
const RECORD_IS_DIRECTORY: u16 = 0x2;
const NAMESPACE_DOS_ONLY: u8 = 2;
const RECORD_NUMBER_MASK: u64 = 0x0000_FFFF_FFFF_FFFF;
/// Fixups are always laid out in 512-byte strides, whatever the disk sector size.
const FIXUP_STRIDE: usize = 512;

/// Per-file facts taken from a base record.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RecordMeta {
    pub record: u64,
    pub is_directory: bool,
    pub attributes: u32,
    /// Windows FILETIME of the last content change; zero when absent.
    pub modified: u64,
    pub size: Option<u64>,
}

/// One name of a file. A hard-linked file has several, each with its own parent.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RecordName {
    pub record: u64,
    pub parent: u64,
    pub text_start: u32,
    pub text_len: u32,
}

/// Output of one parse run. Names are slices of `text`.
#[derive(Debug, Default)]
pub struct Batch {
    pub metas: Vec<RecordMeta>,
    pub names: Vec<RecordName>,
    /// Sizes found in extension records, keyed by their base record.
    pub extension_sizes: Vec<(u64, u64)>,
    pub text: String,
}

impl Batch {
    pub fn name(&self, name: &RecordName) -> &str {
        &self.text[name.text_start as usize..(name.text_start + name.text_len) as usize]
    }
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

/// NTFS stores a check value in the last two bytes of each 512-byte stride and
/// keeps the real bytes in an array near the header. A mismatch means the
/// record was caught mid-write, so it is skipped rather than half-read.
fn apply_fixups(record: &mut [u8]) -> Option<()> {
    let array_at = u16_at(record, 4)? as usize;
    let entries = u16_at(record, 6)? as usize;
    if entries == 0 || (entries - 1) * FIXUP_STRIDE > record.len() {
        return None;
    }
    let check = u16_at(record, array_at)?;
    for stride in 1..entries {
        let end = stride * FIXUP_STRIDE;
        if u16_at(record, end - 2)? != check {
            return None;
        }
        let original = u16_at(record, array_at + stride * 2)?;
        record[end - 2..end].copy_from_slice(&original.to_le_bytes());
    }
    Some(())
}

/// Parse `record` (modified in place by the fixup step) and append what it
/// holds to `out`. Unused, damaged and non-file records add nothing.
pub fn parse_record(record: &mut [u8], record_number: u64, out: &mut Batch) {
    let _ = parse(record, record_number, out);
}

fn parse(record: &mut [u8], record_number: u64, out: &mut Batch) -> Option<()> {
    if record.get(..4)? != b"FILE" {
        return None;
    }
    let flags = u16_at(record, 0x16)?;
    if flags & RECORD_IN_USE == 0 {
        return None;
    }
    apply_fixups(record)?;
    let used = (u32_at(record, 0x18)? as usize).min(record.len());
    let record: &[u8] = &record[..used];
    let base = u64_at(record, 0x20)? & RECORD_NUMBER_MASK;
    let owner = if base == 0 { record_number } else { base };

    let mut modified = 0u64;
    let mut attributes = 0u32;
    let mut size = None;
    let mut at = u16_at(record, 0x14)? as usize;
    loop {
        let kind = u32_at(record, at)?;
        if kind == ATTRIBUTE_END {
            break;
        }
        let length = u32_at(record, at + 4)? as usize;
        if length < 0x18 || at + length > record.len() {
            break;
        }
        let attribute = &record[at..at + length];
        let is_resident = attribute[8] == 0;
        let is_unnamed = attribute[9] == 0;
        match kind {
            ATTRIBUTE_STANDARD_INFORMATION if is_resident => {
                let value = u16_at(attribute, 0x14)? as usize;
                modified = u64_at(attribute, value + 8)?;
                attributes = u32_at(attribute, value + 32)?;
            }
            ATTRIBUTE_FILE_NAME if is_resident => {
                let value = u16_at(attribute, 0x14)? as usize;
                push_name(attribute.get(value..)?, owner, out);
            }
            ATTRIBUTE_DATA if is_unnamed && size.is_none() => {
                if is_resident {
                    size = Some(u32_at(attribute, 0x10)? as u64);
                } else if u64_at(attribute, 0x10)? == 0 {
                    // Only the piece that starts at cluster 0 carries the real length.
                    size = Some(u64_at(attribute, 0x30)?);
                }
            }
            _ => {}
        }
        at += length;
    }

    if base == 0 {
        out.metas.push(RecordMeta {
            record: record_number,
            is_directory: flags & RECORD_IS_DIRECTORY != 0,
            attributes,
            modified,
            size,
        });
    } else if let Some(size) = size {
        out.extension_sizes.push((base, size));
    }
    Some(())
}

fn push_name(value: &[u8], owner: u64, out: &mut Batch) -> Option<()> {
    let parent = u64_at(value, 0)? & RECORD_NUMBER_MASK;
    let units = *value.get(0x40)? as usize;
    if *value.get(0x41)? == NAMESPACE_DOS_ONLY {
        return None;
    }
    let raw = value.get(0x42..0x42 + units * 2)?;
    let start = out.text.len();
    let utf16 = raw
        .as_chunks::<2>()
        .0
        .iter()
        .map(|pair| u16::from_le_bytes(*pair));
    out.text
        .extend(char::decode_utf16(utf16).map(|unit| unit.unwrap_or(char::REPLACEMENT_CHARACTER)));
    out.names.push(RecordName {
        record: owner,
        parent,
        text_start: start as u32,
        text_len: (out.text.len() - start) as u32,
    });
    Some(())
}

#[cfg(test)]
#[path = "record_tests.rs"]
mod tests;
