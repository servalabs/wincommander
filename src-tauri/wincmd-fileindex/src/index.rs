// SPDX-License-Identifier: AGPL-3.0-or-later
//! The in-memory name table for one volume: one row per file name, columns side by side.

pub const FLAG_DIRECTORY: u8 = 1;
pub const FLAG_HIDDEN: u8 = 2;
pub const FLAG_SYSTEM: u8 = 4;
pub const FLAG_REPARSE: u8 = 8;
/// Extension id for "no extension" and for extensions beyond the table's capacity.
pub const NO_EXTENSION: u16 = 0;

/// Rows are ordered folders first (each after its parent), then files grouped by folder.
/// Row 0 is the volume root.
#[derive(Debug, Default)]
pub struct VolumeIndex {
    pub(crate) folder_count: u32,
    /// Lower-cased names back to back; the search scans this.
    pub(crate) lower: Vec<u8>,
    pub(crate) lower_end: Vec<u32>,
    /// Names as written on disk, for display and for opening the file.
    pub(crate) display: Vec<u8>,
    pub(crate) display_end: Vec<u32>,
    pub(crate) parent: Vec<u32>,
    pub(crate) size: Vec<u64>,
    /// Seconds since 1970, UTC.
    pub(crate) modified: Vec<u32>,
    pub(crate) flags: Vec<u8>,
    pub(crate) extension: Vec<u16>,
    pub(crate) prior: Vec<i8>,
    pub(crate) extensions: Vec<Box<str>>,
}

impl VolumeIndex {
    pub fn len(&self) -> usize {
        self.parent.len()
    }

    pub fn is_empty(&self) -> bool {
        self.parent.is_empty()
    }

    pub fn folder_count(&self) -> usize {
        self.folder_count as usize
    }

    pub(crate) fn lower_range(&self, row: usize) -> (usize, usize) {
        let start = if row == 0 {
            0
        } else {
            self.lower_end[row - 1] as usize
        };
        (start, self.lower_end[row] as usize)
    }

    pub(crate) fn lower_name(&self, row: usize) -> &[u8] {
        let (start, end) = self.lower_range(row);
        &self.lower[start..end]
    }

    pub fn name(&self, row: usize) -> &str {
        let start = if row == 0 {
            0
        } else {
            self.display_end[row - 1] as usize
        };
        // Built only from `String` pieces, so the slice is valid UTF-8.
        std::str::from_utf8(&self.display[start..self.display_end[row] as usize]).unwrap_or("")
    }

    pub fn is_directory(&self, row: usize) -> bool {
        self.flags[row] & FLAG_DIRECTORY != 0
    }

    pub fn size(&self, row: usize) -> u64 {
        self.size[row]
    }

    pub fn modified(&self, row: usize) -> u32 {
        self.modified[row]
    }

    pub fn path(&self, row: usize) -> String {
        let mut chain = vec![row];
        let mut at = row;
        while at != 0 {
            at = self.parent[at] as usize;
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
        path
    }

    /// Row of the folder at `path` ("C:\Users\x"), compared without regard to case.
    pub fn find_folder(&self, path: &str) -> Option<usize> {
        let mut parts = path.split(['\\', '/']).filter(|part| !part.is_empty());
        if !parts.next()?.eq_ignore_ascii_case(self.name(0)) {
            return None;
        }
        let mut at = 0usize;
        for part in parts {
            let wanted = part.to_lowercase();
            at = (1..self.folder_count as usize).find(|&row| {
                self.parent[row] as usize == at && self.lower_name(row) == wanted.as_bytes()
            })?;
        }
        Some(at)
    }

    pub fn extension_id(&self, lower_extension: &str) -> Option<u16> {
        self.extensions
            .iter()
            .position(|known| &**known == lower_extension)
            .map(|id| id as u16)
    }

    /// Bytes held in memory by the table.
    pub fn memory_bytes(&self) -> usize {
        let rows = self.len();
        self.lower.len()
            + self.display.len()
            + rows * (4 + 4 + 4 + 8 + 4 + 1 + 2 + 1)
            + self.extensions.iter().map(|e| e.len() + 16).sum::<usize>()
    }
}

/// Last dot-suffix of a lower-cased name, the way Explorer shows a file type.
pub(crate) fn extension_of(lower_name: &str) -> Option<&str> {
    let (stem, extension) = lower_name.rsplit_once('.')?;
    (!stem.is_empty() && !extension.is_empty() && extension.len() <= 16).then_some(extension)
}

/// FILETIME counts 100 ns ticks from 1601; anything outside 1970..2106 is clamped.
pub(crate) fn filetime_to_unix(filetime: u64) -> u32 {
    const TICKS_PER_SECOND: u64 = 10_000_000;
    const SECONDS_1601_TO_1970: u64 = 11_644_473_600;
    (filetime / TICKS_PER_SECOND)
        .saturating_sub(SECONDS_1601_TO_1970)
        .min(u32::MAX as u64) as u32
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extension_is_the_last_suffix_and_dotfiles_have_none() {
        assert_eq!(extension_of("archive.tar.gz"), Some("gz"));
        assert_eq!(extension_of(".gitignore"), None);
        assert_eq!(extension_of("makefile"), None);
        assert_eq!(extension_of("trailing."), None);
    }

    #[test]
    fn filetime_converts_and_clamps() {
        assert_eq!(filetime_to_unix(0), 0);
        assert_eq!(filetime_to_unix(116_444_736_000_000_000), 0);
        assert_eq!(
            filetime_to_unix(116_444_736_000_000_000 + 10_000_000 * 86_400),
            86_400
        );
        assert_eq!(filetime_to_unix(u64::MAX), u32::MAX);
    }
}
