// SPDX-License-Identifier: AGPL-3.0-or-later
use std::cell::Cell;

use super::*;
use crate::live::apply::tests::DISK;
use crate::ntfs::journal::{REASON_FILE_CREATE, REASON_FILE_DELETE};
use crate::testing::{find, found, record, FakeDisk};

const DOCS: &str = r"C:\Users\Meera\Documents";
const ALWAYS: &dyn Fn() -> bool = &|| true;

fn rig() -> (Arc<FakeDisk>, LiveVolume) {
    let disk = Arc::new(FakeDisk::with_drive('C', DISK));
    let live = LiveVolume::open(disk.clone(), 'C', 0).unwrap();
    (disk, live)
}

fn create(disk: &FakeDisk, record_number: u64, name: &str) {
    disk.exists(&format!(r"{DOCS}\{name}"), found(10, 1_700_000_000));
    disk.push(
        'C',
        record(record_number, 102, REASON_FILE_CREATE, false, name),
    );
}

#[test]
fn changes_made_while_the_scan_ran_are_replayed_from_before_the_scan_position() {
    let disk = Arc::new(FakeDisk::with_drive('C', DISK));
    // Journaled, but the scan above did not see it.
    create(&disk, 700, "late arrival.txt");
    let live = LiveVolume::open(disk.clone(), 'C', 0).unwrap();
    assert_eq!(find(&live.read(), "late arrival").len(), 1);
}

#[test]
fn refresh_applies_new_journal_records_and_nothing_twice() {
    let (disk, live) = rig();
    create(&disk, 701, "fresh.txt");
    assert_eq!(live.refresh(1, ALWAYS), Refreshed::Updated);
    assert_eq!(find(&live.read(), "fresh").len(), 1);
    assert_eq!(live.refresh(2, ALWAYS), Refreshed::Unchanged);
    assert_eq!(find(&live.read(), "fresh").len(), 1);
}

#[test]
fn a_replaced_journal_rebuilds_the_table_from_a_new_scan() {
    let (disk, live) = rig();
    disk.replace_journal('C');
    let mut rows = DISK.to_vec();
    rows.push((900, 102, "after the gap.txt", false, 1));
    disk.set_rows('C', &rows);
    assert_eq!(live.refresh(1, ALWAYS), Refreshed::Rescanned);
    assert_eq!(disk.scans('C'), 2);
    assert_eq!(find(&live.read(), "after the gap").len(), 1);
    // The new table follows the new journal.
    create(&disk, 702, "following.txt");
    assert_eq!(live.refresh(2, ALWAYS), Refreshed::Updated);
}

#[test]
fn a_volume_without_a_journal_is_rebuilt_at_most_every_five_minutes() {
    let disk = Arc::new(FakeDisk::with_drive('C', DISK));
    disk.remove_journal('C');
    let live = LiveVolume::open(disk.clone(), 'C', 0).unwrap();
    assert_eq!(live.refresh(60_000, ALWAYS), Refreshed::Unchanged);
    assert_eq!(
        live.refresh(NO_JOURNAL_RESCAN_MS - 1, ALWAYS),
        Refreshed::Unchanged
    );
    assert_eq!(disk.scans('C'), 1);
    assert_eq!(
        live.refresh(NO_JOURNAL_RESCAN_MS, ALWAYS),
        Refreshed::Rescanned
    );
    assert_eq!(
        live.refresh(NO_JOURNAL_RESCAN_MS + 1, ALWAYS),
        Refreshed::Unchanged
    );
    assert_eq!(disk.scans('C'), 2);
}

#[test]
fn a_journal_that_disappears_stops_live_updates_instead_of_failing() {
    let (disk, live) = rig();
    disk.remove_journal('C');
    assert_eq!(live.refresh(1, ALWAYS), Refreshed::Unchanged);
    assert_eq!(disk.scans('C'), 1);
}

#[test]
fn more_than_a_quarter_of_the_rows_gone_triggers_a_rebuild() {
    let (disk, live) = rig();
    for (file, parent, name) in [
        (110, 103, "acme.pdf"),
        (111, 102, "notes.txt"),
        (210, 201, "report.js"),
        (310, 300, "q1.xlsx"),
        (410, 400, "same.dll"),
    ] {
        disk.push('C', record(file, parent, REASON_FILE_DELETE, false, name));
    }
    assert_eq!(live.refresh(1, ALWAYS), Refreshed::Rescanned);
    assert_eq!(disk.scans('C'), 2);
}

#[test]
fn a_huge_batch_is_rebuilt_instead_of_applied_name_by_name() {
    let (disk, live) = rig();
    for number in 0..=MAX_CHANGED_NAMES as u64 {
        disk.push(
            'C',
            record(
                1_000 + number,
                102,
                REASON_FILE_CREATE,
                false,
                &format!("bulk{number}.dat"),
            ),
        );
    }
    assert_eq!(live.refresh(1, ALWAYS), Refreshed::Rescanned);
}

#[test]
fn nothing_is_read_or_rebuilt_for_a_volume_that_is_no_longer_allowed() {
    let (disk, live) = rig();
    create(&disk, 703, "secret.txt");
    assert_eq!(live.refresh(1, &|| false), Refreshed::NotEligible);
    assert!(find(&live.read(), "secret").is_empty());
}

#[test]
fn a_rebuilt_table_is_discarded_when_the_drive_stops_being_allowed_during_the_scan() {
    let (disk, live) = rig();
    disk.replace_journal('C');
    let mut rows = DISK.to_vec();
    rows.push((900, 102, "from another disk.txt", false, 1));
    disk.set_rows('C', &rows);
    let calls = Cell::new(0);
    let allowed_once = || {
        calls.set(calls.get() + 1);
        calls.get() == 1
    };
    assert_eq!(live.refresh(1, &allowed_once), Refreshed::NotEligible);
    assert!(find(&live.read(), "another disk").is_empty());
}

#[test]
fn a_failed_rebuild_keeps_the_old_table_and_does_not_retry_on_every_refresh() {
    let (disk, live) = rig();
    disk.replace_journal('C');
    disk.fail_scans('C');
    assert_eq!(live.refresh(1, ALWAYS), Refreshed::Failed);
    assert_eq!(find(&live.read(), "notes").len(), 1);
    assert_eq!(live.refresh(2, ALWAYS), Refreshed::Unchanged);
    assert_eq!(disk.scans('C'), 2);
}
