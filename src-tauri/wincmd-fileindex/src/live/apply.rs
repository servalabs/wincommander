// SPDX-License-Identifier: AGPL-3.0-or-later
//! Turn change-journal records into edits of the name table.
use std::collections::{HashMap, HashSet};

use crate::build::Built;
use crate::index::{lowercase_into, NewRow, VolumeIndex, ATTRIBUTE_DIRECTORY};
use crate::ntfs::journal::{
    UsnRecord, REASON_FILE_DELETE, REASON_RENAME_NEW_NAME, REASON_RENAME_OLD_NAME,
};

/// A volume's name table plus the map that finds a folder's row from the journal's
/// record numbers. Folders only: a file is found by its parent and name.
pub(crate) struct Table {
    pub index: VolumeIndex,
    pub folder_rows: HashMap<u32, u32>,
}

impl From<Built> for Table {
    fn from(built: Built) -> Self {
        Self {
            index: built.index,
            folder_rows: built.folder_rows,
        }
    }
}

#[derive(Debug, Default)]
pub(crate) struct Applied {
    /// Rows the journal mentioned or created; each is checked against the disk afterwards.
    pub touched: Vec<u32>,
    /// A column filled up: the table cannot take more rows.
    pub needs_rebuild: bool,
}

/// Different names mentioned by a batch, however many records each produced.
pub(crate) fn changed_names(records: &[UsnRecord]) -> usize {
    records
        .iter()
        .map(|record| (record.parent, record.name.to_lowercase()))
        .collect::<HashSet<_>>()
        .len()
}

impl Table {
    fn live_folder(&self, record: u64) -> Option<usize> {
        let row = *self.folder_rows.get(&u32::try_from(record).ok()?)? as usize;
        (!self.index.is_dead(row)).then_some(row)
    }

    /// Adds a name the table did not have. A folder that already had a row under another
    /// name or place was renamed or moved: the old row dies and its children follow.
    fn insert(&mut self, record: &UsnRecord, parent_row: usize, is_directory: bool) -> Option<u32> {
        let row = self.index.append(
            &record.name,
            parent_row as u32,
            NewRow {
                is_directory,
                attributes: record.attributes,
                size: 0,
                modified: 0,
            },
        )?;
        if is_directory {
            if let Ok(key) = u32::try_from(record.file) {
                if let Some(old) = self.folder_rows.insert(key, row) {
                    self.index.kill(old as usize);
                    if record.reason & REASON_RENAME_NEW_NAME != 0 {
                        self.index.forward_folder(old, row);
                    }
                }
            }
        }
        Some(row)
    }
}

/// A folder looked up this many times in one batch gets a name map: a build output folder
/// that gains thousands of files would otherwise cost a scan of its listing per record.
const LOOKUPS_BEFORE_MAP: u32 = 8;

#[derive(Default)]
struct NameLookup {
    counts: HashMap<usize, u32>,
    maps: HashMap<usize, HashMap<Vec<u8>, Vec<u32>>>,
}

impl NameLookup {
    fn find(&mut self, index: &VolumeIndex, folder: usize, lower_name: &[u8]) -> Option<usize> {
        if !self.maps.contains_key(&folder) {
            let count = self.counts.entry(folder).or_default();
            *count += 1;
            if *count <= LOOKUPS_BEFORE_MAP {
                return index.find_child(folder, lower_name);
            }
            let mut map: HashMap<Vec<u8>, Vec<u32>> = HashMap::new();
            for row in index.children(folder) {
                map.entry(index.lower_name(row).to_vec())
                    .or_default()
                    .push(row as u32);
            }
            self.maps.insert(folder, map);
        }
        let rows = self.maps.get(&folder)?.get(lower_name)?;
        rows.iter()
            .map(|row| *row as usize)
            .find(|&row| !index.is_dead(row))
    }

    fn added(&mut self, folder: usize, lower_name: &[u8], row: u32) {
        if let Some(map) = self.maps.get_mut(&folder) {
            map.entry(lower_name.to_vec()).or_default().push(row);
        }
    }
}

/// Applies records in journal order. Replaying records the table already reflects is
/// harmless: the disk check afterwards makes the result match the disk.
pub(crate) fn apply_batch(table: &mut Table, records: &[UsnRecord]) -> Applied {
    let mut applied = Applied::default();
    let mut lower = String::new();
    let mut lookup = NameLookup::default();
    for record in records {
        let Some(parent_row) = table.live_folder(record.parent) else {
            continue;
        };
        lowercase_into(&record.name, &mut lower);
        let existing = lookup.find(&table.index, parent_row, lower.as_bytes());
        // Several names of one file are separate rows, so removing one leaves the others.
        if record.reason & (REASON_FILE_DELETE | REASON_RENAME_OLD_NAME) != 0 {
            if let Some(row) = existing {
                table.index.kill(row);
            }
            continue;
        }
        let row = match existing {
            Some(row) => row as u32,
            None => {
                let is_directory = record.attributes & ATTRIBUTE_DIRECTORY != 0;
                match table.insert(record, parent_row, is_directory) {
                    Some(row) => {
                        lookup.added(parent_row, lower.as_bytes(), row);
                        row
                    }
                    None => {
                        applied.needs_rebuild = true;
                        continue;
                    }
                }
            }
        };
        applied.touched.push(row);
    }
    applied.touched.sort_unstable();
    applied.touched.dedup();
    applied
}

#[cfg(test)]
#[path = "apply_tests.rs"]
pub(crate) mod tests;
