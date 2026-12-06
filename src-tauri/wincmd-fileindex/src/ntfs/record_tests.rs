// SPDX-License-Identifier: AGPL-3.0-or-later
use super::*;

const RECORD_SIZE: usize = 1024;
const FIXUP_ARRAY_AT: usize = 0x30;
const FIRST_ATTRIBUTE_AT: usize = 0x38;
const CHECK_VALUE: u16 = 0xBEEF;

/// Builds a file record the way NTFS lays it out on disk, including fixups.
struct RecordBuilder {
    bytes: Vec<u8>,
    at: usize,
}

impl RecordBuilder {
    fn new(flags: u16, base: u64) -> Self {
        let mut bytes = vec![0u8; RECORD_SIZE];
        bytes[..4].copy_from_slice(b"FILE");
        bytes[4..6].copy_from_slice(&(FIXUP_ARRAY_AT as u16).to_le_bytes());
        bytes[6..8].copy_from_slice(&3u16.to_le_bytes());
        bytes[0x14..0x16].copy_from_slice(&(FIRST_ATTRIBUTE_AT as u16).to_le_bytes());
        bytes[0x16..0x18].copy_from_slice(&flags.to_le_bytes());
        bytes[0x20..0x28].copy_from_slice(&base.to_le_bytes());
        Self {
            bytes,
            at: FIRST_ATTRIBUTE_AT,
        }
    }

    fn resident(mut self, kind: u32, value: &[u8]) -> Self {
        let length = (0x18 + value.len() + 7) & !7;
        let attribute = &mut self.bytes[self.at..self.at + length];
        attribute[..4].copy_from_slice(&kind.to_le_bytes());
        attribute[4..8].copy_from_slice(&(length as u32).to_le_bytes());
        attribute[0x10..0x14].copy_from_slice(&(value.len() as u32).to_le_bytes());
        attribute[0x14..0x16].copy_from_slice(&0x18u16.to_le_bytes());
        attribute[0x18..0x18 + value.len()].copy_from_slice(value);
        self.at += length;
        self
    }

    fn non_resident_data(mut self, first_cluster: u64, data_size: u64) -> Self {
        let length = 0x48;
        let attribute = &mut self.bytes[self.at..self.at + length];
        attribute[..4].copy_from_slice(&ATTRIBUTE_DATA.to_le_bytes());
        attribute[4..8].copy_from_slice(&(length as u32).to_le_bytes());
        attribute[8] = 1;
        attribute[0x10..0x18].copy_from_slice(&first_cluster.to_le_bytes());
        attribute[0x30..0x38].copy_from_slice(&data_size.to_le_bytes());
        self.at += length;
        self
    }

    fn finish(mut self) -> Vec<u8> {
        self.bytes[self.at..self.at + 4].copy_from_slice(&ATTRIBUTE_END.to_le_bytes());
        let used = (self.at + 8) as u32;
        self.bytes[0x18..0x1C].copy_from_slice(&used.to_le_bytes());
        self.bytes[FIXUP_ARRAY_AT..FIXUP_ARRAY_AT + 2].copy_from_slice(&CHECK_VALUE.to_le_bytes());
        for stride in 1..3 {
            let end = stride * FIXUP_STRIDE;
            let saved = [self.bytes[end - 2], self.bytes[end - 1]];
            let slot = FIXUP_ARRAY_AT + stride * 2;
            self.bytes[slot..slot + 2].copy_from_slice(&saved);
            self.bytes[end - 2..end].copy_from_slice(&CHECK_VALUE.to_le_bytes());
        }
        self.bytes
    }
}

fn standard_information(modified: u64, attributes: u32) -> Vec<u8> {
    let mut value = vec![0u8; 48];
    value[8..16].copy_from_slice(&modified.to_le_bytes());
    value[32..36].copy_from_slice(&attributes.to_le_bytes());
    value
}

fn file_name(parent: u64, namespace: u8, name: &str) -> Vec<u8> {
    let units: Vec<u16> = name.encode_utf16().collect();
    let mut value = vec![0u8; 0x42 + units.len() * 2];
    // The top 16 bits are a reuse counter, not part of the record number.
    value[..8].copy_from_slice(&(parent | 7 << 48).to_le_bytes());
    value[0x40] = units.len() as u8;
    value[0x41] = namespace;
    for (index, unit) in units.iter().enumerate() {
        value[0x42 + index * 2..0x44 + index * 2].copy_from_slice(&unit.to_le_bytes());
    }
    value
}

fn parse_one(mut record: Vec<u8>, number: u64) -> Batch {
    let mut batch = Batch::default();
    parse_record(&mut record, number, &mut batch);
    batch
}

#[test]
fn file_record_yields_name_parent_size_and_time() {
    let record = RecordBuilder::new(RECORD_IN_USE, 0)
        .resident(
            ATTRIBUTE_STANDARD_INFORMATION,
            &standard_information(133_000_000_000_000_000, 0x20),
        )
        .resident(ATTRIBUTE_FILE_NAME, &file_name(42, 1, "Résumé 2026.pdf"))
        .non_resident_data(0, 5_000_000_000)
        .finish();
    let batch = parse_one(record, 900);
    assert_eq!(
        batch.metas,
        vec![RecordMeta {
            record: 900,
            is_directory: false,
            attributes: 0x20,
            modified: 133_000_000_000_000_000,
            size: Some(5_000_000_000),
        }]
    );
    assert_eq!(batch.names.len(), 1);
    assert_eq!(batch.names[0].parent, 42);
    assert_eq!(batch.name(&batch.names[0]), "Résumé 2026.pdf");
}

#[test]
fn short_dos_alias_is_not_listed_as_a_second_file() {
    let record = RecordBuilder::new(RECORD_IN_USE, 0)
        .resident(ATTRIBUTE_FILE_NAME, &file_name(5, 1, "Program Files"))
        .resident(ATTRIBUTE_FILE_NAME, &file_name(5, 2, "PROGRA~1"))
        .finish();
    let batch = parse_one(record, 60);
    assert_eq!(batch.names.len(), 1);
    assert_eq!(batch.name(&batch.names[0]), "Program Files");
}

#[test]
fn every_hard_link_name_is_kept_with_its_own_folder() {
    let record = RecordBuilder::new(RECORD_IN_USE, 0)
        .resident(ATTRIBUTE_FILE_NAME, &file_name(100, 1, "a.dll"))
        .resident(ATTRIBUTE_FILE_NAME, &file_name(200, 1, "b.dll"))
        .resident(ATTRIBUTE_DATA, b"tiny")
        .finish();
    let batch = parse_one(record, 61);
    let seen: Vec<(u64, &str)> = batch
        .names
        .iter()
        .map(|n| (n.parent, batch.name(n)))
        .collect();
    assert_eq!(seen, vec![(100, "a.dll"), (200, "b.dll")]);
    assert_eq!(batch.metas[0].size, Some(4));
}

#[test]
fn deleted_record_is_ignored() {
    let record = RecordBuilder::new(0, 0)
        .resident(ATTRIBUTE_FILE_NAME, &file_name(5, 1, "gone.txt"))
        .finish();
    let batch = parse_one(record, 70);
    assert!(batch.metas.is_empty() && batch.names.is_empty());
}

#[test]
fn record_caught_mid_write_is_ignored() {
    let mut record = RecordBuilder::new(RECORD_IN_USE, 0)
        .resident(ATTRIBUTE_FILE_NAME, &file_name(5, 1, "torn.txt"))
        .finish();
    record[FIXUP_STRIDE - 1] ^= 0xFF;
    let batch = parse_one(record, 71);
    assert!(batch.metas.is_empty() && batch.names.is_empty());
}

#[test]
fn size_stored_in_an_extension_record_is_reported_for_its_base() {
    let record = RecordBuilder::new(RECORD_IN_USE, 900)
        .non_resident_data(0, 123_456)
        .finish();
    let batch = parse_one(record, 901);
    assert!(batch.metas.is_empty());
    assert_eq!(batch.extension_sizes, vec![(900, 123_456)]);
}

#[test]
fn later_piece_of_a_fragmented_file_does_not_set_the_size() {
    let record = RecordBuilder::new(RECORD_IN_USE, 900)
        .non_resident_data(4096, 0)
        .finish();
    assert!(parse_one(record, 902).extension_sizes.is_empty());
}

#[test]
fn directory_flag_is_reported() {
    let record = RecordBuilder::new(RECORD_IN_USE | RECORD_IS_DIRECTORY, 0)
        .resident(ATTRIBUTE_FILE_NAME, &file_name(5, 3, "Users"))
        .finish();
    assert!(parse_one(record, 80).metas[0].is_directory);
}

#[test]
fn garbage_bytes_do_not_panic() {
    for seed in 0u8..=255 {
        let mut record: Vec<u8> = (0..RECORD_SIZE)
            .map(|i| (i as u8).wrapping_mul(seed))
            .collect();
        record[..4].copy_from_slice(b"FILE");
        record[0x16] = 1;
        let mut batch = Batch::default();
        parse_record(&mut record, 1, &mut batch);
    }
}
