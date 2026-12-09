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
    /// False when policy state could not be determined for this setting (an
    /// unreadable key or a malformed policy value). Callers must not treat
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
    pub locks: BTreeMap<String, PathLock>,
    /// Paths whose policy value was present but unusable.
    pub uncertain: BTreeSet<String>,
    /// Names of malformed values, for diagnostics.
    pub malformed: Vec<String>,
    pub banner: Option<String>,
    pub managed: bool,
    /// Policies this source has set to any non-empty value, including 0. Group
    /// Policy's set names mask the same names in the Fleet source ("GP wins if
    /// set"), so an admin can pin a policy to "not enforced" against Fleet.
    pub set_policies: BTreeSet<String>,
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

fn parse_flag(raw: &RawValue) -> Option<bool> {
    match raw {
        RawValue::Dword(n) => Some(*n != 0),
        RawValue::Str(s) => match s.trim().to_ascii_lowercase().as_str() {
            "1" | "true" => Some(true),
            "0" | "false" => Some(false),
            _ => None,
        },
        RawValue::Unsupported => None,
    }
}

fn parse_url(raw: &RawValue, max_len: usize) -> Result<Option<String>, ()> {
    let RawValue::Str(s) = raw else { return Err(()) };
    let s = s.trim();
    if s.is_empty() {
        return Ok(None);
    }
    let https = s.len() > 8 && s[..8].eq_ignore_ascii_case("https://");
    if !https || s.len() > max_len || s.chars().any(|c| c.is_whitespace() || c.is_control()) {
        return Err(());
    }
    Ok(Some(s.to_string()))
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

/// Turn one source's raw values into locks. `named` are the values directly
/// under the policy key; `list` are the entries under LockedSettings;
/// `masked` are policy names a higher-priority source already set.
pub fn parse_source(
    named: &[(String, RawValue)],
    list: &[(String, RawValue)],
    masked: &BTreeSet<String>,
) -> SourceLocks {
    let mut out = SourceLocks::default();

    for (name, raw) in named {
        let Some(def) = find_policy(name) else { continue };
        let policy = def.name;
        if masked.contains(policy) {
            continue;
        }
        let blank = matches!(raw, RawValue::Str(s) if s.trim().is_empty());
        if !blank && !matches!(def.kind, Kind::Text { .. }) {
            out.set_policies.insert(policy.to_string());
        }
        let mark_malformed = |out: &mut SourceLocks| {
            out.malformed.push(policy.to_string());
            for e in def.effects {
                out.uncertain.insert(e.path().to_string());
            }
        };

        let forced_text: Option<String> = match def.kind {
            Kind::Flag if blank => continue,
            Kind::Flag => match parse_flag(raw) {
                Some(true) => None,
                Some(false) => continue,
                None => {
                    mark_malformed(&mut out);
                    continue;
                }
            },
            Kind::Url { max_len } => match parse_url(raw, max_len) {
                Ok(Some(url)) => Some(url),
                Ok(None) => continue,
                Err(()) => {
                    mark_malformed(&mut out);
                    continue;
                }
            },
            Kind::Text { max_len } => {
                match raw {
                    RawValue::Str(s) if s.trim().chars().count() <= max_len => {
                        let t = s.trim();
                        if !t.is_empty() {
                            out.banner = Some(t.to_string());
                            out.managed = true;
                        }
                    }
                    _ => out.malformed.push(policy.to_string()),
                }
                continue;
            }
        };

        out.managed = true;
        for effect in def.effects {
            match *effect {
                Effect::Set { path, value } => {
                    let v = match value {
                        Forced::Bool(b) => Value::Bool(b),
                        Forced::Str(s) => Value::String(s.to_string()),
                        Forced::FromPolicy => match &forced_text {
                            Some(t) => Value::String(t.clone()),
                            None => continue,
                        },
                    };
                    out.locks.insert(
                        path.to_string(),
                        PathLock::Set {
                            value: v,
                            policy: policy.to_string(),
                        },
                    );
                }
                Effect::Require { path, items } => {
                    merge_require(&mut out.locks, path, items, policy);
                }
            }
        }
    }

    for (path, raw) in list {
        if !is_valid_setting_path(path) {
            continue;
        }
        if out.locks.contains_key(path.as_str()) {
            // A named policy that locks the same setting takes priority.
            continue;
        }
        match parse_list_value(raw) {
            Some(value) => {
                out.managed = true;
                out.locks.insert(
                    path.clone(),
                    PathLock::Set {
                        value,
                        policy: LOCKED_SETTINGS_SUBKEY.to_string(),
                    },
                );
            }
            None => {
                out.malformed.push(format!("{LOCKED_SETTINGS_SUBKEY}\\{path}"));
                out.uncertain.insert(path.clone());
            }
        }
    }

    out
}

enum Lookup<'a> {
    Locked(&'a PathLock, bool /* exact path */),
    Uncertain,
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
    if locks.uncertain.iter().any(|u| path_covers(u, path)) {
        return Lookup::Uncertain;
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
        (Lookup::Uncertain, _) => LockState::unconfirmed(LockSource::GroupPolicy),
        (Lookup::Unknown, _) => LockState::unconfirmed(LockSource::None),
        (Lookup::Free, Lookup::Locked(l, exact)) => locked(LockSource::Fleet, l, exact),
        (Lookup::Free, Lookup::Uncertain) => LockState::unconfirmed(LockSource::Fleet),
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
