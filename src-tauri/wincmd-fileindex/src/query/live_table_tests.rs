// SPDX-License-Identifier: AGPL-3.0-or-later
//! How queries behave on a table that was edited after the build.
use crate::live::apply::tests::DISK;
use crate::live::apply::Table;
use crate::ntfs::journal::{
    REASON_FILE_CREATE, REASON_FILE_DELETE, REASON_RENAME_NEW_NAME, REASON_RENAME_OLD_NAME,
};
use crate::query::{parse, search, Clock, Order};
use crate::testing::{apply_and_confirm, find, found, record, table_of, FakeDisk, NOW};

const DOCS: &str = r"C:\Users\Meera\Documents";

fn dir_stat() -> crate::disk::Stat {
    crate::disk::Stat::Found(crate::disk::StatInfo {
        size: 0,
        modified: 1_700_000_000,
        attributes: 0x10,
    })
}

/// Invoices (record 103) becomes Bills, in place.
fn renamed_folder() -> Table {
    let (mut table, disk) = (table_of(DISK), FakeDisk::with_drive('C', DISK));
    disk.exists(&format!(r"{DOCS}\Bills"), dir_stat());
    let batch = [
        record(103, 102, REASON_RENAME_OLD_NAME, true, "Invoices"),
        record(103, 102, REASON_RENAME_NEW_NAME, true, "Bills"),
    ];
    apply_and_confirm(&mut table, &disk, &batch);
    table
}

#[test]
fn files_below_a_renamed_folder_show_the_new_path() {
    let table = renamed_folder();
    assert_eq!(
        find(&table, "acme"),
        vec![format!(r"{DOCS}\Bills\acme.pdf")]
    );
}

#[test]
fn a_word_from_the_new_folder_name_matches_and_one_from_the_old_does_not() {
    let table = renamed_folder();
    assert_eq!(find(&table, "bills acme").len(), 1);
    assert!(find(&table, "invoices acme").is_empty());
}

#[test]
fn scope_follows_the_new_folder_and_the_old_location_is_empty() {
    let table = renamed_folder();
    assert_eq!(find(&table, &format!(r"in:{DOCS}\Bills acme")).len(), 1);
    assert!(find(&table, &format!(r"in:{DOCS}\Invoices acme")).is_empty());
}

#[test]
fn a_folder_moved_elsewhere_takes_its_files_and_their_ancestor_words_along() {
    let (mut table, disk) = (table_of(DISK), FakeDisk::with_drive('C', DISK));
    disk.exists(&format!(r"{DOCS}\Reports"), dir_stat());
    let batch = [
        record(300, 201, REASON_RENAME_OLD_NAME, true, "Reports"),
        record(300, 102, REASON_RENAME_NEW_NAME, true, "Reports"),
    ];
    apply_and_confirm(&mut table, &disk, &batch);
    assert_eq!(find(&table, "q1"), vec![format!(r"{DOCS}\Reports\q1.xlsx")]);
    assert!(find(&table, "projects q1").is_empty());
    assert_eq!(find(&table, "documents q1").len(), 1);
    assert!(find(&table, r"in:C:\Projects\site q1").is_empty());
    assert_eq!(find(&table, &format!(r"in:{DOCS} q1")).len(), 1);
}

#[test]
fn a_folder_renamed_twice_still_carries_its_files() {
    let (mut table, disk) = (table_of(DISK), FakeDisk::with_drive('C', DISK));
    disk.exists(&format!(r"{DOCS}\Final"), dir_stat());
    let batch = [
        record(103, 102, REASON_RENAME_OLD_NAME, true, "Invoices"),
        record(103, 102, REASON_RENAME_NEW_NAME, true, "Draft"),
        record(103, 102, REASON_RENAME_OLD_NAME, true, "Draft"),
        record(103, 102, REASON_RENAME_NEW_NAME, true, "Final"),
    ];
    apply_and_confirm(&mut table, &disk, &batch);
    assert_eq!(
        find(&table, "acme"),
        vec![format!(r"{DOCS}\Final\acme.pdf")]
    );
    assert_eq!(find(&table, &format!(r"in:{DOCS}\Final acme")).len(), 1);
}

#[test]
fn a_file_below_a_deleted_folder_is_unreachable_even_without_its_own_delete_record() {
    let (mut table, disk) = (table_of(DISK), FakeDisk::with_drive('C', DISK));
    apply_and_confirm(
        &mut table,
        &disk,
        &[record(300, 201, REASON_FILE_DELETE, true, "Reports")],
    );
    assert!(find(&table, "q1").is_empty());
    // Limit-only queries take the every-row path.
    assert!(find(&table, "ext:xlsx").is_empty());
    assert!(find(&table, "folder: reports").is_empty());
}

#[test]
fn excluded_folders_hide_everything_inside_whatever_the_case() {
    let table = table_of(DISK);
    let clock = Clock {
        now: NOW as i64,
        utc_offset: 0,
    };
    let mut query = parse("acme", clock).unwrap();
    query.excluded_folders = vec![r"c:\USERS\meera\documents\".into()];
    assert_eq!(search(&table.index, &query, 10, NOW).total, 0);
    query.excluded_folders = vec![r"C:\Projects".into()];
    assert_eq!(search(&table.index, &query, 10, NOW).total, 1);
    // A limit-only query takes the every-row path.
    query.terms.clear();
    query.extensions = vec!["pdf".into()];
    query.excluded_folders = vec![r"C:\Users".into()];
    assert_eq!(search(&table.index, &query, 10, NOW).total, 0);
}

#[test]
fn a_scope_inside_an_excluded_folder_returns_nothing_and_text_cannot_widen_the_exclusion() {
    let table = table_of(DISK);
    let clock = Clock {
        now: NOW as i64,
        utc_offset: 0,
    };
    let excluded = vec![r"C:\Users\Meera".to_owned()];
    for text in [
        format!(r"in:{DOCS} acme"),
        r"in:C:\Users\Meera acme".to_owned(),
        r"in:C:\ acme".to_owned(),
        r"in:C:\Users acme".to_owned(),
        "acme".to_owned(),
    ] {
        let mut query = parse(&text, clock).unwrap();
        query.excluded_folders = excluded.clone();
        assert_eq!(search(&table.index, &query, 10, NOW).total, 0, "{text}");
    }
    let mut outside = parse("report", clock).unwrap();
    outside.excluded_folders = excluded;
    // report.js and the Reports folder, both under C:\Projects.
    assert_eq!(search(&table.index, &outside, 10, NOW).total, 2);
}

#[test]
fn an_exclusion_applies_to_folders_that_were_renamed_into_it() {
    let (mut table, disk) = (table_of(DISK), FakeDisk::with_drive('C', DISK));
    disk.exists(&format!(r"{DOCS}\Reports"), dir_stat());
    let batch = [
        record(300, 201, REASON_RENAME_OLD_NAME, true, "Reports"),
        record(300, 102, REASON_RENAME_NEW_NAME, true, "Reports"),
    ];
    apply_and_confirm(&mut table, &disk, &batch);
    let clock = Clock {
        now: NOW as i64,
        utc_offset: 0,
    };
    let mut query = parse("q1", clock).unwrap();
    query.excluded_folders = vec![DOCS.to_owned()];
    assert_eq!(search(&table.index, &query, 10, NOW).total, 0);
}

#[test]
fn modified_order_decides_which_rows_survive_the_limit() {
    let (mut table, disk) = (table_of(DISK), FakeDisk::with_drive('C', DISK));
    disk.exists(
        &format!(r"{DOCS}\fresh report.txt"),
        found(1, 1_790_000_000),
    );
    let create = record(600, 102, REASON_FILE_CREATE, false, "fresh report.txt");
    apply_and_confirm(&mut table, &disk, &[create]);
    let clock = Clock {
        now: NOW as i64,
        utc_offset: 0,
    };
    let mut query = parse("report", clock).unwrap();
    query.order = Order::ModifiedDesc;
    let top = search(&table.index, &query, 1, NOW).hits[0];
    assert_eq!(table.index.name(top.row as usize), "fresh report.txt");
    query.order = Order::SizeDesc;
    let top = search(&table.index, &query, 1, NOW).hits[0];
    assert_eq!(table.index.name(top.row as usize), "report.js");
}
