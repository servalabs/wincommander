// SPDX-License-Identifier: AGPL-3.0-or-later
//! One volume's name table kept current from its change journal.
use std::io;
use std::sync::{Arc, Mutex, RwLock, RwLockReadGuard, RwLockWriteGuard, TryLockError};

use crate::disk::Disk;
use crate::ntfs::journal::{Cursor, JournalRead, Position, UsnRecord};

pub(crate) mod apply;
pub(crate) mod confirm;

use apply::{apply_batch, changed_names, Table};

/// Read this far before the position taken ahead of the scan, so changes made while the
/// scan ran are not missed. Replaying what the scan already saw is harmless.
const REPLAY_BYTES: i64 = 2 * 1024 * 1024;
const MAX_CHANGED_NAMES: usize = 50_000;
/// A volume with no journal is rebuilt at most this often, and only while searched.
pub(crate) const NO_JOURNAL_RESCAN_MS: u64 = 5 * 60 * 1000;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Refreshed {
    Unchanged,
    Updated,
    Rescanned,
    /// A rescan was due but the volume could not be read; the old table is kept.
    Failed,
    /// Another refresh is running.
    Busy,
    /// The drive is no longer one the caller allows; drop this volume.
    NotEligible,
}

struct Sync {
    /// `None` when the volume has no usable journal.
    cursor: Option<Cursor>,
    last_rescan_ms: u64,
}

pub(crate) struct LiveVolume {
    drive: char,
    disk: Arc<dyn Disk>,
    table: RwLock<Table>,
    /// Held for the whole of a refresh, so only one runs and only it edits the table.
    sync: Mutex<Sync>,
}

impl LiveVolume {
    pub(crate) fn open(disk: Arc<dyn Disk>, drive: char, now_ms: u64) -> io::Result<Self> {
        let (table, cursor) = build(&*disk, drive)?;
        Ok(Self {
            drive,
            disk,
            table: RwLock::new(table),
            sync: Mutex::new(Sync {
                cursor,
                last_rescan_ms: now_ms,
            }),
        })
    }

    pub(crate) fn drive(&self) -> char {
        self.drive
    }

    pub(crate) fn read(&self) -> RwLockReadGuard<'_, Table> {
        self.table.read().unwrap_or_else(|e| e.into_inner())
    }

    /// True while no reader holds the table: a writer could start now.
    #[cfg(test)]
    pub(crate) fn can_be_written_now(&self) -> bool {
        self.table.try_write().is_ok()
    }

    fn write(&self) -> RwLockWriteGuard<'_, Table> {
        self.table.write().unwrap_or_else(|e| e.into_inner())
    }

    /// `is_eligible` is asked before any work and again before a rebuilt table replaces
    /// the old one, because a rebuild can take seconds.
    pub(crate) fn refresh(&self, now_ms: u64, is_eligible: &dyn Fn() -> bool) -> Refreshed {
        let mut sync = match self.sync.try_lock() {
            Ok(sync) => sync,
            Err(TryLockError::WouldBlock) => return Refreshed::Busy,
            Err(TryLockError::Poisoned(poisoned)) => poisoned.into_inner(),
        };
        if !is_eligible() {
            return Refreshed::NotEligible;
        }
        let Some(cursor) = sync.cursor else {
            if now_ms.saturating_sub(sync.last_rescan_ms) < NO_JOURNAL_RESCAN_MS {
                return Refreshed::Unchanged;
            }
            return self.rescan(&mut sync, now_ms, is_eligible);
        };
        match self.disk.read_journal(self.drive, cursor) {
            Ok(JournalRead::Batch {
                records,
                next,
                is_overflowed,
            }) => {
                if is_overflowed || changed_names(&records) > MAX_CHANGED_NAMES {
                    return self.rescan(&mut sync, now_ms, is_eligible);
                }
                sync.cursor = Some(next);
                if records.is_empty() {
                    return Refreshed::Unchanged;
                }
                if self.apply_and_confirm(&records) || self.has_too_many_dead_rows() {
                    return self.rescan(&mut sync, now_ms, is_eligible);
                }
                Refreshed::Updated
            }
            Ok(JournalRead::Gap) => self.rescan(&mut sync, now_ms, is_eligible),
            // A failing journal is treated like a missing one: rebuild now and then.
            Ok(JournalRead::NoJournal) | Err(_) => {
                sync.cursor = None;
                Refreshed::Unchanged
            }
        }
    }

    /// True when the table ran out of room and must be rebuilt.
    fn apply_and_confirm(&self, records: &[UsnRecord]) -> bool {
        let (plan, needs_rebuild) = {
            let mut table = self.write();
            let applied = apply_batch(&mut table, records);
            (
                confirm::plan(&table, &applied.touched),
                applied.needs_rebuild,
            )
        };
        // The disk is asked outside the lock so searches are not held up by file system calls.
        let answers = confirm::ask(&*self.disk, plan);
        confirm::settle(&mut self.write(), &answers);
        needs_rebuild
    }

    fn has_too_many_dead_rows(&self) -> bool {
        let table = self.read();
        table.index.dead_count() * 4 > table.index.len()
    }

    /// Builds a new table beside the old one and swaps it in; searches use the old one meanwhile.
    fn rescan(&self, sync: &mut Sync, now_ms: u64, is_eligible: &dyn Fn() -> bool) -> Refreshed {
        sync.last_rescan_ms = now_ms;
        let Ok((table, cursor)) = build(&*self.disk, self.drive) else {
            // Without this a stale cursor would retry the failing rebuild on every refresh.
            sync.cursor = None;
            return Refreshed::Failed;
        };
        if !is_eligible() {
            return Refreshed::NotEligible;
        }
        *self.write() = table;
        sync.cursor = cursor;
        Refreshed::Rescanned
    }
}

/// Journal position first, then the scan, then a replay from before that position.
fn build(disk: &dyn Disk, drive: char) -> io::Result<(Table, Option<Cursor>)> {
    let position = disk.journal_position(drive).unwrap_or(Position::NoJournal);
    let mut table: Table = disk.scan(drive)?.into();
    let Position::Active(state) = position else {
        return Ok((table, None));
    };
    let resume = Cursor {
        journal_id: state.id,
        usn: state.next_usn,
    };
    let start = Cursor {
        usn: (state.next_usn - REPLAY_BYTES).max(state.first_usn),
        ..resume
    };
    let cursor = match disk.read_journal(drive, start) {
        Ok(JournalRead::Batch {
            records,
            next,
            is_overflowed: false,
        }) => {
            let applied = apply_batch(&mut table, &records);
            let answers = confirm::ask(disk, confirm::plan(&table, &applied.touched));
            confirm::settle(&mut table, &answers);
            next
        }
        // The replay could not be read; carry on from where the scan began.
        _ => resume,
    };
    Ok((table, Some(cursor)))
}

#[cfg(test)]
#[path = "live_tests.rs"]
mod tests;
