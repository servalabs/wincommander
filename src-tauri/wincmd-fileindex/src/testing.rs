// SPDX-License-Identifier: AGPL-3.0-or-later
//! A scripted disk and small builders shared by the tests of the live layers.
use std::collections::{HashMap, HashSet};
use std::io;
use std::sync::Mutex;

use crate::build::{build_table, tests::scan_of, Built};
use crate::disk::{Disk, Stat, StatInfo};
use crate::live::apply::Table;
use crate::ntfs::journal::{Cursor, JournalRead, JournalState, Position, UsnRecord};

pub(crate) const ATTRIBUTE_ARCHIVE: u32 = 0x20;
pub(crate) const ATTRIBUTE_DIRECTORY: u32 = 0x10;

/// `(record, parent record, name, is_directory, size)`, as `scan_of` takes them.
pub(crate) type Row = (u64, u64, &'static str, bool, u64);

pub(crate) fn table_of(rows: &[Row]) -> Table {
    build_table("C:", &scan_of(rows)).into()
}

pub(crate) fn record(
    file: u64,
    parent: u64,
    reason: u32,
    is_directory: bool,
    name: &str,
) -> UsnRecord {
    UsnRecord {
        file,
        parent,
        usn: 0,
        reason,
        attributes: if is_directory {
            ATTRIBUTE_DIRECTORY
        } else {
            ATTRIBUTE_ARCHIVE
        },
        name: name.to_owned(),
    }
}

pub(crate) fn found(size: u64, modified: u32) -> Stat {
    Stat::Found(StatInfo {
        size,
        modified,
        attributes: ATTRIBUTE_ARCHIVE,
    })
}

#[derive(Default)]
struct Drive {
    rows: Vec<(u64, u64, String, bool, u64)>,
    has_journal: bool,
    journal_id: u64,
    first_usn: i64,
    next_usn: i64,
    records: Vec<UsnRecord>,
    scans: usize,
    scan_fails: bool,
}

#[derive(Default)]
struct State {
    drives: HashMap<char, Drive>,
    /// What exists on the disk, by lower-cased full path.
    files: HashMap<String, Stat>,
    unreadable: HashSet<String>,
    journal_delay: std::time::Duration,
}

#[derive(Default)]
pub(crate) struct FakeDisk {
    state: Mutex<State>,
}

impl FakeDisk {
    pub(crate) fn with_drive(drive: char, rows: &[Row]) -> Self {
        let disk = Self::default();
        disk.add_drive(drive, rows);
        disk
    }

    pub(crate) fn add_drive(&self, drive: char, rows: &[Row]) {
        self.state.lock().unwrap().drives.insert(
            drive,
            Drive {
                rows: rows
                    .iter()
                    .map(|(r, p, n, d, s)| (*r, *p, (*n).to_owned(), *d, *s))
                    .collect(),
                has_journal: true,
                journal_id: 1,
                ..Drive::default()
            },
        );
    }

    /// Replaces what a later scan of the drive reads.
    pub(crate) fn set_rows(&self, drive: char, rows: &[Row]) {
        let mut state = self.state.lock().unwrap();
        state.drives.get_mut(&drive).unwrap().rows = rows
            .iter()
            .map(|(r, p, n, d, s)| (*r, *p, (*n).to_owned(), *d, *s))
            .collect();
    }

    pub(crate) fn push(&self, drive: char, mut record: UsnRecord) {
        let mut state = self.state.lock().unwrap();
        let drive = state.drives.get_mut(&drive).unwrap();
        record.usn = drive.next_usn;
        drive.next_usn += 100;
        drive.records.push(record);
    }

    pub(crate) fn exists(&self, path: &str, stat: Stat) {
        self.state
            .lock()
            .unwrap()
            .files
            .insert(path.to_lowercase(), stat);
    }

    pub(crate) fn slow_journal(&self, delay: std::time::Duration) {
        self.state.lock().unwrap().journal_delay = delay;
    }

    pub(crate) fn make_unreadable(&self, path: &str) {
        self.state
            .lock()
            .unwrap()
            .unreadable
            .insert(path.to_lowercase());
    }

    pub(crate) fn remove_journal(&self, drive: char) {
        self.state
            .lock()
            .unwrap()
            .drives
            .get_mut(&drive)
            .unwrap()
            .has_journal = false;
    }

    pub(crate) fn replace_journal(&self, drive: char) {
        let mut state = self.state.lock().unwrap();
        let drive = state.drives.get_mut(&drive).unwrap();
        drive.journal_id += 1;
        drive.records.clear();
    }

    pub(crate) fn fail_scans(&self, drive: char) {
        self.state
            .lock()
            .unwrap()
            .drives
            .get_mut(&drive)
            .unwrap()
            .scan_fails = true;
    }

    pub(crate) fn scans(&self, drive: char) -> usize {
        self.state.lock().unwrap().drives[&drive].scans
    }
}

impl Disk for FakeDisk {
    fn scan(&self, drive: char) -> io::Result<Built> {
        let mut state = self.state.lock().unwrap();
        let fake = state
            .drives
            .get_mut(&drive)
            .ok_or(io::ErrorKind::NotFound)?;
        fake.scans += 1;
        if fake.scan_fails {
            return Err(io::Error::other("scripted scan failure"));
        }
        let rows: Vec<(u64, u64, &str, bool, u64)> = fake
            .rows
            .iter()
            .map(|(r, p, n, d, s)| (*r, *p, n.as_str(), *d, *s))
            .collect();
        Ok(build_table(&format!("{drive}:"), &scan_of(&rows)))
    }

    fn journal_position(&self, drive: char) -> io::Result<Position> {
        let state = self.state.lock().unwrap();
        let fake = state.drives.get(&drive).ok_or(io::ErrorKind::NotFound)?;
        Ok(if fake.has_journal {
            Position::Active(JournalState {
                id: fake.journal_id,
                first_usn: fake.first_usn,
                next_usn: fake.next_usn,
            })
        } else {
            Position::NoJournal
        })
    }

    fn read_journal(&self, drive: char, from: Cursor) -> io::Result<JournalRead> {
        let delay = self.state.lock().unwrap().journal_delay;
        std::thread::sleep(delay);
        let state = self.state.lock().unwrap();
        let fake = state.drives.get(&drive).ok_or(io::ErrorKind::NotFound)?;
        if !fake.has_journal {
            return Ok(JournalRead::NoJournal);
        }
        if from.journal_id != fake.journal_id || from.usn < fake.first_usn {
            return Ok(JournalRead::Gap);
        }
        Ok(JournalRead::Batch {
            records: fake
                .records
                .iter()
                .filter(|record| record.usn >= from.usn)
                .cloned()
                .collect(),
            next: Cursor {
                journal_id: fake.journal_id,
                usn: fake.next_usn,
            },
            is_overflowed: false,
        })
    }

    fn stat(&self, path: &str) -> Stat {
        let state = self.state.lock().unwrap();
        let key = path.to_lowercase();
        if state.unreadable.contains(&key) {
            return Stat::Failed;
        }
        state.files.get(&key).copied().unwrap_or(Stat::NotFound)
    }
}

pub(crate) const NOW: u32 = 1_796_617_800;

/// Applies a batch and checks the touched rows against `disk`, as a refresh does.
pub(crate) fn apply_and_confirm(table: &mut Table, disk: &FakeDisk, records: &[UsnRecord]) {
    use crate::live::{apply::apply_batch, confirm};
    let applied = apply_batch(table, records);
    let answers = confirm::ask(disk, confirm::plan(table, &applied.touched));
    confirm::settle(table, &answers);
}

/// Paths of the matches for `text`, sorted.
pub(crate) fn find(table: &Table, text: &str) -> Vec<String> {
    use crate::query::{parse, search, Clock};
    let clock = Clock {
        now: NOW as i64,
        utc_offset: 0,
    };
    let found = search(&table.index, &parse(text, clock).unwrap(), 1000, NOW);
    let mut paths: Vec<String> = found
        .hits
        .iter()
        .map(|hit| table.index.path(hit.row as usize))
        .collect();
    paths.sort();
    paths
}
