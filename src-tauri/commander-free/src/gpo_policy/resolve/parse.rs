// SPDX-License-Identifier: AGPL-3.0-or-later
// src-tauri/commander-free/src/gpo_policy/resolve/parse.rs
//
// Turns one source's raw registry values into policies and locks. Moved out of resolve.rs
// unchanged.

use super::super::model::{
    find_policy, is_valid_setting_path, Effect, Forced, Kind, LOCKED_SETTINGS_SUBKEY,
};
use super::super::reader::RawValue;
use super::{PathLock, SourceLocks};
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};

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
