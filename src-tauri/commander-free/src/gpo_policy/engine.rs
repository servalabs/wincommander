// SPDX-License-Identifier: AGPL-3.0-or-later
// src-tauri/commander-free/src/gpo_policy/engine.rs
//
// Cached policy snapshot. Reads are cheap: the registry is re-read at most
// once per TTL, and a failed read is retried sooner but never cached as
// "unlocked". The reader and clock are injected so tests use neither the real
// registry nor real time.

use super::reader::{PolicyReader, PolicyRoot, RawValue, ReadError};
use super::resolve::{
    effective_policy, lock_state, needs_checking, parse_source, LockState, Snapshot, SourceLocks,
    SourceState,
};
use wincmd_rollout::EffectivePolicy;
use std::collections::BTreeSet;
use std::sync::{Arc, Mutex};

/// A fresh read is reused this long (the contract's "at most every 60 s").
/// Settings writes call `invalidate()` first, so a write always sees the
/// current policy.
pub const SUCCESS_TTL_MS: u64 = 60_000;
/// After a failed read, try again this soon.
pub const FAILURE_RETRY_MS: u64 = 1_000;

pub trait Clock: Send + Sync {
    fn now_ms(&self) -> u64;
}

pub struct SystemClock {
    start: std::time::Instant,
}

impl SystemClock {
    pub fn new() -> Self {
        Self {
            start: std::time::Instant::now(),
        }
    }
}

impl Clock for SystemClock {
    fn now_ms(&self) -> u64 {
        self.start.elapsed().as_millis() as u64
    }
}

struct Cached {
    snapshot: Arc<Snapshot>,
    read_at_ms: u64,
    healthy: bool,
}

pub struct PolicyEngine<R: PolicyReader, C: Clock> {
    reader: R,
    clock: C,
    cache: Mutex<Option<Cached>>,
}

type RawPair = (Vec<(String, RawValue)>, Vec<(String, RawValue)>);

impl<R: PolicyReader, C: Clock> PolicyEngine<R, C> {
    pub fn new(reader: R, clock: C) -> Self {
        Self {
            reader,
            clock,
            cache: Mutex::new(None),
        }
    }

    /// Fleet has no LockedSettings list: that subkey is a Group Policy feature.
    fn read_root(&self, root: PolicyRoot) -> Result<RawPair, ReadError> {
        let list = match root {
            PolicyRoot::GroupPolicy => self.reader.read_values(root, true)?,
            PolicyRoot::Fleet => Vec::new(),
        };
        Ok((self.reader.read_values(root, false)?, list))
    }

    fn build(&self, previous: Option<&Snapshot>) -> (Snapshot, bool) {
        let gp_raw = self.read_root(PolicyRoot::GroupPolicy);
        let fleet_raw = self.read_root(PolicyRoot::Fleet);

        let mut masked = BTreeSet::new();
        let gp = match gp_raw {
            Ok((named, list)) => {
                let locks = parse_source(&named, &list, &BTreeSet::new(), false);
                // Every name Group Policy defines is closed to Fleet, usable or not.
                masked = locks.policies.keys().chain(locks.defined.iter()).cloned().collect();
                warn_about_unusable(previous.map(|p| &p.gp), &locks);
                SourceState::Ok(locks)
            }
            Err(e) => degrade(previous.map(|p| &p.gp), e),
        };
        let fleet = match fleet_raw {
            Ok((named, list)) => SourceState::Ok(parse_source(&named, &list, &masked, true)),
            Err(e) => degrade(previous.map(|p| &p.fleet), e),
        };
        let healthy = matches!(gp, SourceState::Ok(_)) && matches!(fleet, SourceState::Ok(_));
        (Snapshot { gp, fleet }, healthy)
    }

    /// Current snapshot, re-read when the cached one is older than its TTL.
    pub fn snapshot(&self) -> Arc<Snapshot> {
        // A poisoned lock only means another thread panicked mid-refresh; the
        // cache is replaced wholesale, so the contents are still coherent.
        let mut guard = self.cache.lock().unwrap_or_else(|p| p.into_inner());
        let now = self.clock.now_ms();
        if let Some(c) = guard.as_ref() {
            let ttl = if c.healthy { SUCCESS_TTL_MS } else { FAILURE_RETRY_MS };
            if now.saturating_sub(c.read_at_ms) < ttl {
                return Arc::clone(&c.snapshot);
            }
        }
        let (snap, healthy) = self.build(guard.as_ref().map(|c| c.snapshot.as_ref()));
        let snap = Arc::new(snap);
        *guard = Some(Cached {
            snapshot: Arc::clone(&snap),
            read_at_ms: now,
            healthy,
        });
        snap
    }

    /// Drop the cache so the next call re-reads (after a known policy change).
    pub fn invalidate(&self) {
        *self.cache.lock().unwrap_or_else(|p| p.into_inner()) = None;
    }

    pub fn lock_state(&self, path: &str) -> LockState {
        lock_state(&self.snapshot(), path)
    }

    pub fn effective_policy(&self) -> EffectivePolicy {
        effective_policy(&self.snapshot())
    }

    /// True when any policy is active or policy state is doubtful.
    pub fn needs_checking(&self) -> bool {
        needs_checking(&self.snapshot())
    }

    pub fn banner_text(&self) -> Option<String> {
        match &self.snapshot().gp {
            SourceState::Ok(l) | SourceState::Stale(l) => l.banner.clone(),
            SourceState::Unreadable(_) => None,
        }
    }
}

/// Tells the administrator (once per change, not once per refresh) that Group Policy holds a value
/// the product cannot use. It is not enforced, and Fleet may not fill the name either.
fn warn_about_unusable(previous: Option<&SourceState>, now: &SourceLocks) {
    let before = match previous {
        Some(SourceState::Ok(l)) | Some(SourceState::Stale(l)) => Some(&l.malformed),
        _ => None,
    };
    if !now.malformed.is_empty() && before != Some(&now.malformed) {
        eprintln!(
            "[Policy] Group Policy value(s) with the wrong type or range were not applied and Fleet may not override them: {}",
            now.malformed.join(", ")
        );
    }
}

/// A failed read keeps the last good locks (stale) so a transient error never
/// silently releases a lock.
fn degrade(previous: Option<&SourceState>, err: ReadError) -> SourceState {
    match previous {
        Some(SourceState::Ok(l)) | Some(SourceState::Stale(l)) => SourceState::Stale(SourceLocks::clone(l)),
        _ => SourceState::Unreadable(err.0),
    }
}
