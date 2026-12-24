// SPDX-License-Identifier: AGPL-3.0-or-later
use super::*;
use crate::live::apply::apply_batch;
use crate::ntfs::journal::REASON_FILE_DELETE;
use crate::testing::{record, table_of};

fn row_named(index: &VolumeIndex, name: &str) -> usize {
    (0..index.len())
        .find(|&row| index.name(row) == name)
        .unwrap_or_else(|| panic!("no row named {name}"))
}

#[test]
fn a_path_joins_to_its_folder_without_a_doubled_separator() {
    assert_eq!(join(r"C:\", "a.txt"), r"C:\a.txt");
    assert_eq!(join(r"C:\Docs", "a.txt"), r"C:\Docs\a.txt");
}

#[test]
fn a_folder_is_named_once_however_many_hits_it_holds() {
    let table = table_of(&[
        (100, 5, "Docs", true, 0),
        (101, 100, "a.txt", false, 1),
        (102, 100, "b.txt", false, 1),
    ]);
    let (mut ids, mut folders) = (FolderIds::new(), Vec::new());
    let first = folder_id(&table.index, 0, row_named(&table.index, "a.txt"), &mut ids, &mut folders);
    let second = folder_id(&table.index, 0, row_named(&table.index, "b.txt"), &mut ids, &mut folders);
    assert_eq!((first, second), (Some(0), Some(0)));
    assert_eq!(folders, vec![(0, r"C:\Docs".to_owned())]);
}

/// Docs > Sub > f.txt, with Docs then deleted by the journal and nothing to replace it.
#[test]
fn a_hit_whose_folder_chain_is_broken_has_no_folder_and_so_is_hidden() {
    let mut table = table_of(&[
        (100, 5, "Docs", true, 0),
        (101, 100, "Sub", true, 0),
        (102, 101, "f.txt", false, 1),
    ]);
    apply_batch(&mut table, &[record(100, 5, REASON_FILE_DELETE, true, "Docs")]);
    let (mut ids, mut folders) = (FolderIds::new(), Vec::new());
    let sub = row_named(&table.index, "Sub");
    let file = row_named(&table.index, "f.txt");
    // The parent itself is gone.
    assert_eq!(folder_id(&table.index, 0, sub, &mut ids, &mut folders), None);
    // The parent is alive but its own path cannot be built.
    assert!(table.index.live_parent(file).is_some());
    assert_eq!(folder_id(&table.index, 0, file, &mut ids, &mut folders), None);
    assert!(folders.is_empty(), "nothing is offered to the gate");
}
