// SPDX-License-Identifier: AGPL-3.0-or-later
// src-tauri/commander-free/src/gpo_policy/resolve.rs
//
// Pure resolution logic: raw registry values -> per-source locks -> the lock
// state of one setting. No I/O, no clock, no globals.
//
// Precedence for a setting: Group Policy, else Fleet, else the user's own
// value. Fleet can never override Group Policy. A lock is an OVERLAY: the
// user's stored value is never read-modified-written here, so removing the
// policy hands the user their own value back.

use super::model::path_covers;
use serde::Serialize;
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};

mod guard;
mod parse;
pub use guard::{
    change_refusal, effective_policy, locked_change_refusal, needs_checking, restore_forced_echoes,
    write_refusal,
};
pub use parse::parse_source;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum LockSource {
    GroupPolicy,
    Fleet,
    None,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum LockMode {
    /// The setting's value is replaced by `value`.
    Replace,
    /// `value` is a list of items forced into the user's own list.
    RequireItems,
    /// An ancestor path is locked; the whole subtree is read-only.
    Subtree,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LockState {
    pub locked: bool,
    /// False when policy state could not be determined for this setting (the
    /// policy key could not be read). Callers must not treat
    /// `locked: false, confirmed: false` as "free to change".
    pub confirmed: bool,
    pub source: LockSource,
    pub mode: Option<LockMode>,
    pub value: Option<Value>,
    /// Registry value name of the policy that locks the setting.
    pub policy: Option<String>,
}

impl LockState {
    fn free() -> Self {
        Self {
            locked: false,
            confirmed: true,
            source: LockSource::None,
            mode: None,
            value: None,
            policy: None,
        }
    }

    fn unconfirmed(source: LockSource) -> Self {
        Self {
            confirmed: false,
            source,
            ..Self::free()
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum PathLock {
    Set { value: Value, policy: String },
    Require { items: Vec<String>, policy: String },
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct SourceLocks {
    /// Valid set policy values by name (a flag at 0 is present, as false).
    pub policies: BTreeMap<String, Value>,
    /// Setting paths locked by those policies and by LockedSettings entries.
    pub locks: BTreeMap<String, PathLock>,
    /// Names of values that were present but unusable. Such a value is not
    /// enforced ("not set" for this layer), and for Group Policy it also closes the
    /// name to Fleet (see `defined`).
    pub malformed: Vec<String>,
    /// Policy names this source DEFINES, usable or not (a blank string is "not configured" and
    /// does not count). Group Policy's set closes those names to Fleet: a wrong-typed or
    /// out-of-range Group Policy value enforces nothing, but Fleet must never fill the gap.
    pub defined: BTreeSet<String>,
    pub banner: Option<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum SourceState {
    Ok(SourceLocks),
    /// The last read failed; this is the last good read. Its locks still
    /// apply, but a path it does not lock cannot be called free.
    Stale(SourceLocks),
    Unreadable(String),
}

#[derive(Debug, Clone, PartialEq)]
pub struct Snapshot {
    pub gp: SourceState,
    pub fleet: SourceState,
}

enum Lookup<'a> {
    Locked(&'a PathLock, bool /* exact path */),
    Free,
    Unknown,
}

fn lookup<'a>(state: &'a SourceState, path: &str) -> Lookup<'a> {
    let (locks, fresh) = match state {
        SourceState::Ok(l) => (l, true),
        SourceState::Stale(l) => (l, false),
        SourceState::Unreadable(_) => return Lookup::Unknown,
    };
    if let Some(l) = locks.locks.get(path) {
        return Lookup::Locked(l, true);
    }
    // Longest ancestor lock covers the subtree.
    if let Some((_, l)) = locks
        .locks
        .iter()
        .filter(|(lock_path, _)| path_covers(lock_path, path))
        .max_by_key(|(lock_path, _)| lock_path.len())
    {
        return Lookup::Locked(l, false);
    }
    if fresh {
        Lookup::Free
    } else {
        Lookup::Unknown
    }
}

fn locked(source: LockSource, lock: &PathLock, exact: bool) -> LockState {
    let (mode, value, policy) = match lock {
        PathLock::Set { value, policy } if exact => {
            (LockMode::Replace, Some(value.clone()), policy)
        }
        PathLock::Set { policy, .. } => (LockMode::Subtree, None, policy),
        PathLock::Require { items, policy } => (
            LockMode::RequireItems,
            Some(Value::Array(items.iter().cloned().map(Value::String).collect())),
            policy,
        ),
    };
    LockState {
        locked: true,
        confirmed: true,
        source,
        mode: Some(mode),
        value,
        policy: Some(policy.clone()),
    }
}

/// Resolve the lock state of `path`: Group Policy, then Fleet, else free.
pub fn lock_state(snapshot: &Snapshot, path: &str) -> LockState {
    let gp = lookup(&snapshot.gp, path);
    let fleet = lookup(&snapshot.fleet, path);

    match (gp, fleet) {
        (Lookup::Locked(PathLock::Require { items: gp_items, policy }, true), Lookup::Locked(PathLock::Require { items: fleet_items, .. }, true)) => {
            let mut items = gp_items.clone();
            for i in fleet_items {
                if !items.contains(i) {
                    items.push(i.clone());
                }
            }
            locked(
                LockSource::GroupPolicy,
                &PathLock::Require { items, policy: policy.clone() },
                true,
            )
        }
        (Lookup::Locked(l, exact), _) => locked(LockSource::GroupPolicy, l, exact),
        (Lookup::Unknown, _) => LockState::unconfirmed(LockSource::None),
        (Lookup::Free, Lookup::Locked(l, exact)) => locked(LockSource::Fleet, l, exact),
        (Lookup::Free, Lookup::Unknown) => LockState::unconfirmed(LockSource::None),
        (Lookup::Free, Lookup::Free) => LockState::free(),
    }
}

/// The value a setting resolves to: the policy overlay if locked, else the
/// user's own value. Never mutates or persists anything.
pub fn effective_value(state: &LockState, user: Option<&Value>) -> Option<Value> {
    match (state.locked, state.mode) {
        (true, Some(LockMode::Replace)) => state.value.clone(),
        (true, Some(LockMode::RequireItems)) => {
            let mut items: Vec<Value> = match user {
                Some(Value::Array(a)) => a.clone(),
                _ => Vec::new(),
            };
            if let Some(Value::Array(required)) = &state.value {
                for r in required {
                    if !items.contains(r) {
                        items.push(r.clone());
                    }
                }
            }
            Some(Value::Array(items))
        }
        _ => user.cloned(),
    }
}
