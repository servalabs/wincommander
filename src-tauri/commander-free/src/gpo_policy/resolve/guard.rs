// SPDX-License-Identifier: AGPL-3.0-or-later
// src-tauri/commander-free/src/gpo_policy/resolve/guard.rs
//
// Write guards over the resolved lock state: refusals for a locked setting, the contract view of
// the effective policy, and echo restoration. Moved out of resolve.rs unchanged.

use super::{lock_state, LockMode, LockSource, LockState, Snapshot, SourceLocks, SourceState};
use serde_json::Value;
use std::collections::BTreeSet;
use wincmd_rollout::{EffectiveEntry, EffectivePolicy, PolicySource};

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
        for def in super::super::model::POLICIES {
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
