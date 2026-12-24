// SPDX-License-Identifier: AGPL-3.0-or-later
//! Hard on-disk budget for content indexes.
//!
//! The budget covers this index plus any other indexes the host reports (private
//! volumes). New documents are admitted while usage stays below the cap less a small
//! flush reserve (about 2%), so the on-disk total stays at or under the cap in steady
//! state. Removals are never blocked. A merge that would not fit is not started; only
//! reclaiming space from heavily deleted segments may briefly pass the cap (see
//! `budget_merge`). Free disk space is a second, independent limit.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use tantivy::{IndexWriter, Term};

pub use crate::budget_merge::index_dir_bytes;
use crate::index::ContentIndex;
use crate::limits::{flush_reserve, NEAR_PERCENT};
use crate::types::BudgetState;

const SIZE_CACHE_TTL: Duration = Duration::from_millis(250);
const MERGE_RESERVATION: Duration = Duration::from_secs(3);
pub(crate) const COMPACTION_INTERVAL: Duration = Duration::from_secs(10);

/// Budget shared with the host. The cap is read on every check, so a settings
/// change applies without reopening the engine.
#[derive(Clone)]
pub struct IndexBudget {
    pub max_total_bytes: Arc<AtomicU64>,
    /// Bytes used by the host's other indexes (for example private volumes).
    pub other_used_bytes: Option<Arc<dyn Fn() -> u64 + Send + Sync>>,
    /// Bytes the index volume can still give before its free-space reserve is touched
    /// (`None` = not limited). Re-read on every check; the host should cache it.
    pub disk_room_bytes: Option<Arc<dyn Fn() -> u64 + Send + Sync>>,
    /// Ceiling on documents in this index; 0 = `limits::MAX_DOCS_TOTAL`.
    pub max_docs_total: u64,
    /// Ceiling on documents under one root; 0 = `limits::MAX_DOCS_PER_ROOT`.
    pub max_docs_per_root: u64,
}

impl IndexBudget {
    pub fn fixed(max_total_bytes: u64) -> Self {
        Self {
            max_total_bytes: Arc::new(AtomicU64::new(max_total_bytes)),
            other_used_bytes: None,
            disk_room_bytes: None,
            max_docs_total: 0,
            max_docs_per_root: 0,
        }
    }
}

pub(crate) struct BudgetRuntime {
    cfg: IndexBudget,
    /// Estimated index growth from documents added since the last commit.
    pending: AtomicU64,
    /// Documents queued since the last commit; the reader does not see them yet.
    pending_docs: AtomicU64,
    skipped: AtomicU64,
    pub(crate) own_cache: Mutex<Option<(Instant, u64)>>,
    pub(crate) last_compaction: Mutex<Option<Instant>>,
    /// Merges started but possibly not yet written: their output is not on disk, so size
    /// checks cannot see it. Each entry reserves its inputs' size for a few seconds.
    inflight_merges: Mutex<Vec<(Instant, u64)>>,
}

impl BudgetRuntime {
    pub(crate) fn new(cfg: IndexBudget) -> Self {
        Self {
            cfg,
            pending: AtomicU64::new(0),
            pending_docs: AtomicU64::new(0),
            skipped: AtomicU64::new(0),
            own_cache: Mutex::new(None),
            last_compaction: Mutex::new(None),
            inflight_merges: Mutex::new(Vec::new()),
        }
    }
    /// Bytes reserved by merges that may still be writing.
    pub(crate) fn merge_reserved(&self) -> u64 {
        let mut merges = self.inflight_merges.lock().unwrap();
        merges.retain(|(at, _)| at.elapsed() < MERGE_RESERVATION);
        merges.iter().map(|(_, bytes)| bytes).sum()
    }
    pub(crate) fn reserve_merge(&self, bytes: u64) {
        self.inflight_merges.lock().unwrap().push((Instant::now(), bytes));
    }
    pub(crate) fn cap(&self) -> u64 {
        self.cfg.max_total_bytes.load(Ordering::Relaxed)
    }
    /// Growth the volume can still take, `u64::MAX` when unlimited.
    pub(crate) fn disk_room(&self) -> u64 {
        self.cfg.disk_room_bytes.as_ref().map_or(u64::MAX, |f| f())
    }
    pub(crate) fn other(&self) -> u64 {
        self.cfg.other_used_bytes.as_ref().map_or(0, |f| f())
    }
    fn max_docs_total(&self) -> u64 {
        match self.cfg.max_docs_total {
            0 => crate::limits::MAX_DOCS_TOTAL,
            n => n,
        }
    }
    pub(crate) fn skipped(&self) -> u64 {
        self.skipped.load(Ordering::Relaxed)
    }
}

/// Estimated index growth for one document: the indexed text compresses to roughly
/// half, the stored preview is kept as-is.
pub(crate) fn estimate_growth(body_len: usize, preview_len: usize) -> u64 {
    (body_len / 2 + preview_len + 1024) as u64
}

/// New files are admitted while usage is below this: the cap minus a small flush reserve.
pub(crate) fn fill_limit(cap: u64) -> u64 {
    cap.saturating_sub(flush_reserve(cap))
}

/// Updates of files that are already indexed may use half of the reserve as well.
pub(crate) fn update_limit(cap: u64) -> u64 {
    cap.saturating_sub(flush_reserve(cap) / 2)
}

pub(crate) fn state_for(used: u64, cap: u64) -> BudgetState {
    if used >= fill_limit(cap) {
        BudgetState::Full
    } else if used >= cap / 100 * NEAR_PERCENT {
        BudgetState::Near
    } else {
        BudgetState::Ok
    }
}

/// State of a whole budget given total usage, for hosts that sum several indexes.
pub fn budget_state_for(used_bytes: u64, cap_bytes: u64) -> BudgetState {
    if cap_bytes == 0 {
        BudgetState::Ok
    } else {
        state_for(used_bytes, cap_bytes)
    }
}

impl ContentIndex {
    /// Enforce `budget` on this index from now on.
    pub fn set_budget(&self, budget: IndexBudget) {
        *self.budget.lock().unwrap() = Some(Arc::new(BudgetRuntime::new(budget)));
    }

    pub(crate) fn budget_runtime(&self) -> Option<Arc<BudgetRuntime>> {
        self.budget.lock().unwrap().clone()
    }

    pub(crate) fn own_bytes(&self, runtime: &BudgetRuntime) -> u64 {
        let mut cache = runtime.own_cache.lock().unwrap();
        if let Some((at, bytes)) = *cache {
            if at.elapsed() < SIZE_CACHE_TTL {
                return bytes;
            }
        }
        let bytes = self.size_on_disk();
        *cache = Some((Instant::now(), bytes));
        bytes
    }

    fn used_bytes(&self, runtime: &BudgetRuntime) -> u64 {
        self.own_bytes(runtime) + runtime.other() + runtime.pending.load(Ordering::Relaxed)
    }

    pub fn budget_state(&self) -> BudgetState {
        match self.budget_runtime() {
            // The document ceiling stops new files just like a full disk budget.
            Some(rt) if self.reader.searcher().num_docs() + rt.pending_docs.load(Ordering::Relaxed) >= rt.max_docs_total() => BudgetState::Full,
            Some(rt) if self.disk_blocked(&rt) => BudgetState::LowDisk,
            Some(rt) => state_for(self.used_bytes(&rt), rt.cap()),
            None => BudgetState::Ok,
        }
    }

    /// True when the index could only grow by eating into the free-space reserve.
    fn disk_blocked(&self, rt: &BudgetRuntime) -> bool {
        rt.disk_room() <= rt.pending.load(Ordering::Relaxed) + flush_reserve(rt.cap())
    }

    /// Bytes the index volume can still give before its reserve; `None` when not limited.
    pub fn disk_headroom(&self) -> Option<u64> {
        self.budget_runtime().map(|rt| rt.disk_room()).filter(|&room| room != u64::MAX)
    }

    /// Configured cap and the files refused so far; `(0, 0)` without a budget.
    pub fn budget_summary(&self) -> (u64, u64) {
        self.budget_runtime().map_or((0, 0), |rt| (rt.cap(), rt.skipped()))
    }

    /// May a document be added? Updates of already-indexed files keep flowing a little
    /// longer than new files, which stop at the fill limit or the document ceiling.
    /// `growth` is the document's estimated size (0 when not yet known), so one large
    /// file cannot carry the index past the cap. Counts refusals.
    pub(crate) fn admit(&self, doc_id: u64, growth: u64) -> bool {
        let Some(rt) = self.budget_runtime() else { return true };
        let (used, cap) = (self.used_bytes(&rt) + growth, rt.cap());
        if self.new_docs_fit(&rt, used, cap) {
            return true;
        }
        let allowed = used < update_limit(cap) && !self.disk_blocked(&rt) && self.is_indexed(doc_id);
        if !allowed {
            rt.skipped.fetch_add(1, Ordering::Relaxed);
        }
        allowed
    }

    /// Same decision for callers that already know whether the file is indexed.
    pub(crate) fn admit_known(&self, already_indexed: bool) -> bool {
        let Some(rt) = self.budget_runtime() else { return true };
        let (used, cap) = (self.used_bytes(&rt), rt.cap());
        if self.new_docs_fit(&rt, used, cap) {
            return true;
        }
        let allowed = already_indexed && used < update_limit(cap) && !self.disk_blocked(&rt);
        if !allowed {
            rt.skipped.fetch_add(1, Ordering::Relaxed);
        }
        allowed
    }

    fn new_docs_fit(&self, rt: &BudgetRuntime, used: u64, cap: u64) -> bool {
        state_for(used, cap) != BudgetState::Full
            && !self.disk_blocked(rt)
            && self.reader.searcher().num_docs() + rt.pending_docs.load(Ordering::Relaxed) < rt.max_docs_total()
    }

    /// Would a brand-new document be accepted right now? Does not count a refusal.
    pub(crate) fn new_docs_allowed(&self) -> bool {
        let Some(rt) = self.budget_runtime() else { return true };
        self.new_docs_fit(&rt, self.used_bytes(&rt), rt.cap())
    }

    /// Documents queued but not yet committed. Their estimated size counts toward "full",
    /// so a refusal with something pending is re-checked after a commit made the size real.
    pub(crate) fn has_uncommitted(&self) -> bool {
        self.budget_runtime().is_some_and(|rt| rt.pending_docs.load(Ordering::Relaxed) > 0)
    }

    /// Count files a crawl had to leave out, and start a crawl's count afresh.
    pub(crate) fn note_skipped(&self, count: u64) {
        if let Some(rt) = self.budget_runtime() {
            rt.skipped.fetch_add(count, Ordering::Relaxed);
        }
    }
    pub(crate) fn reset_skipped(&self) {
        if let Some(rt) = self.budget_runtime() {
            rt.skipped.store(0, Ordering::Relaxed);
        }
    }

    /// Per-root document ceiling (`u64::MAX` without a budget).
    pub(crate) fn max_docs_per_root(&self) -> u64 {
        self.budget_runtime().map_or(u64::MAX, |rt| match rt.cfg.max_docs_per_root {
            0 => crate::limits::MAX_DOCS_PER_ROOT,
            n => n,
        })
    }

    fn is_indexed(&self, doc_id: u64) -> bool {
        let term = Term::from_field_u64(self.f_doc_id, doc_id);
        self.reader.searcher().doc_freq(&term).unwrap_or(0) > 0
    }

    /// Record a queued document; true when enough is queued that the caller should commit.
    pub(crate) fn note_pending(&self, growth: u64) -> bool {
        let Some(rt) = self.budget_runtime() else { return false };
        rt.pending_docs.fetch_add(1, Ordering::Relaxed);
        let pending = rt.pending.fetch_add(growth, Ordering::Relaxed) + growth;
        // Commit sooner as the cap nears, so the estimate is replaced by the real size.
        let room = rt.cap().saturating_sub(self.own_bytes(&rt) + rt.other());
        let batch = (rt.cap() / 20).clamp(64 << 10, 32 << 20).min(room / 4).min(flush_reserve(rt.cap()) / 2);
        pending >= batch.max(64 << 10)
    }

    /// Called after every commit: the committed size is now on disk.
    pub(crate) fn after_commit(&self, writer: &mut IndexWriter) {
        let Some(rt) = self.budget_runtime() else { return };
        rt.pending.store(0, Ordering::Relaxed);
        rt.pending_docs.store(0, Ordering::Relaxed);
        *rt.own_cache.lock().unwrap() = None;
        if self.budget_state() >= BudgetState::Near {
            self.compact_for_budget(writer, &rt);
        }
    }

    /// Open-time maintenance: sweep orphans, collect garbage and compact, so a
    /// budget decision sees the real live size. Skipped if another process writes.
    pub fn maintain_for_budget(&self) {
        let Some(rt) = self.budget_runtime() else { return };
        let Ok(mut writer) = self.index.writer_with_num_threads::<tantivy::TantivyDocument>(1, 15_000_000) else {
            return;
        };
        // A finished merge makes the writer consider more merges; they must obey the budget too.
        writer.set_merge_policy(self.merge_policy_for_writer());
        let _ = self.sweep_unreferenced_segment_files(&writer);
        *rt.last_compaction.lock().unwrap() = None;
        self.compact_for_budget(&mut writer, &rt);
        *rt.own_cache.lock().unwrap() = None;
    }

    /// True when this index alone pushes the host over budget and should be
    /// rebuilt rather than silently run over. Run after `maintain_for_budget`.
    /// Adds stop at the fill limit, so a rebuilt index cannot trip this again.
    pub fn exceeds_budget(&self) -> bool {
        let Some(rt) = self.budget_runtime() else { return false };
        *rt.own_cache.lock().unwrap() = None;
        let (own, other, cap) = (self.own_bytes(&rt), rt.other(), rt.cap());
        own > cap || (own + other > cap && own >= other)
    }
}
