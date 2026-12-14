// SPDX-License-Identifier: AGPL-3.0-or-later
//! Merge gating and size helpers for the index budget.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use tantivy::merge_policy::{LogMergePolicy, MergeCandidate, MergePolicy};

use crate::budget::BudgetRuntime;
use crate::index::ContentIndex;

impl ContentIndex {
    /// Stock merge policy, but a merge whose inputs do not fit the remaining budget is
    /// not started: while merging, old and new segments exist side by side.
    pub(crate) fn merge_policy_for_writer(&self) -> Box<dyn MergePolicy> {
        match self.budget_runtime() {
            Some(runtime) => Box::new(BudgetMergePolicy {
                inner: crate::housekeeping::merge_policy(),
                dir: self.dir.clone(),
                runtime,
            }),
            None => crate::housekeeping::merge_policy(),
        }
    }
}

/// Space kept free beyond what a merge needs: manifest and delete files, and flushes
/// that land between two size checks.
fn merge_slack(cap: u64) -> u64 {
    (cap / 50).max(256 << 10)
}

/// No segment grows past this share of the budget, so any one of them can always be
/// rewritten inside the headroom (a single giant segment could never be compacted).
fn max_segment_bytes(cap: u64) -> u64 {
    cap / 10
}

impl ContentIndex {
    /// Reclaim space without a full merge: collect garbage, then rewrite the segments that
    /// carry deleted documents, worst first, as many at a time as the headroom allows.
    pub(crate) fn compact_for_budget(&self, writer: &mut tantivy::IndexWriter, rt: &BudgetRuntime) {
        {
            let mut last = rt.last_compaction.lock().unwrap();
            if last.is_some_and(|at| at.elapsed() < crate::budget::COMPACTION_INTERVAL) {
                return;
            }
            *last = Some(std::time::Instant::now());
        }
        let _ = self.reload_and_collect(writer);
        for _ in 0..16 {
            let Ok(metas) = self.index.searchable_segment_metas() else { return };
            let mut dirty: Vec<_> = metas
                .iter()
                .filter(|m| m.num_deleted_docs() > 0)
                .map(|m| (m.id(), segment_bytes(&self.dir, m), u64::from(m.num_deleted_docs()) * 1000 / u64::from(m.max_doc().max(1))))
                .collect();
            if dirty.is_empty() {
                return;
            }
            dirty.sort_by_key(|&(_, _, ratio)| std::cmp::Reverse(ratio));
            *rt.own_cache.lock().unwrap() = None;
            let mut room = rt.cap().saturating_sub(self.own_bytes(rt) + rt.other() + merge_slack(rt.cap()));
            let mut batch = Vec::new();
            for (id, bytes, _) in dirty {
                if bytes <= room {
                    room -= bytes;
                    batch.push(id);
                }
            }
            if batch.is_empty() {
                return;
            }
            let _ = writer.merge(&batch).wait();
            *rt.own_cache.lock().unwrap() = None;
            let _ = self.reload_and_collect(writer);
        }
    }
}

pub(crate) fn segment_bytes(dir: &Path, meta: &tantivy::SegmentMeta) -> u64 {
    use tantivy::index::SegmentComponent as C;
    [C::Postings, C::Positions, C::Terms, C::Store, C::FastFields, C::FieldNorms, C::Delete]
        .into_iter()
        .filter_map(|c| std::fs::metadata(dir.join(meta.relative_path(c))).ok())
        .map(|m| m.len())
        .sum()
}

struct BudgetMergePolicy {
    inner: Box<LogMergePolicy>,
    dir: PathBuf,
    runtime: Arc<BudgetRuntime>,
}

impl std::fmt::Debug for BudgetMergePolicy {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("BudgetMergePolicy").field("dir", &self.dir).finish()
    }
}

impl MergePolicy for BudgetMergePolicy {
    fn compute_merge_candidates(&self, segments: &[tantivy::SegmentMeta]) -> Vec<MergeCandidate> {
        let used = index_dir_bytes(&self.dir) + self.runtime.other();
        let cap = self.runtime.cap();
        let mut room = cap.saturating_sub(used + merge_slack(cap));
        self.inner
            .compute_merge_candidates(segments)
            .into_iter()
            .filter(|candidate| {
                let needed: u64 = segments
                    .iter()
                    .filter(|meta| candidate.0.contains(&meta.id()))
                    .map(|meta| segment_bytes(&self.dir, meta))
                    .sum();
                let fits = needed <= room && needed <= max_segment_bytes(cap);
                if fits {
                    room -= needed;
                }
                fits
            })
            .collect()
    }
}

/// Bytes in the flat index directory (0 if it does not exist).
pub fn index_dir_bytes(dir: &Path) -> u64 {
    std::fs::read_dir(dir)
        .map(|entries| {
            entries
                .flatten()
                .filter_map(|e| e.metadata().ok().filter(|m| m.is_file()))
                .map(|m| m.len())
                .sum()
        })
        .unwrap_or(0)
}

