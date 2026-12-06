// SPDX-License-Identifier: AGPL-3.0-or-later
//! Turn the raw records of one volume scan into the ordered name table.
use std::collections::HashMap;

use crate::index::{
    extension_of, filetime_to_unix, VolumeIndex, FLAG_DIRECTORY, FLAG_HIDDEN, FLAG_REPARSE,
    FLAG_SYSTEM, NO_EXTENSION,
};
use crate::ntfs::Scan;
use crate::prior::{FolderRank, HIDDEN_FILE_PENALTY};

/// NTFS keeps its own bookkeeping files in the first records; record 5 is the root folder.
const ROOT_RECORD: usize = 5;
const FIRST_ORDINARY_RECORD: usize = 24;
const UNPLACED: u32 = u32::MAX;
const ATTRIBUTE_HIDDEN: u32 = 0x2;
const ATTRIBUTE_SYSTEM: u32 = 0x4;
const ATTRIBUTE_REPARSE_POINT: u32 = 0x400;

#[derive(Clone, Copy, Default)]
struct Meta {
    modified: u64,
    size: Option<u64>,
    attributes: u32,
    is_present: bool,
    is_directory: bool,
}

#[derive(Clone, Copy)]
struct NameRef {
    record: u32,
    parent: u32,
    batch: u32,
    start: u32,
    len: u32,
}

/// `label` is the volume's display root, e.g. `C:`.
pub fn build(label: &str, scan: &Scan) -> VolumeIndex {
    let slots = (scan.record_slots as usize).min(UNPLACED as usize - 1);
    let metas = collect_metas(scan, slots);
    let (mut folders, files) = collect_names(scan, &metas);

    // Breadth-first from the root puts every folder after its parent, so one
    // forward pass can hand rank down the tree. Folders that never connect to
    // the root (NTFS internals, half-deleted trees) are left out with their files.
    folders.sort_by_key(|name| (name.parent, name.record));
    let mut row_of_record = vec![UNPLACED; slots.max(ROOT_RECORD + 1)];
    row_of_record[ROOT_RECORD] = 0;
    let mut queue = vec![ROOT_RECORD as u32];
    let mut placed_folders: Vec<(NameRef, u32)> = Vec::with_capacity(folders.len());
    let mut at = 0;
    while at < queue.len() {
        let record = queue[at];
        let first = folders.partition_point(|name| name.parent < record);
        for name in folders[first..]
            .iter()
            .take_while(|name| name.parent == record)
        {
            let slot = &mut row_of_record[name.record as usize];
            if *slot == UNPLACED {
                *slot = queue.len() as u32;
                queue.push(name.record);
                placed_folders.push((*name, at as u32));
            }
        }
        at += 1;
    }

    let mut placed_files: Vec<(NameRef, u32)> = files
        .iter()
        .filter_map(|name| {
            let row = row_of_record[name.parent as usize];
            (row != UNPLACED).then_some((*name, row))
        })
        .collect();
    placed_files.sort_by_key(|(_, parent_row)| *parent_row);

    let mut writer = Writer::new(placed_folders.len() + placed_files.len() + 1);
    let mut ranks = Vec::with_capacity(placed_folders.len() + 1);
    ranks.push(FolderRank::volume_root());
    writer.push(
        label,
        0,
        Meta {
            is_directory: true,
            ..Meta::default()
        },
        0,
    );
    for (name, parent_row) in &placed_folders {
        let meta = metas[name.record as usize];
        let text = scan.batches[name.batch as usize].text
            [name.start as usize..(name.start + name.len) as usize]
            .to_owned();
        let rank = ranks[*parent_row as usize].child(&text.to_lowercase(), is_hidden(meta));
        ranks.push(rank);
        writer.push(&text, *parent_row, meta, rank.prior);
    }
    for (name, parent_row) in &placed_files {
        let meta = metas[name.record as usize];
        let text = &scan.batches[name.batch as usize].text
            [name.start as usize..(name.start + name.len) as usize];
        let mut prior = ranks[*parent_row as usize].prior;
        if is_hidden(meta) {
            prior = prior.saturating_sub(HIDDEN_FILE_PENALTY);
        }
        writer.push(text, *parent_row, meta, prior);
    }
    writer.finish(placed_folders.len() as u32 + 1)
}

fn is_hidden(meta: Meta) -> bool {
    meta.attributes & (ATTRIBUTE_HIDDEN | ATTRIBUTE_SYSTEM) != 0
}

fn collect_metas(scan: &Scan, slots: usize) -> Vec<Meta> {
    let mut metas = vec![Meta::default(); slots];
    for meta in scan.batches.iter().flat_map(|batch| &batch.metas) {
        if let Some(slot) = metas.get_mut(meta.record as usize) {
            *slot = Meta {
                modified: meta.modified,
                size: meta.size,
                attributes: meta.attributes,
                is_present: true,
                is_directory: meta.is_directory,
            };
        }
    }
    for (base, size) in scan.batches.iter().flat_map(|batch| &batch.extension_sizes) {
        if let Some(slot) = metas.get_mut(*base as usize) {
            slot.size.get_or_insert(*size);
        }
    }
    metas
}

fn collect_names(scan: &Scan, metas: &[Meta]) -> (Vec<NameRef>, Vec<NameRef>) {
    let (mut folders, mut files) = (Vec::new(), Vec::new());
    for (batch_index, batch) in scan.batches.iter().enumerate() {
        for name in &batch.names {
            let (record, parent) = (name.record as usize, name.parent as usize);
            if record < FIRST_ORDINARY_RECORD || parent >= metas.len() {
                continue;
            }
            let Some(meta) = metas.get(record).filter(|meta| meta.is_present) else {
                continue;
            };
            let reference = NameRef {
                record: record as u32,
                parent: parent as u32,
                batch: batch_index as u32,
                start: name.text_start,
                len: name.text_len,
            };
            if meta.is_directory {
                folders.push(reference)
            } else {
                files.push(reference)
            }
        }
    }
    (folders, files)
}

struct Writer {
    index: VolumeIndex,
    extension_ids: HashMap<Box<str>, u16>,
    lower_scratch: String,
}

impl Writer {
    fn new(rows: usize) -> Self {
        let mut index = VolumeIndex::default();
        index.extensions.push("".into());
        for column in [
            &mut index.lower_end,
            &mut index.display_end,
            &mut index.parent,
            &mut index.modified,
        ] {
            column.reserve_exact(rows);
        }
        index.size.reserve_exact(rows);
        index.flags.reserve_exact(rows);
        index.extension.reserve_exact(rows);
        index.prior.reserve_exact(rows);
        Self {
            index,
            extension_ids: HashMap::new(),
            lower_scratch: String::new(),
        }
    }

    fn push(&mut self, name: &str, parent_row: u32, meta: Meta, prior: i8) {
        self.lower_scratch.clear();
        if name.is_ascii() {
            self.lower_scratch.push_str(name);
            self.lower_scratch.make_ascii_lowercase();
        } else {
            self.lower_scratch
                .extend(name.chars().flat_map(char::to_lowercase));
        }
        let extension = if meta.is_directory {
            None
        } else {
            extension_of(&self.lower_scratch)
        };
        let extension_id = match extension {
            None => NO_EXTENSION,
            Some(extension) => match self.extension_ids.get(extension) {
                Some(id) => *id,
                None if self.index.extensions.len() < u16::MAX as usize => {
                    let id = self.index.extensions.len() as u16;
                    self.index.extensions.push(extension.into());
                    self.extension_ids.insert(extension.into(), id);
                    id
                }
                None => NO_EXTENSION,
            },
        };
        let mut flags = 0;
        for (attribute, flag) in [
            (ATTRIBUTE_HIDDEN, FLAG_HIDDEN),
            (ATTRIBUTE_SYSTEM, FLAG_SYSTEM),
            (ATTRIBUTE_REPARSE_POINT, FLAG_REPARSE),
        ] {
            if meta.attributes & attribute != 0 {
                flags |= flag;
            }
        }
        if meta.is_directory {
            flags |= FLAG_DIRECTORY;
        }
        let index = &mut self.index;
        index.lower.extend_from_slice(self.lower_scratch.as_bytes());
        index.lower_end.push(index.lower.len() as u32);
        index.display.extend_from_slice(name.as_bytes());
        index.display_end.push(index.display.len() as u32);
        index.parent.push(parent_row);
        index.size.push(if meta.is_directory {
            0
        } else {
            meta.size.unwrap_or(0)
        });
        index.modified.push(filetime_to_unix(meta.modified));
        index.flags.push(flags);
        index.extension.push(extension_id);
        index.prior.push(prior);
    }

    fn finish(mut self, folder_count: u32) -> VolumeIndex {
        self.index.folder_count = folder_count;
        self.index.lower.shrink_to_fit();
        self.index.display.shrink_to_fit();
        self.index
    }
}

#[cfg(test)]
#[path = "build_tests.rs"]
pub(crate) mod tests;
