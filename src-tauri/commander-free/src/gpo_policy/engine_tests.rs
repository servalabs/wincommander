// SPDX-License-Identifier: AGPL-3.0-or-later
// Pure tests for the policy engine. The registry is an in-memory fake and the
// clock is a counter: nothing here reads or writes the real registry.

use super::engine::{Clock, PolicyEngine, FAILURE_RETRY_MS, SUCCESS_TTL_MS};
use super::model::{Kind, FIX_ALL_EXCLUSIONS_PATH, HIDDEN_ACTIONS_PATH, HIDDEN_PANELS_PATH, POLICIES};
use super::reader::{PolicyReader, PolicyRoot, RawValue, ReadError};
use super::resolve::{
    effective_value, locked_change_refusal, restore_forced_echoes, write_refusal, LockMode, LockSource,
    LockState,
};
use wincmd_rollout::{merge_policy, PolicyKind, PolicySource, POLICY_REGISTRY};
use serde_json::{json, Value};
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

type Values = Vec<(String, RawValue)>;

#[derive(Default)]
struct Hive {
    gp: Values,
    gp_list: Values,
    fleet: Values,
    fleet_list: Values,
    fail: bool,
    panic_next: bool,
    reads: u32,
}

#[derive(Clone, Default)]
struct Fake(Arc<Mutex<Hive>>);

impl PolicyReader for Fake {
    fn read_values(&self, root: PolicyRoot, list: bool) -> Result<Values, ReadError> {
        let mut h = self.0.lock().unwrap();
        h.reads += 1;
        if h.panic_next {
            h.panic_next = false;
            drop(h);
            panic!("reader blew up");
        }
        if h.fail {
            return Err(ReadError("access denied".into()));
        }
        Ok(match (root, list) {
            (PolicyRoot::GroupPolicy, false) => h.gp.clone(),
            (PolicyRoot::GroupPolicy, true) => h.gp_list.clone(),
            (PolicyRoot::Fleet, false) => h.fleet.clone(),
            (PolicyRoot::Fleet, true) => h.fleet_list.clone(),
        })
    }
}

#[derive(Clone, Default)]
struct Tick(Arc<AtomicU64>);

impl Tick {
    fn advance(&self, ms: u64) {
        self.0.fetch_add(ms, Ordering::SeqCst);
    }
}

impl Clock for Tick {
    fn now_ms(&self) -> u64 {
        self.0.load(Ordering::SeqCst)
    }
}

struct Rig {
    hive: Fake,
    clock: Tick,
    engine: PolicyEngine<Fake, Tick>,
}

fn rig() -> Rig {
    let hive = Fake::default();
    let clock = Tick::default();
    let engine = PolicyEngine::new(hive.clone(), clock.clone());
    Rig { hive, clock, engine }
}

fn dw(name: &str, v: u32) -> (String, RawValue) {
    (name.to_string(), RawValue::Dword(v))
}
fn sz(name: &str, v: &str) -> (String, RawValue) {
    (name.to_string(), RawValue::Str(v.to_string()))
}

impl Rig {
    fn set(&self, f: impl FnOnce(&mut Hive)) {
        f(&mut self.hive.0.lock().unwrap());
        self.clock.advance(SUCCESS_TTL_MS + 1);
    }
}

fn assert_free(s: &LockState) {
    assert!(!s.locked && s.confirmed && s.source == LockSource::None && s.value.is_none(), "{s:?}");
}

mod catalogue;
mod changes;
mod contract;
mod locks;
mod refresh;
