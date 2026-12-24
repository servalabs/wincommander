// SPDX-License-Identifier: AGPL-3.0-or-later
use super::*;
use crate::ntfs::{Batch, RecordMeta, RecordName};

pub(crate) const FILETIME_2026: u64 = 134_000_000_000_000_000;

/// Hand-built scan: `(record, parent, name, is_directory, size)`.
pub(crate) fn scan_of(rows: &[(u64, u64, &str, bool, u64)]) -> Scan {
    let mut batch = Batch::default();
    batch.metas.push(RecordMeta {
        record: ROOT_RECORD as u64,
        is_directory: true,
        attributes: 0,
        modified: 0,
        size: None,
    });
    let mut seen = std::collections::HashSet::new();
    for (record, parent, name, is_directory, size) in rows {
        if seen.insert(*record) {
            batch.metas.push(RecordMeta {
                record: *record,
                is_directory: *is_directory,
                attributes: 0,
                modified: FILETIME_2026,
                size: (!is_directory).then_some(*size),
            });
        }
        let start = batch.text.len() as u32;
        batch.text.push_str(name);
        batch.names.push(RecordName {
            record: *record,
            parent: *parent,
            text_start: start,
            text_len: name.len() as u32,
        });
    }
    Scan {
        batches: vec![batch],
        record_slots: rows.iter().map(|row| row.0 + 1).max().unwrap_or(0).max(4096),
    }
}

fn paths(index: &VolumeIndex) -> Vec<String> {
    let mut paths: Vec<String> = (0..index.len()).map(|row| index.path(row)).collect();
    paths.sort();
    paths
}

#[test]
fn paths_are_rebuilt_from_parent_links_with_original_case() {
    let scan = scan_of(&[
        (100, 5, "Users", true, 0),
        (101, 100, "Meera", true, 0),
        (102, 101, "Résumé.PDF", false, 2048),
    ]);
    let index = build("C:", &scan);
    assert_eq!(
        paths(&index),
        vec![
            r"C:\",
            r"C:\Users",
            r"C:\Users\Meera",
            r"C:\Users\Meera\Résumé.PDF",
        ]
    );
    let file = (0..index.len())
        .find(|&row| index.name(row) == "Résumé.PDF")
        .unwrap();
    assert_eq!(index.lower_name(file), "résumé.pdf".as_bytes());
    assert_eq!(index.size(file), 2048);
    assert!(index.modified(file) > 1_700_000_000);
    assert!(!index.is_directory(file));
    assert_eq!(
        index.extensions[index.extension[file] as usize].as_ref(),
        "pdf"
    );
}

#[test]
fn a_child_listed_before_its_parent_is_still_placed() {
    let scan = scan_of(&[
        (300, 200, "deep.txt", false, 1),
        (200, 150, "inner", true, 0),
        (150, 5, "outer", true, 0),
    ]);
    assert!(paths(&build("D:", &scan)).contains(&r"D:\outer\inner\deep.txt".to_string()));
}

#[test]
fn every_folder_row_comes_after_its_parent_and_before_all_files() {
    let scan = scan_of(&[
        (40, 5, "a", true, 0),
        (41, 40, "b", true, 0),
        (42, 41, "c", true, 0),
        (50, 42, "f.txt", false, 1),
        (51, 5, "g.txt", false, 1),
    ]);
    let index = build("C:", &scan);
    assert_eq!(index.folder_count(), 4);
    for row in 1..index.len() {
        let parent = index.parent[row] as usize;
        assert!(parent < row && parent < index.folder_count());
        assert_eq!(index.is_directory(row), row < index.folder_count());
    }
}

#[test]
fn ntfs_internal_files_and_unreachable_trees_are_left_out() {
    let scan = scan_of(&[
        (0, 5, "$MFT", false, 1),
        (11, 5, "$Extend", true, 0),
        (30, 11, "$UsnJrnl", false, 1),
        (60, 999, "orphan.txt", false, 1),
        (61, 5, "kept.txt", false, 1),
    ]);
    assert_eq!(paths(&build("C:", &scan)), vec![r"C:\", r"C:\kept.txt"]);
}

#[test]
fn a_hard_linked_file_appears_once_per_name() {
    let scan = scan_of(&[
        (40, 5, "one", true, 0),
        (41, 5, "two", true, 0),
        (70, 40, "same.dll", false, 9),
        (70, 41, "alias.dll", false, 9),
    ]);
    let listed = paths(&build("C:", &scan));
    assert!(listed.contains(&r"C:\one\same.dll".to_string()));
    assert!(listed.contains(&r"C:\two\alias.dll".to_string()));
}

#[test]
fn size_found_only_in_an_extension_record_is_used() {
    let mut scan = scan_of(&[(80, 5, "big.vhdx", false, 0)]);
    scan.batches[0].metas.last_mut().unwrap().size = None;
    scan.batches[0].extension_sizes.push((80, 77_000_000_000));
    let index = build("C:", &scan);
    assert_eq!(index.size(1), 77_000_000_000);
}

#[test]
fn folder_lookup_ignores_case_and_rejects_other_volumes() {
    let scan = scan_of(&[(100, 5, "Users", true, 0), (101, 100, "Meera", true, 0)]);
    let index = build("C:", &scan);
    let row = index.find_folder(r"c:\users\MEERA").unwrap();
    assert_eq!(index.path(row), r"C:\Users\Meera");
    assert_eq!(index.find_folder(r"C:\"), Some(0));
    assert_eq!(index.find_folder(r"D:\Users"), None);
    assert_eq!(index.find_folder(r"C:\Missing"), None);
}
