// SPDX-License-Identifier: AGPL-3.0-or-later
//! The one type a service uses: owns every volume's live table, builds on first use,
//! keeps tables fresh while they are searched, and frees them when searching stops.
use std::sync::atomic::AtomicU64;
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

use crate::disk::Disk;
use crate::gate::FolderGate;
use crate::FileHit;

mod answer;
mod state;
mod walk;

use state::{spawn_idle_watch, Eligibility, Inner, MillisClock, State};

/// A volume the caller allows to be indexed. `identity` is whatever stable string tells
/// the caller that this is still the same disk; a change drops the volume at once.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EligibleVolume {
    pub drive: char,
    pub identity: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HostKind {
    Files,
    Folders,
}

/// Which matches survive `limit`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum HostOrder {
    #[default]
    Relevance,
    ModifiedDesc,
    SizeDesc,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct HostQuery {
    pub text: String,
    pub limit: u32,
    pub offset: u32,
    /// Local time minus UTC, for "today" and "this week".
    pub utc_offset_seconds: i32,
    pub scope_path: Option<String>,
    pub kind: Option<HostKind>,
    /// Lower-case, without the dot.
    pub extensions: Vec<String>,
    pub min_size: Option<u64>,
    pub max_size: Option<u64>,
    /// Seconds since 1970 UTC, inclusive.
    pub modified_from: Option<u64>,
    /// Seconds since 1970 UTC, exclusive.
    pub modified_before: Option<u64>,
    pub order: HostOrder,
    /// Absolute folder paths: nothing in them (or the folders themselves) is matched,
    /// counted or returned, whatever the scope or the text says. Compared without case.
    pub excluded_folders: Vec<String>,
    pub now_unix: u64,
}

#[derive(Debug, Clone, PartialEq)]
pub enum HostAnswer {
    Ready {
        hits: Vec<FileHit>,
        /// More matches exist after this page.
        has_more: bool,
        /// Volume roots the answer covers, e.g. `["C:"]`.
        volumes: Vec<String>,
    },
    /// Tables are being built; ask again shortly.
    Building,
    /// No allowed volume can be indexed.
    Unavailable,
}

#[derive(Debug, Clone, Copy)]
pub(crate) struct Timing {
    /// A table older than this is refreshed before a search answers.
    pub refresh_after_ms: u64,
    /// The longest a search waits for that refresh.
    pub wait_cap: Duration,
    /// No searches for this long frees every table.
    pub idle_ms: u64,
    /// A volume that failed to build is tried again after this long.
    pub retry_failed_ms: u64,
}

impl Default for Timing {
    fn default() -> Self {
        Self {
            refresh_after_ms: 2_000,
            wait_cap: Duration::from_millis(150),
            idle_ms: 30 * 60 * 1000,
            retry_failed_ms: 60_000,
        }
    }
}

/// How often the background thread looks for idleness.
pub struct FileIndexHost {
    inner: Arc<Inner>,
    stop: Arc<(Mutex<bool>, Condvar)>,
}

impl FileIndexHost {
    /// `eligibility` is asked on every search and before every refresh and rebuild.
    #[cfg(windows)]
    pub fn new(eligibility: Eligibility) -> Self {
        let started = Instant::now();
        let clock: MillisClock = Arc::new(move || started.elapsed().as_millis() as u64);
        Self::with_parts(
            eligibility,
            Arc::new(crate::disk::WindowsDisk),
            clock,
            Timing::default(),
        )
    }

    /// Everything the host touches is injected so tests need no disk, no admin and no waiting.
    pub(crate) fn with_parts(
        eligibility: Eligibility,
        disk: Arc<dyn Disk>,
        clock: MillisClock,
        timing: Timing,
    ) -> Self {
        let inner = Arc::new(Inner {
            eligibility,
            disk,
            clock,
            timing,
            state: Mutex::new(State::default()),
            next_serial: AtomicU64::new(1),
        });
        let stop = Arc::new((Mutex::new(false), Condvar::new()));
        spawn_idle_watch(Arc::downgrade(&inner), Arc::clone(&stop));
        Self { inner, stop }
    }

    /// `gate` decides which folders' contents may be named in the answer. It is required:
    /// a caller whose rights need no check passes [`crate::AllowAll`] on purpose.
    pub fn search(&self, request: &HostQuery, gate: &mut dyn FolderGate) -> HostAnswer {
        let inner = &self.inner;
        let now = (inner.clock)();
        let (mut ready, mut is_building) = inner.reconcile(&(inner.eligibility)(), now);
        if !ready.is_empty() {
            inner.refresh_stale(&ready, now);
            // A refresh may have found that a volume is no longer allowed; its rows must not
            // be in this answer.
            ready = inner.still_loaded(ready);
            if ready.is_empty() {
                (ready, is_building) = inner.reconcile(&(inner.eligibility)(), (inner.clock)());
            }
        }
        if ready.is_empty() {
            return if is_building {
                HostAnswer::Building
            } else {
                HostAnswer::Unavailable
            };
        }
        answer::answer(&ready, request, gate)
    }

    /// True when no loaded table is held by a reader, i.e. a journal writer could run.
    #[cfg(test)]
    pub(crate) fn tables_are_free(&self) -> bool {
        use state::Slot;
        let state = self.inner.lock();
        state.slots.values().all(|slot| match slot {
            Slot::Ready(volume) => volume.live.can_be_written_now(),
            _ => true,
        })
    }

    #[cfg(test)]
    pub(crate) fn loaded_drives(&self) -> Vec<char> {
        use state::Slot;
        let state = self.inner.lock();
        state
            .slots
            .iter()
            .filter(|(_, slot)| matches!(slot, Slot::Ready(_)))
            .map(|(drive, _)| *drive)
            .collect()
    }
}

impl Drop for FileIndexHost {
    fn drop(&mut self) {
        *self.stop.0.lock().unwrap_or_else(|e| e.into_inner()) = true;
        self.stop.1.notify_all();
    }
}

#[cfg(test)]
#[path = "host_tests.rs"]
mod tests;
