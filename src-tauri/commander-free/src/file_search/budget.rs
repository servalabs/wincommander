// SPDX-License-Identifier: AGPL-3.0-or-later
//! One on-disk budget for the ordinary content index and every private-volume index.
use crate::settings::FileSearchSettings;
use std::collections::HashMap;
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};
use wincmd_search::{budget_state_for, index_dir_bytes, limits, types::BudgetState, IndexBudget};

const MAIN_SIZE_TTL: Duration = Duration::from_secs(2);

fn cap_cell() -> &'static Arc<AtomicU64> {
    static CAP: OnceLock<Arc<AtomicU64>> = OnceLock::new();
    CAP.get_or_init(|| Arc::new(AtomicU64::new(limits::DEFAULT_MAX_INDEX_BYTES)))
}

fn private_sizes() -> &'static Mutex<HashMap<String, u64>> {
    static SIZES: OnceLock<Mutex<HashMap<String, u64>>> = OnceLock::new();
    SIZES.get_or_init(Default::default)
}

/// Apply the user's (clamped) budget; running engines read it on their next check.
pub(super) fn apply_settings(fs: &FileSearchSettings) {
    cap_cell().store(limits::clamp_max_index_bytes(fs.max_index_bytes), Ordering::Relaxed);
    ack_cell().store(fs.index_cap_ack_bytes, Ordering::Relaxed);
}

pub(super) fn cap() -> u64 {
    cap_cell().load(Ordering::Relaxed)
}

fn ack_cell() -> &'static AtomicU64 {
    static ACK: AtomicU64 = AtomicU64::new(0);
    &ACK
}

/// What the status panel shows. The engine only knows ok/near/full; "paused" is full with
/// no decision from the user about this budget yet, so the app asks instead of sitting silent.
pub(super) fn presented_state(state: BudgetState) -> BudgetState {
    if state == BudgetState::Full && ack_cell().load(Ordering::Relaxed) != cap() {
        BudgetState::Paused
    } else {
        state
    }
}

/// True once the index has real room again (below the near mark): the next fill-up must ask again.
pub(super) fn ack_should_clear(state: BudgetState) -> bool {
    state == BudgetState::Ok && ack_cell().load(Ordering::Relaxed) != 0
}

pub(super) fn forget_ack() {
    ack_cell().store(0, Ordering::Relaxed);
}

/// Remember how large a private index is; its volume may be unmounted later.
pub(super) fn record_private_size(volume_identity: &str, index_dir: &Path) {
    let bytes = index_dir_bytes(index_dir);
    if let Ok(mut sizes) = private_sizes().lock() {
        sizes.insert(volume_identity.to_string(), bytes);
    }
}

pub(super) fn private_size(volume_identity: &str) -> u64 {
    private_sizes().lock().ok().and_then(|s| s.get(volume_identity).copied()).unwrap_or(0)
}

fn private_total_except(skip: Option<&str>) -> u64 {
    private_sizes()
        .lock()
        .map(|sizes| sizes.iter().filter(|(k, _)| Some(k.as_str()) != skip).map(|(_, v)| *v).sum())
        .unwrap_or(0)
}

fn main_size() -> u64 {
    static CACHE: Mutex<Option<(Instant, u64)>> = Mutex::new(None);
    let Ok(mut cache) = CACHE.lock() else { return 0 };
    if let Some((at, bytes)) = *cache {
        if at.elapsed() < MAIN_SIZE_TTL {
            return bytes;
        }
    }
    let bytes = super::fts_index_dir().map(|dir| index_dir_bytes(&dir)).unwrap_or(0);
    *cache = Some((Instant::now(), bytes));
    bytes
}

/// Growth the index volume can still take before the free-space reserve (the larger of
/// 5 GiB and 5% of the volume) is touched; unlimited when the volume cannot be read.
pub(super) fn room_from(free: u64, total: u64) -> u64 {
    if total == 0 {
        u64::MAX
    } else {
        free.saturating_sub(limits::free_space_reserve(total))
    }
}

fn disk_room() -> u64 {
    static CACHE: Mutex<Option<(Instant, u64)>> = Mutex::new(None);
    let Ok(mut cache) = CACHE.lock() else { return u64::MAX };
    if let Some((at, room)) = *cache {
        if at.elapsed() < MAIN_SIZE_TTL {
            return room;
        }
    }
    let room = super::fts_index_dir()
        .ok()
        .and_then(|dir| dir.ancestors().find(|p| p.exists()).map(Path::to_path_buf))
        .map(|dir| {
            let (free, total) = crate::disk_analyzer::drive_free_and_total(&dir);
            room_from(free, total)
        })
        .unwrap_or(u64::MAX);
    *cache = Some((Instant::now(), room));
    room
}

/// Budget for the ordinary index: the private indexes count against it.
pub(super) fn main_budget() -> IndexBudget {
    IndexBudget {
        max_total_bytes: Arc::clone(cap_cell()),
        other_used_bytes: Some(Arc::new(|| private_total_except(None))),
        disk_room_bytes: Some(Arc::new(disk_room)),
        max_docs_total: 0,
        max_docs_per_root: 0,
    }
}

/// Budget for one private index: the ordinary index and the other privates count against it.
pub(super) fn private_budget(volume_identity: &str) -> IndexBudget {
    let key = volume_identity.to_string();
    IndexBudget {
        max_total_bytes: Arc::clone(cap_cell()),
        other_used_bytes: Some(Arc::new(move || main_size() + private_total_except(Some(&key)))),
        disk_room_bytes: None,
        max_docs_total: 0,
        max_docs_per_root: 0,
    }
}

/// Whole-machine view for the status panel: the engine's own state or the summed one, whichever is worse.
pub(super) fn combined_state(ordinary_bytes: u64, engine_state: BudgetState) -> BudgetState {
    let total = ordinary_bytes + private_total_except(None);
    budget_state_for(total, cap()).max(engine_state)
}
