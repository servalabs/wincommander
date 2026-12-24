// SPDX-License-Identifier: AGPL-3.0-or-later
//! Index file lifecycle: merge policy, garbage collection, orphan sweep, disk size.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;

use tantivy::merge_policy::LogMergePolicy;
use tantivy::index::SegmentComponent;
use tantivy::IndexWriter;

use crate::error::Result;
use crate::index::ContentIndex;

// A segment with more than a fifth of its documents deleted is rewritten;
// the stock policy never merges for deletes alone (ratio 1.0).
const DELETED_DOCS_RATIO_BEFORE_MERGE: f32 = 0.2;
// One tiny segment per watcher batch otherwise piles up until eight exist.
const MIN_SEGMENTS_IN_MERGE: usize = 4;

pub(crate) fn merge_policy() -> Box<LogMergePolicy> {
    let mut policy = LogMergePolicy::default();
    policy.set_del_docs_ratio_before_merge(DELETED_DOCS_RATIO_BEFORE_MERGE);
    policy.set_min_num_segments(MIN_SEGMENTS_IN_MERGE);
    Box::new(policy)
}

/// Extensions tantivy gives segment components (`SegmentMeta::relative_path`).
const SEGMENT_EXTENSIONS: [&str; 7] = ["idx", "pos", "term", "store", "store.temp", "fast", "fieldnorm"];

/// True only for `<32 hex>.<segment extension>` and `<32 hex>.<opstamp>.del`.
/// Anything else in an index directory (locks, meta.json, .managed.json,
/// schema.version, scope/generation/space-guard files) is not ours to remove.
pub(crate) fn is_segment_file_name(name: &str) -> bool {
    let Some((stem, extension)) = name.split_once('.') else {
        return false;
    };
    if stem.len() != 32 || !stem.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)) {
        return false;
    }
    if SEGMENT_EXTENSIONS.contains(&extension) {
        return true;
    }
    extension
        .strip_suffix(".del")
        .is_some_and(|opstamp| !opstamp.is_empty() && opstamp.bytes().all(|b| b.is_ascii_digit()))
}

fn managed_paths(dir: &Path) -> Option<HashSet<PathBuf>> {
    let bytes = match std::fs::read(dir.join(".managed.json")) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Some(HashSet::new()),
        Err(_) => return None,
    };
    serde_json::from_slice(&bytes).ok()
}

impl ContentIndex {
    /// Delete segment files that neither `meta.json` nor `.managed.json` names.
    /// The writer argument is the proof that the tantivy writer lock is held:
    /// without it a second app instance could be mid-commit with files that
    /// are not yet listed anywhere.
    pub(crate) fn sweep_unreferenced_segment_files(&self, _writer: &IndexWriter) -> Result<usize> {
        let Some(dir) = self.sweep_dir.as_deref() else {
            return Ok(0);
        };
        // An unreadable manifest means we cannot tell what is referenced.
        let Some(managed) = managed_paths(dir) else {
            return Ok(0);
        };
        let mut referenced: HashSet<PathBuf> = managed;
        for segment in self.index.load_metas()?.segments {
            for component in [
                SegmentComponent::Postings,
                SegmentComponent::Positions,
                SegmentComponent::Terms,
                SegmentComponent::Store,
                SegmentComponent::TempStore,
                SegmentComponent::FastFields,
                SegmentComponent::FieldNorms,
            ] {
                referenced.insert(segment.relative_path(component));
            }
            if segment.delete_opstamp().is_some() {
                referenced.insert(segment.relative_path(SegmentComponent::Delete));
            }
        }
        let mut removed = 0;
        for entry in std::fs::read_dir(dir)?.flatten() {
            let name = entry.file_name();
            let Some(text) = name.to_str() else { continue };
            if !is_segment_file_name(text) || referenced.contains(Path::new(text)) {
                continue;
            }
            if !entry.file_type().is_ok_and(|kind| kind.is_file()) {
                continue;
            }
            // A mapped file or a racing reader makes this fail; the next open retries.
            if std::fs::remove_file(entry.path()).is_ok() {
                removed += 1;
            }
        }
        Ok(removed)
    }

    /// Opportunistic sweep when an ordinary writable index is opened. If another
    /// instance holds the writer lock nothing is touched; the first writer taken
    /// later sweeps instead.
    pub(crate) fn sweep_at_open(&self) {
        if self.sweep_dir.is_none() {
            return;
        }
        if let Ok(writer) = self.index.writer_with_num_threads::<tantivy::TantivyDocument>(1, 15_000_000) {
            if self.sweep_unreferenced_segment_files(&writer).is_ok() {
                self.swept.store(true, Ordering::Release);
            }
        }
    }

    /// Per-writer setup that must happen under the writer lock.
    pub(crate) fn prepare_writer(&self, writer: &IndexWriter) {
        writer.set_merge_policy(self.merge_policy_for_writer());
        if self.sweep_dir.is_some() && !self.swept.swap(true, Ordering::AcqRel) {
            let _ = self.sweep_unreferenced_segment_files(writer);
        }
        if self.gc_pending.load(Ordering::Acquire) {
            let _ = self.reload_and_collect(writer);
        }
    }

    /// Windows cannot delete memory-mapped files, so the reader must move to the
    /// new generation before collection. Files still held are retried later.
    pub(crate) fn reload_and_collect(&self, writer: &IndexWriter) -> Result<()> {
        self.reader.reload()?;
        match writer.garbage_collect_files().wait() {
            Ok(result) => self
                .gc_pending
                .store(!result.failed_to_delete_files.is_empty(), Ordering::Release),
            Err(error) => {
                self.gc_pending.store(true, Ordering::Release);
                return Err(error.into());
            }
        }
        Ok(())
    }

    /// Wait for in-flight merges, then collect what they obsoleted. The merge
    /// threads must finish before the writer (and its lock) is released, or the
    /// segments they were building are abandoned.
    pub fn finish_writer(&self, writer: IndexWriter) -> Result<()> {
        writer.wait_merging_threads()?;
        self.reader.reload()?;
        // A short-lived second writer is the only way to run collection after
        // the merging writer was consumed; if another instance took the lock,
        // the leftovers are collected by its next commit or our next batch.
        self.gc_pending.store(true, Ordering::Release);
        if let Ok(collector) = self.index.writer_with_num_threads::<tantivy::TantivyDocument>(1, 15_000_000) {
            let _ = self.reload_and_collect(&collector);
        }
        Ok(())
    }

    /// Bytes used by the index directory (it is flat; subtrees are not followed).
    pub fn size_on_disk(&self) -> u64 {
        std::fs::read_dir(&self.dir)
            .map(|entries| {
                entries
                    .flatten()
                    .filter_map(|entry| entry.metadata().ok().filter(|meta| meta.is_file()))
                    .map(|meta| meta.len())
                    .sum()
            })
            .unwrap_or(0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const UUID: &str = "0123456789abcdef0123456789abcdef";

    #[test]
    fn segment_file_names_are_recognised_strictly() {
        for ext in ["idx", "pos", "term", "store", "store.temp", "fast", "fieldnorm", "17.del"] {
            assert!(is_segment_file_name(&format!("{UUID}.{ext}")), "{ext}");
        }
        for name in [
            ".tantivy-writer.lock", ".tantivy-meta.lock", "meta.json", ".managed.json",
            "schema.version", "scope-v2.dpapi", "generation-1.json", "space-guard.json",
            "0123456789abcdef0123456789abcdef", "0123456789abcdef0123456789abcdef.json",
            "0123456789abcdef0123456789abcdef.del", "0123456789abcdef0123456789abcdef.x.del",
            "0123456789ABCDEF0123456789abcdef.idx", "0123456789abcdef.idx",
        ] {
            assert!(!is_segment_file_name(name), "{name}");
        }
    }
}
