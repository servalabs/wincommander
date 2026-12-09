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

use super::model::{
    find_policy, is_valid_setting_path, path_covers, Effect, Forced, Kind, LOCKED_SETTINGS_SUBKEY,
};
use wincmd_rollout::{EffectiveEntry, EffectivePolicy, PolicySource};
use super::reader::RawValue;
use serde::Serialize;
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};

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

/// Contract validation (`wincmd_rollout::normalise`): flags and counts must be
/// REG_DWORD, text must be a string. `None` = invalid.
fn normalise(kind: Kind, raw: &RawValue) -> Option<Value> {
    match (kind, raw) {
        (Kind::Flag, RawValue::Dword(n)) => Some(Value::Bool(*n != 0)),
        (Kind::Count { min, max }, RawValue::Dword(n)) => {
            (*n >= min && *n <= max).then(|| Value::from(*n))
        }
        (Kind::Text { max_len }, RawValue::Str(s)) => {
            let t = s.trim();
            (t.chars().count() <= max_len).then(|| Value::String(t.to_string()))
        }
        _ => None,
    }
}

/// Parse the data of a LockedSettings entry: "true"/"false"/"1"/"0" become
/// booleans, any other non-empty string stays a string.
fn parse_list_value(raw: &RawValue) -> Option<Value> {
    match raw {
        RawValue::Dword(n) => Some(Value::Bool(*n != 0)),
        RawValue::Str(s) => {
            let t = s.trim();
            match t.to_ascii_lowercase().as_str() {
                "" => None,
                "1" | "true" => Some(Value::Bool(true)),
                "0" | "false" => Some(Value::Bool(false)),
                _ => Some(Value::String(t.to_string())),
            }
        }
        RawValue::Unsupported => None,
    }
}

fn merge_require(locks: &mut BTreeMap<String, PathLock>, path: &str, items: &[&str], policy: &str) {
    match locks.get_mut(path) {
        Some(PathLock::Require { items: have, .. }) => {
            for item in items {
                if !have.iter().any(|h| h == item) {
                    have.push((*item).to_string());
                }
            }
        }
        _ => {
            locks.insert(
                path.to_string(),
                PathLock::Require {
                    items: items.iter().map(|s| (*s).to_string()).collect(),
                    policy: policy.to_string(),
                },
            );
        }
    }
}

/// Turn one source's raw values into policies and locks. `named` are the
/// values directly under the policy key; `list` are the entries under
/// LockedSettings (Group Policy only; pass `&[]` for Fleet); `masked` are the
/// policy names a higher-priority source already set; `fleet` applies the
/// `fleet_settable` rule.
pub fn parse_source(
    named: &[(String, RawValue)],
    list: &[(String, RawValue)],
    masked: &BTreeSet<String>,
    fleet: bool,
) -> SourceLocks {
    let mut out = SourceLocks::default();

    for (name, raw) in named {
        let Some(def) = find_policy(name) else { continue };
        if masked.contains(def.name) || (fleet && !def.fleet_settable) {
            continue;
        }
        let Some(value) = normalise(def.kind, raw) else {
            // A blank string is just "not configured".
            if !matches!(raw, RawValue::Str(s) if s.trim().is_empty()) {
                out.malformed.push(def.name.to_string());
                out.defined.insert(def.name.to_string());
            }
            continue;
        };
        if matches!(def.kind, Kind::Text { .. }) && value.as_str() == Some("") {
            continue;
        }
        if def.name == "ManagedBannerText" {
            out.banner = value.as_str().map(str::to_string);
        }
        out.defined.insert(def.name.to_string());
        out.policies.insert(def.name.to_string(), value.clone());

        if value != Value::Bool(true) && !matches!(def.kind, Kind::Text { .. }) {
            continue; // 0 and counts are values, not locks on settings
        }
        for effect in def.effects {
            match *effect {
                Effect::Set { path, value: forced } => {
                    let v = match forced {
                        Forced::Bool(b) => Value::Bool(b),
                        Forced::Str(s) => Value::String(s.to_string()),
                        Forced::FromPolicy => value.clone(),
                    };
                    out.locks.insert(
                        path.to_string(),
                        PathLock::Set {
                            value: v,
                            policy: def.name.to_string(),
                        },
                    );
                }
                Effect::Require { path, items } => {
                    merge_require(&mut out.locks, path, items, def.name);
                }
            }
        }
    }

    for (path, raw) in list {
        if !is_valid_setting_path(path) || out.locks.contains_key(path.as_str()) {
            // Unusable names are ignored; a named policy on the same path wins.
            continue;
        }
        match parse_list_value(raw) {
            Some(value) => {
                out.locks.insert(
                    path.clone(),
                    PathLock::Set {
                        value,
                        policy: LOCKED_SETTINGS_SUBKEY.to_string(),
                    },
                );
            }
            None => out
                .malformed
                .push(format!("{LOCKED_SETTINGS_SUBKEY}\\{path}")),
        }
    }

    out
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

/// Error text for a refused write, or `None` when the write may go ahead.
/// `current`/`proposed` let a whole-document save pass through fields it does
/// not change; pass `None` for both to refuse unconditionally.
pub fn write_refusal(
    path: &str,
    state: &LockState,
    current: Option<&Value>,
    proposed: Option<&Value>,
) -> Option<String> {
    if let (Some(c), Some(p)) = (current, proposed) {
        if c == p {
            return None;
        }
    }
    if !state.confirmed {
        return Some(format!(
            "Can't confirm whether \"{path}\" is controlled by your organisation's policy right now, so the change was not saved. Try again in a moment."
        ));
    }
    match (state.locked, state.mode) {
        // Items are forced by the overlay; the user's own list stays editable.
        (true, Some(LockMode::RequireItems)) | (false, _) => None,
        (true, _) => {
            let policy = state.policy.as_deref().unwrap_or("policy");
            Some(match state.source {
                LockSource::Fleet => format!(
                    "\"{path}\" is managed by your Fleet administrator ({policy}) and can't be changed here."
                ),
                _ => format!(
                    "\"{path}\" is managed by Group Policy ({policy}) and can't be changed here. Ask your IT administrator."
                ),
            })
        }
    }
}

/// The contract view (`get_effective_policy`): every policy name set by Group
/// Policy, else by Fleet. A readable layer's last good read counts even when
/// the latest read failed; a layer that was never readable contributes nothing.
pub fn effective_policy(snapshot: &Snapshot) -> EffectivePolicy {
    fn locks(state: &SourceState) -> Option<&SourceLocks> {
        match state {
            SourceState::Ok(l) | SourceState::Stale(l) => Some(l),
            SourceState::Unreadable(_) => None,
        }
    }
    let mut out = EffectivePolicy::default();
    if let Some(gp) = locks(&snapshot.gp) {
        for (name, value) in &gp.policies {
            out.values.insert(
                name.clone(),
                EffectiveEntry { value: value.clone(), source: PolicySource::Group },
            );
            out.locked_by_group.push(name.clone());
        }
    }
    if let Some(fl) = locks(&snapshot.fleet) {
        for (name, value) in &fl.policies {
            if out.values.contains_key(name) {
                continue;
            }
            out.values.insert(
                name.clone(),
                EffectiveEntry { value: value.clone(), source: PolicySource::Fleet },
            );
            out.locked_by_fleet.push(name.clone());
        }
    }
    out
}

/// Look-through for "any policy is active or its state is doubtful": lets the
/// settings write path skip all work on an unmanaged PC.
pub fn needs_checking(snapshot: &Snapshot) -> bool {
    [&snapshot.gp, &snapshot.fleet].into_iter().any(|s| match s {
        SourceState::Ok(l) => !l.locks.is_empty(),
        SourceState::Stale(_) | SourceState::Unreadable(_) => true,
    })
}

fn at_path<'a>(doc: &'a Value, path: &str) -> Option<&'a Value> {
    path.split('.').try_fold(doc, |parent, part| parent.get(part))
}

/// Like `write_refusal`, but a value that did not change (including a path
/// absent from both documents) is not a write.
pub fn change_refusal(
    path: &str,
    state: &LockState,
    before: Option<&Value>,
    after: Option<&Value>,
) -> Option<String> {
    if before == after {
        return None;
    }
    write_refusal(path, state, None, None)
}

/// Check a whole settings change (`before` -> `after`, both full settings
/// documents) against every setting policy locks. When policy state is
/// doubtful (a source unreadable or stale) every catalogue setting is checked.
pub fn locked_change_refusal(snapshot: &Snapshot, before: &Value, after: &Value) -> Option<String> {
    let mut paths: BTreeSet<String> = BTreeSet::new();
    let mut doubtful = false;
    for state in [&snapshot.gp, &snapshot.fleet] {
        match state {
            SourceState::Ok(l) => paths.extend(l.locks.keys().cloned()),
            SourceState::Stale(l) => {
                doubtful = true;
                paths.extend(l.locks.keys().cloned());
            }
            SourceState::Unreadable(_) => doubtful = true,
        }
    }
    if doubtful {
        for def in super::model::POLICIES {
            paths.extend(def.effects.iter().map(|e| e.path().to_string()));
        }
    }
    paths.into_iter().find_map(|path| {
        let state = lock_state(snapshot, &path);
        change_refusal(&path, &state, at_path(before, &path), at_path(after, &path))
    })
}

fn set_path(doc: &mut Value, path: &str, value: Option<Value>) {
    let mut parts: Vec<&str> = path.split('.').collect();
    let Some(last) = parts.pop() else { return };
    let Some(parent) = parts
        .into_iter()
        .try_fold(doc, |node, part| node.get_mut(part))
    else {
        return;
    };
    if let Some(obj) = parent.as_object_mut() {
        match value {
            Some(v) => {
                obj.insert(last.to_string(), v);
            }
            None => {
                obj.remove(last);
            }
        }
    }
}

/// A caller that echoes the forced value back (first-run wizard, a UI that
/// shows effective values) must not overwrite what the user has stored. For
/// every Replace-locked path where `after` carries exactly the forced value,
/// put the stored (`before`) value back, or remove the key if it was absent.
/// Returns true when anything was restored.
pub fn restore_forced_echoes(snapshot: &Snapshot, before: &Value, after: &mut Value) -> bool {
    let mut paths: BTreeSet<String> = BTreeSet::new();
    for state in [&snapshot.gp, &snapshot.fleet] {
        if let SourceState::Ok(l) | SourceState::Stale(l) = state {
            paths.extend(l.locks.keys().cloned());
        }
    }
    let mut restored = false;
    for path in paths {
        let state = lock_state(snapshot, &path);
        if state.mode != Some(LockMode::Replace) || state.value.is_none() {
            continue;
        }
        let stored = at_path(before, &path).cloned();
        if at_path(after, &path) == state.value.as_ref() && stored != state.value {
            set_path(after, &path, stored);
            restored = true;
        }
    }
    restored
}
