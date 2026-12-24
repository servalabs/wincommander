// SPDX-License-Identifier: AGPL-3.0-or-later
use super::*;

/// Sequence number bits sit above bit 47 and must not change which record a reference names.
const SEQUENCE: u64 = 7 << 48;

pub(crate) fn record_bytes(
    file: u64,
    parent: u64,
    usn: i64,
    reason: u32,
    attributes: u32,
    name: &str,
) -> Vec<u8> {
    let units: Vec<u8> = name.encode_utf16().flat_map(u16::to_le_bytes).collect();
    let length = (60 + units.len()).next_multiple_of(8);
    let mut bytes = vec![0u8; length];
    bytes[0..4].copy_from_slice(&(length as u32).to_le_bytes());
    bytes[4..6].copy_from_slice(&2u16.to_le_bytes());
    bytes[8..16].copy_from_slice(&(file | SEQUENCE).to_le_bytes());
    bytes[16..24].copy_from_slice(&(parent | SEQUENCE).to_le_bytes());
    bytes[24..32].copy_from_slice(&usn.to_le_bytes());
    bytes[40..44].copy_from_slice(&reason.to_le_bytes());
    bytes[52..56].copy_from_slice(&attributes.to_le_bytes());
    bytes[56..58].copy_from_slice(&(units.len() as u16).to_le_bytes());
    bytes[58..60].copy_from_slice(&60u16.to_le_bytes());
    bytes[60..60 + units.len()].copy_from_slice(&units);
    bytes
}

#[test]
fn record_fields_are_read_from_their_offsets_and_sequence_bits_are_dropped() {
    let bytes = record_bytes(
        0x1234,
        0x55,
        4096,
        REASON_FILE_CREATE | 0x8000_0000,
        0x10,
        "Résumé.pdf",
    );
    let records = decode_records(&bytes);
    assert_eq!(
        records,
        vec![UsnRecord {
            file: 0x1234,
            parent: 0x55,
            usn: 4096,
            reason: REASON_FILE_CREATE | 0x8000_0000,
            attributes: 0x10,
            name: "Résumé.pdf".into(),
        }]
    );
}

#[test]
fn several_records_laid_end_to_end_decode_in_order() {
    let mut bytes = record_bytes(10, 5, 100, REASON_RENAME_OLD_NAME, 0x20, "old.txt");
    bytes.extend(record_bytes(
        10,
        5,
        200,
        REASON_RENAME_NEW_NAME,
        0x20,
        "new.txt",
    ));
    bytes.extend(record_bytes(11, 5, 300, REASON_FILE_DELETE, 0x20, "x"));
    let names: Vec<_> = decode_records(&bytes)
        .into_iter()
        .map(|record| (record.usn, record.name))
        .collect();
    assert_eq!(
        names,
        vec![
            (100, "old.txt".into()),
            (200, "new.txt".into()),
            (300, "x".into())
        ]
    );
}

#[test]
fn a_record_cut_short_ends_decoding_without_a_panic() {
    let mut bytes = record_bytes(10, 5, 100, REASON_FILE_CREATE, 0, "complete.txt");
    let second = record_bytes(11, 5, 200, REASON_FILE_CREATE, 0, "cut-off.txt");
    bytes.extend(&second[..second.len() - 8]);
    let records = decode_records(&bytes);
    assert_eq!(records.len(), 1);
    assert_eq!(records[0].name, "complete.txt");
}

#[test]
fn a_name_pointing_outside_its_record_is_skipped() {
    let mut bytes = record_bytes(10, 5, 100, REASON_FILE_CREATE, 0, "a.txt");
    bytes[56..58].copy_from_slice(&200u16.to_le_bytes());
    assert!(decode_records(&bytes).is_empty());
}

#[test]
fn records_of_another_version_are_skipped_not_misread() {
    let mut other = record_bytes(10, 5, 100, REASON_FILE_CREATE, 0, "v3.txt");
    other[4..6].copy_from_slice(&3u16.to_le_bytes());
    let mut bytes = other;
    bytes.extend(record_bytes(11, 5, 200, REASON_FILE_CREATE, 0, "v2.txt"));
    let records = decode_records(&bytes);
    assert_eq!(records.len(), 1);
    assert_eq!(records[0].name, "v2.txt");
}

#[test]
fn zero_length_record_stops_decoding_instead_of_looping() {
    assert!(decode_records(&[0u8; 64]).is_empty());
}

#[test]
fn reply_starts_with_the_position_to_continue_from() {
    let mut reply = 777i64.to_le_bytes().to_vec();
    reply.extend(record_bytes(10, 5, 100, REASON_FILE_CREATE, 0, "a"));
    let (next, body) = split_reply(&reply).unwrap();
    assert_eq!(next, 777);
    assert_eq!(decode_records(body).len(), 1);
    assert!(split_reply(&[1, 2, 3]).is_none());
}

#[test]
fn inactive_and_deleting_journals_mean_no_journal_and_trimmed_history_means_gap() {
    assert_eq!(classify_error(1179), Some(Failure::NoJournal));
    assert_eq!(classify_error(1178), Some(Failure::NoJournal));
    assert_eq!(classify_error(1181), Some(Failure::Gap));
    assert_eq!(classify_error(5), None);
}

#[test]
fn no_code_in_the_crate_asks_windows_to_create_a_journal() {
    // The service must never switch a journal on: Pro's journal-clearing feature relies on it.
    let forbidden = ["FSCTL_CREATE", "_USN_JOURNAL"].concat();
    let sources = [
        include_str!("journal.rs"),
        include_str!("volume.rs"),
        include_str!("mod.rs"),
        include_str!("../disk.rs"),
        include_str!("../live.rs"),
        include_str!("../live/apply.rs"),
        include_str!("../host.rs"),
        include_str!("../host/state.rs"),
        include_str!("../live/confirm.rs"),
    ];
    for (number, source) in sources.iter().enumerate() {
        let mentions = source
            .lines()
            .filter(|line| !line.contains("forbidden") && line.contains(&forbidden))
            .count();
        assert_eq!(
            mentions, 0,
            "source {number} mentions the create control code"
        );
    }
}
