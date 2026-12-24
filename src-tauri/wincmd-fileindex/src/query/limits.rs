// SPDX-License-Identifier: AGPL-3.0-or-later
//! Kind, type, size, date and folder limits, prepared once per query per volume.
use std::sync::atomic::{AtomicU8, Ordering};

use super::parse::{Kind, Query};
use crate::index::{VolumeIndex, MAX_PARENT_DEPTH, NO_EXTENSION};

/// What walking up from a folder to the root says about everything inside it.
const UNKNOWN: u8 = 0;
/// An ancestor is gone, or an excluded folder is on the way.
const BLOCKED: u8 = 1;
const OUTSIDE_SCOPE: u8 = 2;
const IN_SCOPE: u8 = 3;

pub struct Limits {
    kind: Kind,
    /// Indexed by extension id; `None` when any type is wanted.
    wanted_extension: Option<Vec<bool>>,
    /// `.ext` suffixes for wanted types the volume's table has no id for.
    unlisted_suffixes: Vec<Vec<u8>>,
    min_size: u64,
    max_size: u64,
    modified_from: u32,
    modified_before: u32,
    has_size_or_date: bool,
    scope: Option<usize>,
    excluded: Vec<usize>,
    /// Per folder row, filled in as rows are judged. `None` when the table has no dead
    /// rows and the query has no scope or exclusion, so a stored parent is always right.
    folder_status: Option<Vec<AtomicU8>>,
}

impl Limits {
    /// `None` when the query's folder is not on this volume, so nothing can match.
    pub fn new(index: &VolumeIndex, query: &Query) -> Option<Self> {
        let scope = match &query.scope {
            None => None,
            Some(path) => Some(index.find_folder(path)?),
        };
        let excluded: Vec<usize> = query
            .excluded_folders
            .iter()
            .filter_map(|path| index.find_folder(path))
            .collect();
        let mut wanted_extension = None;
        let mut unlisted_suffixes = Vec::new();
        if !query.extensions.is_empty() {
            let mut wanted = vec![false; index.extensions.len()];
            for extension in &query.extensions {
                match index.extension_id(extension) {
                    Some(id) if id != NO_EXTENSION => wanted[id as usize] = true,
                    _ => unlisted_suffixes.push(format!(".{extension}").into_bytes()),
                }
            }
            wanted_extension = Some(wanted);
        }
        let needs_walk = scope.is_some() || !excluded.is_empty() || index.dead_count() > 0;
        Some(Self {
            kind: query.kind,
            wanted_extension,
            unlisted_suffixes,
            min_size: query.min_size.unwrap_or(0),
            max_size: query.max_size.unwrap_or(u64::MAX),
            modified_from: query.modified_from.unwrap_or(0),
            modified_before: query.modified_before.unwrap_or(u32::MAX),
            has_size_or_date: query.min_size.is_some()
                || query.max_size.is_some()
                || query.modified_from.is_some()
                || query.modified_before.is_some(),
            scope,
            excluded,
            folder_status: needs_walk.then(|| {
                std::iter::repeat_with(|| AtomicU8::new(UNKNOWN))
                    .take(index.len())
                    .collect()
            }),
        })
    }

    pub fn allow(&self, index: &VolumeIndex, row: usize) -> bool {
        if index.is_dead(row) {
            return false;
        }
        let is_directory = index.is_directory(row);
        match self.kind {
            Kind::Files if is_directory => return false,
            Kind::Folders if !is_directory => return false,
            _ => {}
        }
        if let Some(wanted) = &self.wanted_extension {
            let id = index.extension[row];
            let is_wanted = wanted[id as usize]
                || (id == NO_EXTENSION
                    && !is_directory
                    && self
                        .unlisted_suffixes
                        .iter()
                        .any(|s| index.lower_name(row).ends_with(s)));
            if !is_wanted {
                return false;
            }
        }
        if self.has_size_or_date {
            // A folder has no size of its own, so a size limit means files.
            let size = index.size[row];
            let modified = index.modified[row];
            if (is_directory && (self.min_size > 0 || self.max_size < u64::MAX))
                || size < self.min_size
                || size > self.max_size
                || modified < self.modified_from
                || modified >= self.modified_before
            {
                return false;
            }
        }
        self.is_placed(index, row)
    }

    /// The row is reachable from the root, inside the scope, and not excluded.
    fn is_placed(&self, index: &VolumeIndex, row: usize) -> bool {
        let Some(status) = &self.folder_status else {
            return true;
        };
        if self.excluded.contains(&row) {
            return false;
        }
        match index.live_parent(row) {
            Some(parent) => self.status_of(index, status, parent) == IN_SCOPE,
            None => false,
        }
    }

    /// Status of a live folder, worked out from its nearest folder with a known status.
    /// Two threads may compute the same folder; both reach the same answer.
    fn status_of(&self, index: &VolumeIndex, status: &[AtomicU8], folder: usize) -> u8 {
        let mut chain = [0u32; MAX_PARENT_DEPTH];
        let mut length = 0;
        let mut at = folder;
        let mut known = loop {
            let stored = status[at].load(Ordering::Relaxed);
            if stored != UNKNOWN {
                break stored;
            }
            if at == 0 {
                break self.step(
                    if self.scope.is_none() {
                        IN_SCOPE
                    } else {
                        OUTSIDE_SCOPE
                    },
                    0,
                );
            }
            if length == chain.len() {
                break BLOCKED;
            }
            chain[length] = at as u32;
            length += 1;
            match index.live_parent(at) {
                Some(parent) => at = parent,
                None => break BLOCKED,
            }
        };
        if at == 0 && status[0].load(Ordering::Relaxed) == UNKNOWN {
            status[0].store(known, Ordering::Relaxed);
        }
        for row in chain[..length].iter().rev() {
            known = self.step(known, *row as usize);
            status[*row as usize].store(known, Ordering::Relaxed);
        }
        known
    }

    fn step(&self, parent_status: u8, row: usize) -> u8 {
        if parent_status == BLOCKED || self.excluded.contains(&row) {
            BLOCKED
        } else if self.scope == Some(row) {
            IN_SCOPE
        } else {
            parent_status
        }
    }
}
