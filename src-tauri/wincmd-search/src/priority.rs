// SPDX-License-Identifier: AGPL-3.0-or-later
//! Which new files get indexed first when the budget cannot take them all.
//!
//! A crawl never indexes in directory order. New files are ranked by usefulness and
//! only the best `CANDIDATE_QUEUE_MAX` are kept in memory, so a machine with tens of
//! millions of files costs bounded memory. Files the queue drops are still unindexed,
//! so the next pass finds them.
//!
//! Rank, best first: the root's position in the configured list (the host lists the
//! default folders first), then a score from age (modified time; access times are
//! unreliable on NTFS), size (small before large) and kind (documents before data
//! dumps, logs and sniffed unknown types).

use std::cmp::Ordering;
use std::collections::BinaryHeap;

use crate::limits::{text_kind, TextKind};
use crate::types::FileMeta;

const DAY_SECS: u64 = 86_400;

pub(crate) struct Candidate {
    pub meta: FileMeta,
    /// Revision stamp read during the crawl; the file is re-checked against it before indexing.
    pub stamp: u64,
    pub root: usize,
    rank: (usize, u32, u64, u64),
}

impl Candidate {
    pub(crate) fn new(meta: FileMeta, stamp: u64, root: usize, now_secs: u64) -> Self {
        let rank = (root, score(&meta.ext, meta.size, meta.mtime, now_secs), meta.size, meta.doc_id);
        Self { meta, stamp, root, rank }
    }
}

/// Position of the configured root that contains `path`; `roots.len()` when none does.
pub(crate) fn root_index(roots: &[std::path::PathBuf], path: &std::path::Path) -> usize {
    roots.iter().position(|root| path.starts_with(root)).unwrap_or(roots.len())
}

/// Lower is better.
pub(crate) fn score(ext: &str, size: u64, mtime_secs: u64, now_secs: u64) -> u32 {
    let age_days = now_secs.saturating_sub(mtime_secs) / DAY_SECS;
    let age = match age_days {
        0 => 0,
        1..=6 => 1,
        7..=29 => 2,
        30..=89 => 3,
        90..=364 => 4,
        _ => 5,
    };
    let size_tier = match size {
        0..=4_096 => 0,
        4_097..=16_384 => 1,
        16_385..=65_536 => 2,
        65_537..=262_144 => 3,
        262_145..=1_048_576 => 4,
        _ => 5,
    };
    let kind = match text_kind(ext) {
        TextKind::Document => 0,
        TextKind::Data => 1,
        TextKind::Log | TextKind::Sniffed => 2,
    };
    age * 2 + size_tier + kind * 3
}

impl PartialEq for Candidate {
    fn eq(&self, other: &Self) -> bool {
        self.rank == other.rank
    }
}
impl Eq for Candidate {}
impl PartialOrd for Candidate {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}
impl Ord for Candidate {
    fn cmp(&self, other: &Self) -> Ordering {
        self.rank.cmp(&other.rank)
    }
}

/// The best `capacity` candidates seen so far. The heap's top is the worst kept one.
pub(crate) struct CandidateQueue {
    heap: BinaryHeap<Candidate>,
    capacity: usize,
    seen: u64,
    evicted: u64,
}

impl CandidateQueue {
    pub(crate) fn new(capacity: usize) -> Self {
        Self { heap: BinaryHeap::new(), capacity: capacity.max(1), seen: 0, evicted: 0 }
    }

    pub(crate) fn push(&mut self, candidate: Candidate) {
        self.seen += 1;
        self.heap.push(candidate);
        if self.heap.len() > self.capacity {
            self.heap.pop();
            self.evicted += 1;
        }
    }

    /// Candidates offered over the queue's lifetime, including those evicted for lack of room.
    pub(crate) fn seen(&self) -> u64 {
        self.seen
    }

    /// Candidates dropped for lack of room; a later pass finds them again.
    pub(crate) fn evicted(&self) -> u64 {
        self.evicted
    }

    /// Hand over the kept candidates, best first, and start refilling from empty.
    pub(crate) fn take_ranked(&mut self) -> Vec<Candidate> {
        std::mem::take(&mut self.heap).into_sorted_vec()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    const NOW: u64 = 1_800_000_000;

    fn candidate(name: &str, size: u64, age_days: u64, root: usize) -> Candidate {
        let ext = name.rsplit('.').next().unwrap_or("").to_string();
        let meta = FileMeta {
            doc_id: crate::crawler::doc_id_for(&PathBuf::from(name)),
            path: PathBuf::from(name),
            name: name.into(),
            ext,
            mtime: NOW - age_days * DAY_SECS,
            size,
        };
        Candidate::new(meta, 0, root, NOW)
    }

    fn names(mut queue: CandidateQueue) -> Vec<String> {
        queue.take_ranked().into_iter().map(|c| c.meta.name).collect()
    }

    #[test]
    fn recent_small_documents_come_before_old_large_logs() {
        let mut queue = CandidateQueue::new(10);
        queue.push(candidate("old-big.log", 900_000, 800, 0));
        queue.push(candidate("old-note.txt", 2_000, 800, 0));
        queue.push(candidate("new-note.txt", 2_000, 0, 0));
        queue.push(candidate("new-big.docx", 3_000_000, 0, 0));
        assert_eq!(names(queue), ["new-note.txt", "new-big.docx", "old-note.txt", "old-big.log"]);
    }

    #[test]
    fn earlier_roots_win_over_better_files_in_later_roots() {
        let mut queue = CandidateQueue::new(10);
        queue.push(candidate("added-fresh.txt", 100, 0, 1));
        queue.push(candidate("desktop-ancient.txt", 5_000_000, 3000, 0));
        assert_eq!(names(queue), ["desktop-ancient.txt", "added-fresh.txt"]);
    }

    #[test]
    fn the_queue_keeps_only_the_best_and_counts_what_it_dropped() {
        let mut queue = CandidateQueue::new(3);
        for n in 0..100u64 {
            queue.push(candidate(&format!("f{n}.txt"), 1_000, n * 10, 0));
        }
        assert_eq!(queue.seen(), 100);
        assert_eq!(queue.evicted(), 97);
        assert_eq!(names(queue), ["f0.txt", "f1.txt", "f2.txt"]);
    }

    #[test]
    fn ranking_is_deterministic_for_equal_scores() {
        let mut a = CandidateQueue::new(5);
        let mut b = CandidateQueue::new(5);
        for name in ["a.txt", "b.txt", "c.txt"] {
            a.push(candidate(name, 10, 1, 0));
        }
        for name in ["c.txt", "a.txt", "b.txt"] {
            b.push(candidate(name, 10, 1, 0));
        }
        assert_eq!(names(a), names(b));
    }
}
