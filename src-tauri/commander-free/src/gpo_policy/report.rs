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
mod tests {
    use super::super::reader::ReadError;
    use super::*;
    use std::sync::{Arc, Mutex};

    type Values = Vec<(String, RawValue)>;

    #[derive(Default)]
    struct Hive {
        gp: Values,
        gp_list: Values,
        fleet: Values,
        fail_gp: bool,
    }

    #[derive(Clone, Default)]
    struct Fake(Arc<Mutex<Hive>>);

    impl PolicyReader for Fake {
        fn read_values(&self, root: PolicyRoot, list: bool) -> Result<Values, ReadError> {
            let h = self.0.lock().unwrap();
            if h.fail_gp && root == PolicyRoot::GroupPolicy {
                return Err(ReadError("access denied".into()));
            }
            Ok(match (root, list) {
                (PolicyRoot::GroupPolicy, false) => h.gp.clone(),
                (PolicyRoot::GroupPolicy, true) => h.gp_list.clone(),
                (PolicyRoot::Fleet, false) => h.fleet.clone(),
                (PolicyRoot::Fleet, true) => Vec::new(),
            })
        }
    }

    fn dw(name: &str, v: u32) -> (String, RawValue) {
        (name.to_string(), RawValue::Dword(v))
    }
    fn sz(name: &str, v: &str) -> (String, RawValue) {
        (name.to_string(), RawValue::Str(v.to_string()))
    }
    fn fake(f: impl FnOnce(&mut Hive)) -> Fake {
        let fake = Fake::default();
        f(&mut fake.0.lock().unwrap());
        fake
    }

    #[test]
    fn an_unmanaged_pc_reports_nothing_set() {
        let r = report_with(Fake::default());
        assert_eq!(r["sources"]["groupPolicy"], json!("ok"));
        assert_eq!(r["staffProfile"]["managed"], json!(false));
        assert_eq!(r["hiddenFeatures"], json!([]));
        assert_eq!(r["pages"]["hiddenForStaff"], json!([]));
        assert_eq!(r["lockedSettings"], json!([]));
        assert_eq!(r["policies"]["HideShred"]["source"], json!("none"));
        assert_eq!(r["policies"]["HideShred"]["groupPolicy"]["status"], json!("absent"));
        // Every catalogue name is listed.
        assert_eq!(r["policies"].as_object().unwrap().len(), POLICIES.len());
    }

    #[test]
    fn the_report_shows_raw_value_source_and_the_staff_profile_for_group_policy_and_fleet() {
        let r = report_with(fake(|h| {
            h.gp = vec![dw("HideShred", 1), sz("ForceSecureDNS", " https://1.1.1.1/dns-query ")];
            h.fleet = vec![dw("HideShred", 0), dw("LockTelemetryOff", 1), dw("EnableMachineMode", 1)];
            h.gp_list = vec![sz("ideal.network.wifiGuard.enabled", "true")];
        }));
        let shred = &r["policies"]["HideShred"];
        assert_eq!(shred["effective"], json!(true));
        assert_eq!(shred["source"], json!("groupPolicy"));
        assert_eq!(shred["groupPolicy"]["raw"], json!({ "type": "REG_DWORD", "value": 1 }));
        assert_eq!(shred["fleet"]["status"], json!("closed by Group Policy"));
        assert_eq!(r["policies"]["LockTelemetryOff"]["source"], json!("fleet"));
        // A provisioning input in the Fleet key is ignored.
        assert_eq!(r["policies"]["EnableMachineMode"]["fleet"]["status"], json!("ignored (not a Fleet setting)"));
        assert_eq!(r["policies"]["EnableMachineMode"]["source"], json!("none"));
        // ForceSecureDNS is a text policy: the report must say its lock is in force (it once said false).
        assert_eq!(r["enforcedNetwork"]["secureDns"]["lockedSettings"], json!(true));
        assert_eq!(r["staffProfile"]["managed"], json!(true));
        assert_eq!(r["staffProfile"]["triggers"], json!(["HideShred"]));
        assert_eq!(r["hiddenFeatures"], json!(["HideShred"]));
        assert_eq!(r["pages"]["hiddenForStaff"], json!(["server-apps", "flows", "productivity", "secret", "dev"]));
        assert_eq!(r["pages"]["hiddenByAppDefault"], json!(["productivity", "server-apps", "flows", "dev"]));
        assert_eq!(r["pages"]["hiddenDuringAdministratorSession"], json!([]));

        let locked: Vec<&str> = r["lockedSettings"].as_array().unwrap().iter().map(|l| l["path"].as_str().unwrap()).collect();
        assert!(locked.contains(&"ideal.network.wifiGuard.enabled"), "{locked:?}");
        assert!(locked.contains(&"ideal.network.dns"), "{locked:?}");
        assert!(locked.contains(&"app.hiddenSidebarActions"), "{locked:?}");
        let wifi = r["lockedSettings"].as_array().unwrap().iter().find(|l| l["path"] == "ideal.network.wifiGuard.enabled").unwrap();
        assert_eq!(wifi["policy"], json!("LockedSettings"));
        assert_eq!(wifi["value"], json!(true));
        assert_eq!(wifi["source"], json!("groupPolicy"));
    }

    #[test]
    fn negative_control_narrow_flags_alone_do_not_make_the_pc_managed() {
        let r = report_with(fake(|h| {
            h.gp = vec![dw("HideFlowsPanel", 1), dw("HideSavedSitesPanel", 1), dw("ForceCasualPersona", 1), dw("SkipFirstRunTour", 1)];
        }));
        assert_eq!(r["staffProfile"]["managed"], json!(false));
        assert_eq!(r["staffProfile"]["triggers"], json!([]));
        assert_eq!(r["staffProfile"]["adminModeApplies"], json!(true));
        assert_eq!(r["staffProfile"]["forcedPersona"], json!(true));
        assert_eq!(r["staffProfile"]["forcedInterface"], json!(false));
        assert_eq!(r["staffProfile"]["tourSkipped"], json!(true));
        assert_eq!(r["staffProfile"]["updatesManagedByIt"], json!(false));
        let hidden: Vec<String> = r["pages"]["hiddenForStaff"].as_array().unwrap().iter().map(|v| v.as_str().unwrap().to_string()).collect();
        assert_eq!(hidden.len(), 2);
        assert!(hidden.contains(&"flows".to_string()) && hidden.contains(&"server-apps".to_string()));
        assert_eq!(r["pages"]["hiddenDuringAdministratorSession"], json!([]));
    }

    #[test]
    fn hidden_pages_hides_the_listed_pages_without_the_staff_profile_and_reports_what_it_ignored() {
        let r = report_with(fake(|h| {
            h.gp = vec![sz("HiddenPages", "network, Privacy,tweaks,dashboard,bogus")];
            h.fleet = vec![sz("HiddenPages", "vault")];
        }));
        assert_eq!(r["staffProfile"]["managed"], json!(false));
        assert_eq!(r["staffProfile"]["adminModeApplies"], json!(true));
        assert_eq!(r["pages"]["hiddenForStaff"], json!(["network", "privacy", "tweaks"]));
        assert_eq!(r["pages"]["hiddenDuringAdministratorSession"], json!([]));
        assert_eq!(r["pages"]["hiddenPagesList"]["unknownIds"], json!(["bogus"]));
        assert_eq!(r["pages"]["hiddenPagesList"]["protectedIdsIgnored"], json!(["dashboard"]));
        assert_eq!(r["policies"]["HiddenPages"]["source"], json!("groupPolicy"));
        assert_eq!(r["policies"]["HiddenPages"]["fleet"]["status"], json!("closed by Group Policy"));
    }

    #[test]
    fn hidden_pages_from_fleet_alone_and_a_non_text_value_hides_nothing() {
        let fleet = report_with(fake(|h| h.fleet = vec![sz("HiddenPages", "vault")]));
        assert_eq!(fleet["pages"]["hiddenForStaff"], json!(["vault"]));
        let wrong_type = report_with(fake(|h| h.gp = vec![dw("HiddenPages", 1)]));
        assert_eq!(wrong_type["pages"]["hiddenForStaff"], json!([]));
        assert_eq!(wrong_type["staffProfile"]["adminModeApplies"], json!(false));
    }

    #[test]
    fn wrong_typed_and_zero_values_are_explained_not_enforced() {
        let r = report_with(fake(|h| {
            h.gp = vec![sz("RequireStartupPin", "yes"), dw("HideLockdown", 0), dw("AdminModeIdleMinutes", 99)];
            h.fleet = vec![dw("RequireStartupPin", 1), dw("AdminModeIdleMinutes", 5)];
        }));
        let pin = &r["policies"]["RequireStartupPin"];
        assert!(pin["groupPolicy"]["status"].as_str().unwrap().starts_with("invalid"));
        assert_eq!(pin["fleet"]["status"], json!("closed by Group Policy"));
        assert_eq!(pin["source"], json!("none"));
        assert_eq!(r["policies"]["HideLockdown"]["effective"], json!(false));
        assert_eq!(r["hiddenFeatures"], json!([]));
        assert_eq!(r["staffProfile"]["adminModeIdleMinutes"], json!(10));
        assert!(r["unusableEntries"].as_array().unwrap().iter().any(|v| v == "RequireStartupPin"));
    }

    #[test]
    fn an_unreadable_group_policy_key_is_said_so_not_shown_as_empty() {
        let r = report_with(fake(|h| h.fail_gp = true));
        assert!(r["sources"]["groupPolicy"].as_str().unwrap().starts_with("unreadable"));
        assert_eq!(r["sources"]["fleet"], json!("ok"));
    }

    #[test]
    fn enforce_wifi_guard_is_reported_with_its_limits_and_locks_only_the_switch() {
        let r = report_with(fake(|h| h.gp = vec![dw("EnforceWifiGuard", 1)]));
        assert_eq!(r["enforcedNetwork"]["wifiGuard"]["active"], json!(true));
        assert_eq!(r["staffProfile"]["managed"], json!(false));
        let locked: Vec<&str> = r["lockedSettings"].as_array().unwrap().iter().map(|l| l["path"].as_str().unwrap()).collect();
        assert_eq!(locked, ["ideal.network.wifiGuard.enabled"]);
        let off = report_with(Fake::default());
        assert_eq!(off["enforcedNetwork"]["wifiGuard"]["active"], json!(false));
        assert_eq!(off["enforcedNetwork"]["secureDns"]["appliedToWindows"], json!(false));
    }

    #[test]
    fn an_empty_group_policy_list_is_not_configured_so_fleets_list_applies() {
        let r = report_with(fake(|h| {
            h.gp = vec![sz("HiddenPages", "")];
            h.fleet = vec![sz("HiddenPages", "vault")];
        }));
        assert_eq!(r["pages"]["hiddenForStaff"], json!(["vault"]));
        assert_eq!(r["policies"]["HiddenPages"]["source"], json!("fleet"));
    }

    #[test]
    fn the_cli_writes_a_parsable_report_to_out_when_called_as_main_calls_it() {
        let path = std::env::temp_dir().join(format!("policy-report-test-{}.json", std::process::id()));
        let args = ["--out".to_string(), path.display().to_string()];
        assert_eq!(run_cli(&args), 0);
        let written: Value = serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        let _ = std::fs::remove_file(&path);
        assert_eq!(written["schema"], json!(1));
        assert!(written["policies"].as_object().unwrap().contains_key("EnforceWifiGuard"));
    }

    #[test]
    fn the_cli_rejects_unknown_arguments_without_printing_a_report() {
        assert_eq!(run_cli(&["--bogus".to_string()]), 64);
        assert_eq!(run_cli(&["--out".to_string()]), 64);
    }
}
