// SPDX-License-Identifier: AGPL-3.0-or-later
//! Background write path: legacy full crawl (strict mode) and the watcher drain loop.

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{mpsc, Arc, Mutex};
use std::time::{Duration, Instant};

use globset::GlobSet;
use tantivy::IndexWriter;

use crate::coalesce::Coalescer;
use crate::crawler::collect_files;
use crate::index::ContentIndex;
use crate::indexing::index_file;
use crate::types::IndexStatus;
use crate::watch::FsEventAction;
use crate::{wait_for_index_writer, PathPolicy, SearchEngine};

/// Quiet period after the last event before a batch is applied and committed.
pub(crate) const COMMIT_DEBOUNCE: Duration = Duration::from_secs(3);
/// Continuous churn must not postpone commits (and with them visibility) forever.
pub(crate) const MAX_UNCOMMITTED: Duration = Duration::from_secs(30);

pub(crate) struct DrainContext {
    pub ci: Arc<ContentIndex>,
    pub path_policy: PathPolicy,
    pub status: Arc<Mutex<IndexStatus>>,
    pub stop: Arc<AtomicBool>,
    pub invalid: Arc<AtomicBool>,
    pub invalid_generation: Arc<AtomicU64>,
    pub recovery: Option<SearchEngine>,
    pub debounce: Duration,
    pub max_uncommitted: Duration,
}

/// Mount-time (strict) mode: every file is re-extracted after the synchronous reconcile.
#[allow(clippy::too_many_arguments)]
pub(crate) fn crawl_everything(
    ci: &ContentIndex,
    path_policy: &PathPolicy,
    status: &Mutex<IndexStatus>,
    stop: &AtomicBool,
    roots: &[std::path::PathBuf],
    exclusions: &GlobSet,
    skip: &[std::path::PathBuf],
    max_bytes: u64,
) {
    let files = collect_files(roots, exclusions, skip, max_bytes);
    status.lock().unwrap().pending_docs = files.len() as u64;
    let Some(mut writer) = wait_for_index_writer(ci, status, stop) else {
        return;
    };
    for meta in files {
        if stop.load(Ordering::Relaxed) {
            break;
        }
        if !path_policy(&meta.path) {
            let mut s = status.lock().unwrap();
            s.pending_docs = s.pending_docs.saturating_sub(1);
            continue;
        }
        if let Err(e) = index_file(ci, &mut writer, meta, path_policy) {
            status.lock().unwrap().last_error = Some(e.to_string());
        }
        let mut s = status.lock().unwrap();
        s.pending_docs = s.pending_docs.saturating_sub(1);
        s.indexed_docs += 1;
    }
    if let Err(e) = ci.commit(&mut writer) {
        status.lock().unwrap().last_error = Some(e.to_string());
    }
    if let Err(e) = ci.finish_writer(writer) {
        status.lock().unwrap().last_error = Some(e.to_string());
    }
}

fn apply(ctx: &DrainContext, writer: &mut IndexWriter, action: FsEventAction) {
    match action {
        FsEventAction::Upsert(meta) => {
            if !(ctx.path_policy)(&meta.path) {
                return;
            }
            if let Err(e) = index_file(&ctx.ci, writer, meta, &ctx.path_policy) {
                ctx.status.lock().unwrap().last_error = Some(e.to_string());
            }
        }
        FsEventAction::Delete(id) => ctx.ci.delete(writer, id),
        FsEventAction::DeletePath(path) => ctx.ci.delete_path(writer, &path),
    }
}

/// One writer per batch, released afterwards so another app instance can write.
/// `wait` is false during shutdown: events that cannot be written then are
/// recovered by the reconciliation at the next start.
fn flush(ctx: &DrainContext, pending: &mut Coalescer, wait: bool) {
    if pending.is_empty() {
        return;
    }
    let writer = if wait {
        wait_for_index_writer(&ctx.ci, &ctx.status, &ctx.stop)
    } else {
        ctx.ci.writer().ok()
    };
    let Some(mut writer) = writer else { return };
    for action in pending.take() {
        apply(ctx, &mut writer, action);
    }
    let result = ctx.ci.commit(&mut writer).and_then(|()| ctx.ci.finish_writer(writer));
    if let Err(e) = result {
        ctx.status.lock().unwrap().last_error = Some(e.to_string());
    }
}

/// Exits when the watcher is dropped (sender closed) or the stop flag is set.
pub(crate) fn drain_events(ctx: DrainContext, rx: mpsc::Receiver<FsEventAction>) {
    let mut pending = Coalescer::default();
    let mut first_pending_at: Option<Instant> = None;
    while !ctx.stop.load(Ordering::Relaxed) {
        let overdue = first_pending_at.is_some_and(|at| at.elapsed() >= ctx.max_uncommitted);
        let timeout = if overdue { Duration::ZERO } else { ctx.debounce };
        match rx.recv_timeout(timeout) {
            Ok(action) => {
                pending.push(action);
                first_pending_at.get_or_insert_with(Instant::now);
                // Under churn the debounce never fires; the age cap forces a commit.
                if first_pending_at.is_some_and(|at| at.elapsed() < ctx.max_uncommitted) {
                    continue;
                }
            }
            Err(mpsc::RecvTimeoutError::Timeout) => {}
            Err(mpsc::RecvTimeoutError::Disconnected) => break,
        }
        if !pending.is_empty() {
            flush(&ctx, &mut pending, true);
            first_pending_at = None;
        }
        // Reconcile after uncertain events once pending writes have committed. The
        // generation check keeps a concurrent event from being cleared by an older scan.
        if ctx.invalid.load(Ordering::SeqCst) && pending.is_empty() {
            reconcile_after_invalid(&ctx);
        }
    }
    flush(&ctx, &mut pending, false);
}

fn reconcile_after_invalid(ctx: &DrainContext) {
    let Some(engine) = &ctx.recovery else { return };
    let observed = ctx.invalid_generation.load(Ordering::SeqCst);
    match engine.reconcile_sync(&ctx.stop, usize::MAX) {
        Ok(report) if report.complete => {
            if ctx.invalid_generation.load(Ordering::SeqCst) == observed {
                ctx.invalid.store(false, Ordering::SeqCst);
                if ctx.invalid_generation.load(Ordering::SeqCst) != observed {
                    ctx.invalid.store(true, Ordering::SeqCst);
                } else {
                    let mut state = ctx.status.lock().unwrap();
                    if state.last_error.as_deref().is_some_and(|message| {
                        message.starts_with("Search reconciliation failed; retrying:")
                            || message == "Search reconciliation incomplete; retrying"
                    }) {
                        state.last_error = None;
                    }
                }
            }
        }
        Ok(_) => ctx.status.lock().unwrap().last_error = Some("Search reconciliation incomplete; retrying".into()),
        Err(error) => {
            ctx.status.lock().unwrap().last_error = Some(format!("Search reconciliation failed; retrying: {error}"))
        }
    }
}
