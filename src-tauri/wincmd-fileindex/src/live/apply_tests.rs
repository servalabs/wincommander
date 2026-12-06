// SPDX-License-Identifier: AGPL-3.0-or-later
use super::*;
use crate::ntfs::journal::{REASON_FILE_CREATE, REASON_HARD_LINK_CHANGE};
use crate::testing::{apply_and_confirm, find, found, record, table_of, FakeDisk, Row};

pub(crate) const DISK: &[Row] = &[
    (100, 5, "Users", true, 0),
    (101, 100, "Meera", true, 0),
    (102, 101, "Documents", true, 0),
    (103, 102, "Invoices", true, 0),
    (110, 103, "acme.pdf", false, 40_000),
    (111, 102, "notes.txt", false, 100),
    (200, 5, "Projects", true, 0),
    (201, 200, "site", true, 0),
    (210, 201, "report.js", false, 900),
    (300, 201, "Reports", true, 0),
    (310, 300, "q1.xlsx", false, 20_000),
    (400, 5, "one", true, 0),
    (401, 5, "two", true, 0),
    (410, 400, "same.dll", false, 9),
    (410, 401, "alias.dll", false, 9),
];

const DOCS: &str = r"C:\Users\Meera\Documents";

fn disk() -> FakeDisk {
    FakeDisk::with_drive('C', DISK)
}

#[test]
fn a_created_file_is_found_with_the_size_the_disk_reports() {
    let (mut table, disk) = (table_of(DISK), disk());
    disk.exists(&format!(r"{DOCS}\new plan.txt"), found(1234, 1_700_000_000));
    let create = record(500, 102, REASON_FILE_CREATE, false, "new plan.txt");
    apply_and_confirm(&mut table, &disk, &[create]);
    let row = table
        .index
        .find_child(table.index.find_folder(DOCS).unwrap(), b"new plan.txt")
        .unwrap();
    assert_eq!(
        find(&table, "new plan"),
        vec![format!(r"{DOCS}\new plan.txt")]
    );
    assert_eq!(
        (table.index.size(row), table.index.modified(row)),
        (1234, 1_700_000_000)
    );
}

#[test]
fn a_created_name_that_is_gone_by_the_time_it_is_checked_is_not_kept() {
    let (mut table, disk) = (table_of(DISK), disk());
    let create = record(500, 102, REASON_FILE_CREATE, false, "short lived.tmp");
    apply_and_confirm(&mut table, &disk, &[create]);
    assert!(find(&table, "short lived").is_empty());
}

#[test]
fn a_deleted_name_is_never_returned() {
    let (mut table, disk) = (table_of(DISK), disk());
    let delete = record(111, 102, REASON_FILE_DELETE, false, "notes.txt");
    apply_and_confirm(&mut table, &disk, &[delete]);
    assert!(find(&table, "notes").is_empty());
    assert!(find(&table, "ext:txt").is_empty());
}

#[test]
fn renaming_a_file_removes_the_old_name_and_adds_the_new_one() {
    let (mut table, disk) = (table_of(DISK), disk());
    disk.exists(&format!(r"{DOCS}\agenda.txt"), found(100, 1_700_000_000));
    let old = record(111, 102, REASON_RENAME_OLD_NAME, false, "notes.txt");
    let new = record(111, 102, REASON_RENAME_NEW_NAME, false, "agenda.txt");
    apply_and_confirm(&mut table, &disk, &[old, new]);
    assert!(find(&table, "notes").is_empty());
    assert_eq!(find(&table, "agenda"), vec![format!(r"{DOCS}\agenda.txt")]);
}

#[test]
fn deleting_one_name_of_a_hard_linked_file_keeps_the_other() {
    let (mut table, disk) = (table_of(DISK), disk());
    let delete = record(410, 400, REASON_FILE_DELETE, false, "same.dll");
    apply_and_confirm(&mut table, &disk, &[delete]);
    assert!(find(&table, "same.dll").is_empty());
    assert_eq!(find(&table, "alias.dll"), vec![r"C:\two\alias.dll"]);
}

#[test]
fn a_new_hard_link_adds_a_second_name_beside_the_first() {
    let (mut table, disk) = (table_of(DISK), disk());
    disk.exists(r"C:\two\link.dll", found(9, 1_700_000_000));
    let link = record(410, 401, REASON_HARD_LINK_CHANGE, false, "link.dll");
    apply_and_confirm(&mut table, &disk, &[link]);
    assert_eq!(find(&table, "link.dll"), vec![r"C:\two\link.dll"]);
    assert_eq!(find(&table, "same.dll"), vec![r"C:\one\same.dll"]);
}

#[test]
fn a_failed_check_never_removes_a_row_and_leaves_it_as_it_was() {
    let (mut table, disk) = (table_of(DISK), disk());
    disk.make_unreadable(&format!(r"{DOCS}\notes.txt"));
    let touch = record(111, 102, 0x2, false, "notes.txt");
    apply_and_confirm(&mut table, &disk, &[touch]);
    let row = table
        .index
        .find_child(table.index.find_folder(DOCS).unwrap(), b"notes.txt")
        .unwrap();
    assert_eq!(table.index.size(row), 100);
    assert_eq!(find(&table, "notes"), vec![format!(r"{DOCS}\notes.txt")]);
}

#[test]
fn a_file_missing_from_the_disk_is_marked_gone_when_touched() {
    let (mut table, disk) = (table_of(DISK), disk());
    let touch = record(111, 102, 0x2, false, "notes.txt");
    apply_and_confirm(&mut table, &disk, &[touch]);
    assert!(find(&table, "notes").is_empty());
}

#[test]
fn a_write_updates_size_and_date_in_place() {
    let (mut table, disk) = (table_of(DISK), disk());
    disk.exists(&format!(r"{DOCS}\notes.txt"), found(9_999, 1_790_000_000));
    let write = record(111, 102, 0x2, false, "notes.txt");
    let rows_before = table.index.len();
    apply_and_confirm(&mut table, &disk, &[write]);
    let row = table
        .index
        .find_child(table.index.find_folder(DOCS).unwrap(), b"notes.txt")
        .unwrap();
    assert_eq!(table.index.size(row), 9_999);
    assert_eq!(table.index.len(), rows_before);
}

#[test]
fn replaying_a_batch_the_table_already_reflects_changes_nothing() {
    let (mut table, disk) = (table_of(DISK), disk());
    disk.exists(&format!(r"{DOCS}\once.txt"), found(5, 1_700_000_000));
    let batch = [record(500, 102, REASON_FILE_CREATE, false, "once.txt")];
    apply_and_confirm(&mut table, &disk, &batch);
    let rows = table.index.len();
    apply_and_confirm(&mut table, &disk, &batch);
    assert_eq!(table.index.len(), rows);
    assert_eq!(find(&table, "once").len(), 1);
}

#[test]
fn a_record_in_a_folder_the_table_does_not_know_is_ignored() {
    let (mut table, disk) = (table_of(DISK), disk());
    let rows = table.index.len();
    let stray = record(500, 9_999, REASON_FILE_CREATE, false, "stray.txt");
    apply_and_confirm(&mut table, &disk, &[stray]);
    assert_eq!(table.index.len(), rows);
}

#[test]
fn text_does_not_match_across_the_last_base_name_and_the_first_appended_one() {
    let (mut table, disk) = (table_of(DISK), disk());
    let last = table.index.lower_name(table.index.len() - 1).to_vec();
    let tail = String::from_utf8_lossy(&last[last.len() - 3..]).into_owned();
    disk.exists(r"C:\one\zeta.txt", found(1, 1_700_000_000));
    let create = record(500, 400, REASON_FILE_CREATE, false, "zeta.txt");
    apply_and_confirm(&mut table, &disk, &[create]);
    assert_eq!(find(&table, &format!("{tail}zet")), Vec::<String>::new());
    assert_eq!(find(&table, "zeta"), vec![r"C:\one\zeta.txt"]);
}

#[test]
fn the_same_name_created_again_after_a_delete_is_found_once() {
    let (mut table, disk) = (table_of(DISK), disk());
    disk.exists(&format!(r"{DOCS}\notes.txt"), found(7, 1_700_000_000));
    let batch = [
        record(111, 102, REASON_FILE_DELETE, false, "notes.txt"),
        record(520, 102, REASON_FILE_CREATE, false, "notes.txt"),
    ];
    apply_and_confirm(&mut table, &disk, &batch);
    assert_eq!(find(&table, "notes").len(), 1);
}
