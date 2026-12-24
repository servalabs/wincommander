// SPDX-License-Identifier: AGPL-3.0-or-later
//! Walking a table's folders: parents, children, paths, lookups by name.
use super::{lowercase_into, VolumeIndex, MAX_PARENT_DEPTH};

impl VolumeIndex {
    /// The live folder holding `row`: its stored parent, or the folder that replaced a
    /// renamed or moved parent. `None` when an ancestor was deleted.
    pub(crate) fn live_parent(&self, row: usize) -> Option<usize> {
        let mut parent = self.parent[row] as usize;
        let mut hops = 0;
        while self.is_dead(parent) {
            parent = *self.forward.get(&(parent as u32))? as usize;
            hops += 1;
            if hops > MAX_PARENT_DEPTH {
                return None;
            }
        }
        Some(parent)
    }

    /// Full path, or `None` when an ancestor is gone or the chain is implausibly deep.
    pub(crate) fn path_checked(&self, row: usize) -> Option<String> {
        let mut chain = vec![row];
        let mut at = row;
        while at != 0 {
            if chain.len() > MAX_PARENT_DEPTH {
                return None;
            }
            at = self.live_parent(at)?;
            chain.push(at);
        }
        let mut path = String::new();
        for (index, row) in chain.iter().rev().enumerate() {
            if index > 0 {
                path.push('\\');
            }
            path.push_str(self.name(*row));
        }
        if row == 0 {
            path.push('\\');
        }
        Some(path)
    }

    pub fn path(&self, row: usize) -> String {
        self.path_checked(row)
            .unwrap_or_else(|| self.name(row).to_owned())
    }

    /// Rows whose stored parent is `parent`: two sorted blocks from the build, then appended rows.
    fn raw_children(&self, parent: u32) -> impl Iterator<Item = usize> + '_ {
        let block = |from: usize, to: usize| {
            let to = to.min(self.parent.len());
            let from = from.min(to);
            let rows = &self.parent[from..to];
            from + rows.partition_point(|p| *p < parent)
                ..from + rows.partition_point(|p| *p <= parent)
        };
        let folders = block(1, self.folder_count as usize);
        let files = block(self.folder_count as usize, self.base_len as usize);
        let appended = self
            .appended_children
            .get(&parent)
            .into_iter()
            .flatten()
            .map(|row| *row as usize);
        folders.chain(files).chain(appended)
    }

    /// Live rows inside the live folder `folder`, including those still stored under a
    /// row that was renamed or moved into it.
    pub(crate) fn children(&self, folder: usize) -> impl Iterator<Item = usize> + '_ {
        let sources: &[u32] = self
            .forward_sources
            .get(&(folder as u32))
            .map_or(&[], Vec::as_slice);
        std::iter::once(folder as u32)
            .chain(sources.iter().copied())
            .flat_map(move |parent| self.raw_children(parent))
            .filter(move |&row| !self.is_dead(row) && self.live_parent(row) == Some(folder))
    }

    pub(crate) fn find_child(&self, folder: usize, lower_name: &[u8]) -> Option<usize> {
        self.children(folder)
            .find(|&row| self.lower_name(row) == lower_name)
    }

    /// Row of the folder at `path` ("C:\Users\x"), compared without regard to case.
    pub fn find_folder(&self, path: &str) -> Option<usize> {
        let mut parts = path.split(['\\', '/']).filter(|part| !part.is_empty());
        if !parts.next()?.eq_ignore_ascii_case(self.name(0)) {
            return None;
        }
        let mut at = 0usize;
        for part in parts {
            let mut wanted = String::new();
            lowercase_into(part, &mut wanted);
            at = self
                .children(at)
                .find(|&row| self.is_directory(row) && self.lower_name(row) == wanted.as_bytes())?;
        }
        Some(at)
    }
}
