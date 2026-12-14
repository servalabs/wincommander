// SPDX-License-Identifier: AGPL-3.0-or-later
// src-tauri/commander-free/src/gpo_policy/report.rs
//
// `wincommander-free.exe --policy-report`: what the policy engine sees on this PC, as JSON, with no
// window and no administrator rights. Read-only: it only reads the two policy keys and the lock
// tables derived from them. It answers, per policy name, what is in the registry, which source
// wins, and what that does; plus the locked settings, the derived staff profile and the pages
// policy hides. The same code the app runs decides every answer; nothing here is a second opinion.

use super::engine::{PolicyEngine, SystemClock};
use super::model::{Kind, FLEET_KEY, GP_KEY, LOCKED_SETTINGS_SUBKEY, POLICIES};
use super::pages;
use super::reader::{PolicyReader, PolicyRoot, RawValue, RegistryReader};
use super::resolve::{effective_policy, lock_state, SourceLocks, SourceState};
use crate::rollout_admin::{
    admin_mode_allowed, admin_mode_applies, feature_decision, idle_minutes, is_managed_profile, policy_flag,
    HiddenFeature,
};
use serde_json::{json, Value};
use std::collections::BTreeSet;
use wincmd_rollout::PolicySource;

fn raw_json(raw: &RawValue) -> Value {
    match raw {
        RawValue::Dword(n) => json!({ "type": "REG_DWORD", "value": n }),
        RawValue::Str(s) => json!({ "type": "REG_SZ", "value": s }),
        RawValue::Unsupported => json!({ "type": "unsupported" }),
    }
}

fn find_raw<'a>(values: &'a [(String, RawValue)], name: &str) -> Option<&'a RawValue> {
    values.iter().find(|(n, _)| n.eq_ignore_ascii_case(name)).map(|(_, raw)| raw)
}

fn locks_of(state: &SourceState) -> Option<&SourceLocks> {
    match state {
        SourceState::Ok(l) | SourceState::Stale(l) => Some(l),
        SourceState::Unreadable(_) => None,
    }
}

fn source_label(state: &SourceState) -> Value {
    match state {
        SourceState::Ok(_) => json!("ok"),
        SourceState::Stale(_) => json!("stale (last read failed; the previous good read is shown)"),
        SourceState::Unreadable(why) => json!(format!("unreadable: {why}")),
    }
}

/// One source's verdict on one name, in plain words.
fn layer_status(raw: Option<&RawValue>, locks: Option<&SourceLocks>, name: &str, masked: bool, settable: bool) -> &'static str {
    let Some(raw) = raw else { return "absent" };
    if !settable {
        return "ignored (not a Fleet setting)";
    }
    if masked {
        return "closed by Group Policy";
    }
    let Some(locks) = locks else { return "unreadable" };
    if locks.policies.contains_key(name) {
        return "applies";
    }
    if locks.malformed.iter().any(|m| m == name) {
        return "invalid (wrong type or out of range; enforces nothing)";
    }
    if matches!(raw, RawValue::Str(s) if s.trim().is_empty()) {
        "blank (not configured)"
    } else {
        "ignored"
    }
}

fn kind_label(kind: Kind) -> &'static str {
    match kind {
        Kind::Flag => "flag (REG_DWORD, non-zero = on)",
        Kind::Count { .. } => "count (REG_DWORD)",
        Kind::Text { .. } => "text (REG_SZ)",
    }
}

/// The whole report, from any reader (tests inject a fake; `report()` reads the real registry).
pub fn report_with<R: PolicyReader + Clone>(reader: R) -> Value {
    let engine = PolicyEngine::new(reader.clone(), SystemClock::new());
    let snapshot = engine.snapshot();
    let effective = effective_policy(&snapshot);

    let gp_named: Vec<(String, RawValue)> = reader.read_values(PolicyRoot::GroupPolicy, false).unwrap_or_default();
    let gp_list: Vec<(String, RawValue)> = reader.read_values(PolicyRoot::GroupPolicy, true).unwrap_or_default();
    let fleet_named: Vec<(String, RawValue)> = reader.read_values(PolicyRoot::Fleet, false).unwrap_or_default();
    let gp_locks = locks_of(&snapshot.gp);
    let fleet_locks = locks_of(&snapshot.fleet);

    let mut policies = serde_json::Map::new();
    for def in POLICIES {
        let gp_raw = find_raw(&gp_named, def.name);
        let fleet_raw = find_raw(&fleet_named, def.name);
        let masked = gp_locks.is_some_and(|l| l.defined.contains(def.name));
        let entry = effective.values.get(def.name);
        policies.insert(
            def.name.to_string(),
            json!({
                "kind": kind_label(def.kind),
                "fleetSettable": def.fleet_settable,
                "groupPolicy": { "raw": gp_raw.map(raw_json), "status": layer_status(gp_raw, gp_locks, def.name, false, true) },
                "fleet": { "raw": fleet_raw.map(raw_json), "status": layer_status(fleet_raw, fleet_locks, def.name, masked, def.fleet_settable) },
                "effective": entry.map(|e| e.value.clone()),
                "source": match entry.map(|e| e.source) {
                    Some(PolicySource::Group) => "groupPolicy",
                    Some(PolicySource::Fleet) => "fleet",
                    None => "none",
                },
            }),
        );
    }

    // Every locked settings path, whichever policy (a named one or a LockedSettings entry) put it there.
    let paths: BTreeSet<String> = [&snapshot.gp, &snapshot.fleet]
        .into_iter()
        .filter_map(locks_of)
        .flat_map(|l| l.locks.keys().cloned())
        .collect();
    let locked_settings: Vec<Value> = paths
        .iter()
        .map(|path| {
            let mut state = serde_json::to_value(lock_state(&snapshot, path)).unwrap_or(Value::Null);
            state["path"] = json!(path);
            state
        })
        .collect();
    let list_entries: Vec<Value> = gp_list
        .iter()
        .map(|(path, raw)| json!({ "path": path, "raw": raw_json(raw) }))
        .collect();
    let mut malformed: Vec<String> = Vec::new();
    for locks in [gp_locks, fleet_locks].into_iter().flatten() {
        malformed.extend(locks.malformed.iter().cloned());
    }

    let managed = is_managed_profile(&effective);
    let hidden_list = pages::hidden_pages_setting(&effective);
    let active = |name: &str| policy_flag(&effective, name) == Some(true);
    let mut triggers: Vec<&str> = ["HideLockdown", "HideShred", "HideTraceWipes", "EnableMachineMode"]
        .into_iter()
        .filter(|name| active(name))
        .collect();
    if effective
        .values
        .get("UpdateSharePath")
        .and_then(|e| e.value.as_str())
        .is_some_and(|s| !s.trim().is_empty())
    {
        triggers.push("UpdateSharePath");
    }
    let dns_locked = effective
        .values
        .get("ForceSecureDNS")
        .and_then(|e| e.value.as_str())
        .is_some_and(|s| !s.trim().is_empty());
    let hidden_features: Vec<&str> = HiddenFeature::ALL
        .into_iter()
        .filter(|feature| feature_decision(&effective, *feature, false).is_err())
        .map(|feature| feature.policy_name())
        .collect();

    json!({
        "schema": 1,
        "generatedAtUnix": std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0),
        "keys": {
            "groupPolicy": format!("HKLM\\{GP_KEY}"),
            "fleet": format!("HKLM\\{FLEET_KEY}"),
            "lockedSettings": format!("HKLM\\{GP_KEY}\\{LOCKED_SETTINGS_SUBKEY}"),
        },
        "sources": { "groupPolicy": source_label(&snapshot.gp), "fleet": source_label(&snapshot.fleet) },
        "policies": policies,
        "lockedSettingsEntries": list_entries,
        "lockedSettings": locked_settings,
        "unusableEntries": malformed,
        "staffProfile": {
            "managed": managed,
            "triggers": triggers,
            "adminModeAllowed": admin_mode_allowed(&effective),
            "adminModeApplies": admin_mode_applies(&effective),
            "adminModeIdleMinutes": idle_minutes(&effective),
            "forcedPersona": managed || active("ForceCasualPersona"),
            "forcedInterface": managed || active("ForceGuidedInterface"),
            "tourSkipped": managed || active("SkipFirstRunTour"),
            "updatesManagedByIt": managed || active("UpdatesManagedByIT"),
        },
        "enforcedNetwork": {
            "wifiGuard": {
                "active": active("EnforceWifiGuard"),
                "effect": "Wi-Fi Guard counts as on and cannot be switched off in WinCommander; the stored switch is not rewritten.",
                "runsOnlyWhen": "the WinCommander window is running on this PC with a Pro licence; nothing runs without it",
            },
            "hostsBlocklists": super::network::hosts_report(&effective),
            "portBlocks": super::network::port_blocks_report(&effective),
            "secureDns": {
                "lockedSettings": dns_locked,
                "appliedToWindows": false,
                "note": "ForceSecureDNS locks WinCommander's DNS settings; it never changes Windows DNS.",
            },
        },
        "hiddenFeatures": hidden_features,
        "pages": {
            // Every install, policy or not, until the user shows them in Secret Settings; a saved choice wins.
            "hiddenByAppDefault": crate::settings::DEFAULT_PERMANENTLY_HIDDEN_PANELS,
            "hiddenForStaff": pages::hidden_panels(&effective, managed, false),
            "hiddenDuringAdministratorSession": pages::hidden_panels(&effective, false, true),
            "protected": pages::table().protected,
            "hiddenPagesList": {
                "hidden": hidden_list.hidden,
                "unknownIds": hidden_list.unknown,
                "protectedIdsIgnored": hidden_list.protected,
            },
            "note": "An administrator session (Unlock as administrator) reveals hidden pages and features; it never lifts a locked value.",
        },
    })
}

/// The report for this PC's real registry.
pub fn report() -> Value {
    report_with(RegistryReader)
}

/// `--policy-report [--out <file>]`: print the report (and write it to a file when asked). Exit 0.
pub fn run_cli(args: &[String]) -> i32 {
    let mut out: Option<&str> = None;
    let mut rest = args.iter();
    while let Some(arg) = rest.next() {
        match arg.as_str() {
            "--out" => match rest.next() {
                Some(path) => out = Some(path),
                None => {
                    eprintln!("wincommander --policy-report: --out needs a file path");
                    return 64;
                }
            },
            other => {
                eprintln!("wincommander --policy-report: unknown argument {other}");
                return 64;
            }
        }
    }
    let text = serde_json::to_string_pretty(&report()).unwrap_or_else(|_| "{}".to_string());
    if let Some(path) = out {
        if let Err(error) = std::fs::write(path, &text) {
            eprintln!("wincommander --policy-report: could not write {path}: {error}");
            return 74;
        }
    }
    use std::io::Write;
    let mut stdout = std::io::stdout().lock();
    let _ = writeln!(stdout, "{text}");
    let _ = stdout.flush();
    0
}

#[cfg(test)]
mod tests;
