// SPDX-License-Identifier: AGPL-3.0-or-later
//! Changing a table after the build: removing names, adding names, following renamed folders.
use super::{extension_of, flags_for, lowercase_into, VolumeIndex, FLAG_DEAD, NO_EXTENSION};

/// A name found after the build.
pub(crate) struct NewRow {
    pub is_directory: bool,
    pub attributes: u32,
    pub size: u64,
    pub modified: u32,
}

impl VolumeIndex {
    pub(crate) fn kill(&mut self, row: usize) {
        if row != 0 && !self.is_dead(row) {
            self.flags[row] |= FLAG_DEAD;
            self.dead_rows += 1;
        }
    }

    /// `old` was renamed or moved and `new` is the same folder now; its children follow it.
    pub(crate) fn forward_folder(&mut self, old: u32, new: u32) {
        if old == new {
            return;
        }
        self.forward.insert(old, new);
        let mut sources = vec![old];
        sources.extend(
            self.forward_sources
                .get(&old)
                .into_iter()
                .flatten()
                .copied(),
        );
        self.forward_sources.entry(new).or_default().extend(sources);
    }

    /// Adds a row at the end of every column; the name goes at the end of both arenas so
    /// the scan covers it. `None` when a column is full and the table must be rebuilt.
    pub(crate) fn append(&mut self, name: &str, parent: u32, new: NewRow) -> Option<u32> {
        let row = u32::try_from(self.parent.len())
            .ok()
            .filter(|row| *row < u32::MAX)?;
        let mut lower = String::new();
        lowercase_into(name, &mut lower);
        let lower_end = u32::try_from(self.lower.len() + lower.len()).ok()?;
        let display_end = u32::try_from(self.display.len() + name.len()).ok()?;
        let extension = if new.is_directory {
            NO_EXTENSION
        } else {
            self.extension_id_or_new(&lower)
        };
        self.lower.extend_from_slice(lower.as_bytes());
        self.lower_end.push(lower_end);
        self.display.extend_from_slice(name.as_bytes());
        self.display_end.push(display_end);
        // Rank is not recomputed for live additions; the parent's standing is close enough
        // until the next rebuild.
        self.prior.push(self.prior[parent as usize]);
        self.parent.push(parent);
        self.size.push(if new.is_directory { 0 } else { new.size });
        self.modified.push(new.modified);
        self.flags.push(flags_for(new.attributes, new.is_directory));
        self.extension.push(extension);
        self.appended_children.entry(parent).or_default().push(row);
        Some(row)
    }

    fn extension_id_or_new(&mut self, lower_name: &str) -> u16 {
        let Some(extension) = extension_of(lower_name) else {
            return NO_EXTENSION;
        };
        if let Some(id) = self.extension_id(extension) {
            return id;
        }
        if self.extensions.len() >= u16::MAX as usize {
            return NO_EXTENSION;
        }
        self.extensions.push(extension.into());
        (self.extensions.len() - 1) as u16
    }

    /// Takes what the disk says now for a row the journal pointed at.
    pub(crate) fn refresh_row(&mut self, row: usize, size: u64, modified: u32, attributes: u32) {
        let is_directory = self.is_directory(row);
        self.flags[row] = flags_for(attributes, is_directory) | (self.flags[row] & FLAG_DEAD);
        self.size[row] = if is_directory { 0 } else { size };
        self.modified[row] = modified;
    }
}
