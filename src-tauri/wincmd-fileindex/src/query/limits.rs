// SPDX-License-Identifier: AGPL-3.0-or-later
//! Kind, type, size, date and folder limits, prepared once per query per volume.
use super::parse::{Kind, Query};
use crate::index::{VolumeIndex, NO_EXTENSION};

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
    /// Indexed by folder row; `None` when the whole volume is wanted.
    folder_in_scope: Option<Vec<bool>>,
    has_size_or_date: bool,
}

impl Limits {
    /// `None` when the query's folder is not on this volume, so nothing can match.
    pub fn new(index: &VolumeIndex, query: &Query) -> Option<Self> {
        let folder_in_scope = match &query.scope {
            None => None,
            Some(path) => {
                let scope = index.find_folder(path)?;
                let mut inside = vec![false; index.folder_count()];
                inside[scope] = true;
                // Folders are stored after their parents, so one pass reaches the whole subtree.
                for row in scope + 1..inside.len() {
                    inside[row] = inside[index.parent[row] as usize];
                }
                Some(inside)
            }
        };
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
        Some(Self {
            kind: query.kind,
            wanted_extension,
            unlisted_suffixes,
            min_size: query.min_size.unwrap_or(0),
            max_size: query.max_size.unwrap_or(u64::MAX),
            modified_from: query.modified_from.unwrap_or(0),
            modified_before: query.modified_before.unwrap_or(u32::MAX),
            folder_in_scope,
            has_size_or_date: query.min_size.is_some()
                || query.max_size.is_some()
                || query.modified_from.is_some()
                || query.modified_before.is_some(),
        })
    }

    pub fn allow(&self, index: &VolumeIndex, row: usize) -> bool {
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
        match &self.folder_in_scope {
            Some(inside) => inside[index.parent[row] as usize],
            None => true,
        }
    }
}
