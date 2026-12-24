// SPDX-License-Identifier: AGPL-3.0-or-later
//! Indexing of the best-ranked new files collected by an ordinary crawl.

use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use tantivy::IndexWriter;

use crate::error::{Result, SearchError};
use crate::extract::extract_text;
use crate::priority::Candidate;
use crate::reconcile::{revision_ns, ReconcileReport};
use crate::types::{DocProps, FileMeta};
use crate::SearchEngine;

/// A long crawl hands its best candidates to the indexer this often, so a machine with a
/// huge file tree shows progress before the walk ends. Ranking is then per window.
pub(crate) const WALK_DRAIN_INTERVAL: Duration = Duration::from_secs(600);
/// A long first build keeps its progress by committing on this timer.
pub(crate) const COMMIT_INTERVAL: Duration = Duration::from_secs(30);

pub(crate) enum Outcome {
    Indexed,
    /// Not text we can extract (or not worth indexing).
    Unsupported,
    /// The file changed or was locked during extraction; a later pass sees it.
    Unstable,
}

/// Working state shared by the crawl and the candidate drain.
pub(crate) struct PassState {
    pub per_root: Vec<u64>,
    pub per_root_limit: u64,
    /// Candidates left out because the budget or a document ceiling stopped new files.
    pub refused: u64,
    pub unsupported: u64,
    pub complete: bool,
    pub aborted: bool,
    pub last_commit: Instant,
}

impl SearchEngine {
    /// Extract one file and store it, unless it changed or vanished meanwhile.
    pub(crate) fn index_file(&self, writer: &mut IndexWriter, meta: &FileMeta, stamp: u64, ordinary: bool, oversize: bool) -> Result<Outcome> {
        let extracted = if oversize {
            Err(SearchError::Unsupported("file exceeds extraction size limit".into()))
        } else {
            self.extractions.fetch_add(1, Ordering::Relaxed);
            extract_text(meta.clone())
        };
        let (title, body, props) = match extracted {
            Ok(doc) => (doc.title, doc.body, doc.props),
            Err(error) if error.is_per_file_skip() && ordinary => return Ok(Outcome::Unsupported),
            Err(error) if error.is_per_file_skip() => (String::new(), String::new(), DocProps::default()),
            // Sync tools can replace or briefly lock a file during extraction.
            Err(SearchError::Io(_)) => return Ok(Outcome::Unstable),
            Err(error) => return Err(error),
        };
        if !self.permits_path(&meta.path) || revision_ns(&meta.path).ok() != Some(stamp) {
            return Ok(Outcome::Unstable);
        }
        self.ci.upsert_at_revision(writer, meta, &title, &body, &props, stamp)?;
        Ok(Outcome::Indexed)
    }

    /// Index ranked candidates best-first until the budget, a document ceiling or a
    /// cancel stops the pass. What is left over is counted, not silently dropped.
    pub(crate) fn drain_candidates(
        &self,
        writer: &mut IndexWriter,
        candidates: Vec<Candidate>,
        state: &mut PassState,
        cancel: &AtomicBool,
        report: &mut ReconcileReport,
    ) -> Result<()> {
        let total = candidates.len() as u64;
        let mut ids = std::collections::HashSet::new();
        for (handled, candidate) in candidates.into_iter().enumerate() {
            let handled = handled as u64;
            if cancel.load(Ordering::Relaxed) {
                state.complete = false;
                state.aborted = true;
                return Ok(());
            }
            if !self.ci.new_docs_allowed() && self.ci.has_uncommitted() {
                // The estimate for queued documents may be high; commit so the real size decides.
                self.ci.commit(writer)?;
                state.last_commit = Instant::now();
            }
            if !self.ci.new_docs_allowed() {
                state.refused += total - handled;
                return Ok(());
            }
            if !ids.insert(candidate.meta.doc_id) {
                continue;
            }
            if state.per_root.get(candidate.root).is_some_and(|&n| n >= state.per_root_limit) {
                state.refused += 1;
                continue;
            }
            if report.updated > 0 && state.last_commit.elapsed() >= COMMIT_INTERVAL {
                self.ci.commit(writer)?;
                state.last_commit = Instant::now();
            }
            match self.index_file(writer, &candidate.meta, candidate.stamp, true, false)? {
                Outcome::Indexed => {
                    report.updated += 1;
                    if let Some(count) = state.per_root.get_mut(candidate.root) {
                        *count += 1;
                    }
                }
                Outcome::Unsupported => state.unsupported += 1,
                Outcome::Unstable => state.complete = false,
            }
        }
        Ok(())
    }
}
