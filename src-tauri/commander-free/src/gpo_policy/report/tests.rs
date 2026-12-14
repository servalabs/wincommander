// SPDX-License-Identifier: AGPL-3.0-or-later
// src-tauri/commander-free/src/gpo_policy/report/tests.rs
//
// Tests for `--policy-report`, moved out of report.rs unchanged (one indent level removed).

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
