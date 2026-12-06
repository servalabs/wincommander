// SPDX-License-Identifier: AGPL-3.0-or-later
//! What the host keeps per volume, and how builds, refreshes and eviction move it along.
use std::collections::BTreeMap;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, Weak};
use std::time::{Duration, Instant};

use super::{EligibleVolume, Timing};
use crate::disk::Disk;
use crate::live::{LiveVolume, Refreshed};

const IDLE_CHECK_EVERY: Duration = Duration::from_secs(60);

pub(super) type Eligibility = Box<dyn Fn() -> Vec<EligibleVolume> + Send + Sync>;
pub(super) type MillisClock = Arc<dyn Fn() -> u64 + Send + Sync>;

pub(crate) struct Volume {
    pub live: LiveVolume,
    identity: String,
    last_refresh_ms: AtomicU64,
    is_refreshing: AtomicBool,
    /// Counts finished refreshes, so a waiting search can tell one completed.
    finished: Mutex<u64>,
    finished_signal: Condvar,
}

pub(super) enum Slot {
    Building { identity: String, serial: u64 },
    Ready(Arc<Volume>),
    Failed { identity: String, at_ms: u64 },
}

impl Slot {
    fn identity(&self) -> &str {
        match self {
            Slot::Building { identity, .. } | Slot::Failed { identity, .. } => identity,
            Slot::Ready(volume) => &volume.identity,
        }
    }
}

#[derive(Default)]
pub(super) struct State {
    pub(super) slots: BTreeMap<char, Slot>,
    pub(super) last_search_ms: Option<u64>,
}

pub(super) struct Inner {
    pub(super) eligibility: Eligibility,
    pub(super) disk: Arc<dyn Disk>,
    pub(super) clock: MillisClock,
    pub(super) timing: Timing,
    pub(super) state: Mutex<State>,
    pub(super) next_serial: AtomicU64,
}

pub(super) fn spawn_idle_watch(inner: Weak<Inner>, stop: Arc<(Mutex<bool>, Condvar)>) {
    let _ = std::thread::Builder::new()
        .name("file-index-idle".into())
        .spawn(move || loop {
            let (lock, signal) = &*stop;
            let guard = lock.lock().unwrap_or_else(|e| e.into_inner());
            let (guard, _) = signal
                .wait_timeout_while(guard, IDLE_CHECK_EVERY, |stopped| !*stopped)
                .unwrap_or_else(|e| e.into_inner());
            if *guard {
                return;
            }
            drop(guard);
            match inner.upgrade() {
                Some(inner) => inner.evict_idle(),
                None => return,
            }
        });
}

impl Inner {
    pub(super) fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub(super) fn evict_idle(&self) {
        let now = (self.clock)();
        let mut state = self.lock();
        if self.is_idle(&state, now) {
            state.slots.clear();
            state.last_search_ms = None;
        }
    }

    fn is_idle(&self, state: &State, now: u64) -> bool {
        state
            .last_search_ms
            .is_some_and(|last| now.saturating_sub(last) >= self.timing.idle_ms)
    }

    /// Drops what the caller no longer allows, starts what is missing, and returns the
    /// volumes ready to answer and whether any is still building.
    pub(super) fn reconcile(
        self: &Arc<Self>,
        eligible: &[EligibleVolume],
        now: u64,
    ) -> (Vec<Arc<Volume>>, bool) {
        let mut state = self.lock();
        if self.is_idle(&state, now) {
            state.slots.clear();
        }
        state.last_search_ms = Some(now);
        state.slots.retain(|drive, slot| {
            eligible
                .iter()
                .any(|volume| volume.drive == *drive && volume.identity == slot.identity())
        });
        let (mut ready, mut is_building) = (Vec::new(), false);
        for volume in eligible {
            let must_start = match state.slots.get(&volume.drive) {
                None => true,
                Some(Slot::Failed { at_ms, .. }) => {
                    now.saturating_sub(*at_ms) >= self.timing.retry_failed_ms
                }
                Some(Slot::Building { .. }) => {
                    is_building = true;
                    false
                }
                Some(Slot::Ready(ready_volume)) => {
                    if !ready.iter().any(|r| Arc::ptr_eq(r, ready_volume)) {
                        ready.push(Arc::clone(ready_volume));
                    }
                    false
                }
            };
            if must_start {
                let serial = self.next_serial.fetch_add(1, Ordering::Relaxed);
                state.slots.insert(
                    volume.drive,
                    Slot::Building {
                        identity: volume.identity.clone(),
                        serial,
                    },
                );
                is_building = true;
                self.spawn_build(volume.clone(), serial);
            }
        }
        (ready, is_building)
    }

    fn spawn_build(self: &Arc<Self>, volume: EligibleVolume, serial: u64) {
        let inner = Arc::clone(self);
        let drive = volume.drive;
        let spawned = std::thread::Builder::new()
            .name(format!("file-index-build-{drive}"))
            .spawn(move || {
                let opened = LiveVolume::open(Arc::clone(&inner.disk), drive, (inner.clock)());
                inner.finish_build(volume, serial, opened.ok());
            });
        if spawned.is_err() {
            self.finish_build(
                EligibleVolume {
                    drive,
                    identity: String::new(),
                },
                serial,
                None,
            );
        }
    }

    /// Installs a built table unless the slot was dropped or replaced while it was building.
    fn finish_build(&self, volume: EligibleVolume, serial: u64, live: Option<LiveVolume>) {
        let now = (self.clock)();
        let mut state = self.lock();
        let is_current = matches!(
            state.slots.get(&volume.drive),
            Some(Slot::Building { serial: current, .. }) if *current == serial
        );
        if !is_current {
            return;
        }
        let slot = match live {
            Some(live) => Slot::Ready(Arc::new(Volume {
                live,
                identity: volume.identity,
                last_refresh_ms: AtomicU64::new(now),
                is_refreshing: AtomicBool::new(false),
                finished: Mutex::new(0),
                finished_signal: Condvar::new(),
            })),
            None => Slot::Failed {
                identity: volume.identity,
                at_ms: now,
            },
        };
        state.slots.insert(volume.drive, slot);
    }

    /// Starts a refresh for every stale volume and waits briefly for them, then answers
    /// from whatever state the tables are in.
    pub(super) fn refresh_stale(self: &Arc<Self>, ready: &[Arc<Volume>], now: u64) {
        let mut waiting = Vec::new();
        for volume in ready {
            let age = now.saturating_sub(volume.last_refresh_ms.load(Ordering::Acquire));
            if age >= self.timing.refresh_after_ms {
                let seen = *volume.finished.lock().unwrap_or_else(|e| e.into_inner());
                self.start_refresh(volume);
                waiting.push((volume, seen));
            }
        }
        let deadline = Instant::now() + self.timing.wait_cap;
        for (volume, seen) in waiting {
            let guard = volume.finished.lock().unwrap_or_else(|e| e.into_inner());
            let remaining = deadline.saturating_duration_since(Instant::now());
            let _ = volume
                .finished_signal
                .wait_timeout_while(guard, remaining, |finished| *finished == seen);
        }
    }

    pub(super) fn still_loaded(&self, ready: Vec<Arc<Volume>>) -> Vec<Arc<Volume>> {
        let state = self.lock();
        ready
            .into_iter()
            .filter(|volume| {
                matches!(
                    state.slots.get(&volume.live.drive()),
                    Some(Slot::Ready(current)) if Arc::ptr_eq(current, volume)
                )
            })
            .collect()
    }

    fn start_refresh(self: &Arc<Self>, volume: &Arc<Volume>) {
        if volume.is_refreshing.swap(true, Ordering::AcqRel) {
            return;
        }
        let (inner, volume) = (Arc::clone(self), Arc::clone(volume));
        let retry = Arc::clone(&volume);
        if std::thread::Builder::new()
            .name("file-index-refresh".into())
            .spawn(move || inner.run_refresh(&volume))
            .is_err()
        {
            retry.is_refreshing.store(false, Ordering::Release);
        }
    }

    fn run_refresh(&self, volume: &Arc<Volume>) {
        let drive = volume.live.drive();
        let is_eligible = || {
            (self.eligibility)()
                .iter()
                .any(|allowed| allowed.drive == drive && allowed.identity == volume.identity)
        };
        let outcome = volume.live.refresh((self.clock)(), &is_eligible);
        if outcome == Refreshed::NotEligible {
            let mut state = self.lock();
            if matches!(state.slots.get(&drive), Some(Slot::Ready(current)) if Arc::ptr_eq(current, volume))
            {
                state.slots.remove(&drive);
            }
        }
        volume
            .last_refresh_ms
            .store((self.clock)(), Ordering::Release);
        volume.is_refreshing.store(false, Ordering::Release);
        *volume.finished.lock().unwrap_or_else(|e| e.into_inner()) += 1;
        volume.finished_signal.notify_all();
    }
}
