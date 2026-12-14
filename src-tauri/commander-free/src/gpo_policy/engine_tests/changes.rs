// SPDX-License-Identifier: AGPL-3.0-or-later
// src-tauri/commander-free/src/gpo_policy/engine_tests/changes.rs
//
// Engine tests: refusals of locked settings changes, echo restoration, Wi-Fi Guard and secure DNS locks.
// Moved out of engine_tests.rs unchanged; the shared fakes and helpers stay in the parent.

use super::*;

#[test]
fn settings_change_touching_a_locked_path_is_refused_with_the_source() {
    let r = rig();
    r.set(|h| {
        h.gp = vec![dw("ForceCasualPersona", 1), dw("HideFlowsPanel", 1)];
        h.fleet = vec![dw("UpdatesManagedByIT", 1)];
    });
    let snap = r.engine.snapshot();
    let before = json!({"app": {"persona": "secure", "density": "expert", "disableUpdates": false, "permanentlyHiddenPanels": []}});

    // Unrelated change: fine.
    let ok = json!({"app": {"persona": "secure", "density": "guided", "disableUpdates": false, "permanentlyHiddenPanels": []}});
    assert!(locked_change_refusal(&snap, &before, &ok).is_none());

    // Locked by Group Policy.
    let bad = json!({"app": {"persona": "casual", "density": "expert", "disableUpdates": false, "permanentlyHiddenPanels": []}});
    let m = locked_change_refusal(&snap, &before, &bad).unwrap();
    assert!(m.contains("Group Policy") && m.contains("app.persona"), "{m}");

    // Locked by Fleet.
    let bad = json!({"app": {"persona": "secure", "density": "expert", "disableUpdates": true, "permanentlyHiddenPanels": []}});
    let m = locked_change_refusal(&snap, &before, &bad).unwrap();
    assert!(m.contains("Fleet") && m.contains("app.disableUpdates"), "{m}");

    // Hidden-panel lists stay editable; the overlay keeps the forced item.
    let edit = json!({"app": {"persona": "secure", "density": "expert", "disableUpdates": false, "permanentlyHiddenPanels": ["tweaks"]}});
    assert!(locked_change_refusal(&snap, &before, &edit).is_none());
}

#[test]
fn doubtful_policy_state_refuses_changes_to_any_catalogue_setting() {
    let r = rig();
    r.hive.0.lock().unwrap().fail = true;
    let snap = r.engine.snapshot();
    let before = json!({"app": {"persona": "secure", "theme": "dark"}});
    let theme = json!({"app": {"persona": "secure", "theme": "light"}});
    assert!(locked_change_refusal(&snap, &before, &theme).is_none(), "settings no policy can lock stay editable");
    let persona = json!({"app": {"persona": "casual", "theme": "dark"}});
    let m = locked_change_refusal(&snap, &before, &persona).unwrap();
    assert!(m.contains("Can't confirm"), "{m}");
}

#[test]
fn removing_a_policy_never_rewrites_the_users_document() {
    // The check only reads: a locked path's stored value is whatever the user had.
    let r = rig();
    r.set(|h| h.gp = vec![dw("ForceCasualPersona", 1)]);
    let snap = r.engine.snapshot();
    let doc = json!({"app": {"persona": "secure"}});
    assert!(locked_change_refusal(&snap, &doc, &doc).is_none(), "unchanged echo is not a write");
    r.set(|h| h.gp.clear());
    let snap = r.engine.snapshot();
    let edit = json!({"app": {"persona": "casual"}});
    assert!(locked_change_refusal(&snap, &doc, &edit).is_none());
    assert_eq!(doc["app"]["persona"], "secure");
}

#[test]
fn echoing_the_forced_value_keeps_the_users_stored_value() {
    let r = rig();
    r.set(|h| h.gp = vec![dw("ForceCasualPersona", 1), dw("UpdatesManagedByIT", 1)]);
    let snap = r.engine.snapshot();

    // Stored "secure"; the UI/wizard writes back the effective "casual".
    let before = json!({"app": {"persona": "secure", "autoUpdate": true}});
    let mut after = json!({"app": {"persona": "casual", "autoUpdate": false, "other": 1}});
    assert!(restore_forced_echoes(&snap, &before, &mut after));
    assert_eq!(after, json!({"app": {"persona": "secure", "autoUpdate": true, "other": 1}}));
    assert!(locked_change_refusal(&snap, &before, &after).is_none(), "the corrected write passes");

    // Stored value absent (unset Option): the echo must not create it.
    let before = json!({"app": {}});
    let mut after = json!({"app": {"persona": "casual"}});
    assert!(restore_forced_echoes(&snap, &before, &mut after));
    assert_eq!(after, json!({"app": {}}));

    // Nothing to restore when the stored value already is the forced one.
    let before = json!({"app": {"persona": "casual"}});
    let mut after = before.clone();
    assert!(!restore_forced_echoes(&snap, &before, &mut after));
}

#[test]
fn enforce_wifi_guard_forces_the_switch_on_and_the_trust_flow_still_saves() {
    use super::super::model::WIFI_GUARD_ENABLED_PATH;
    let r = rig();
    r.set(|h| h.gp = vec![dw("EnforceWifiGuard", 1)]);
    let snap = r.engine.snapshot();

    let state = r.engine.lock_state(WIFI_GUARD_ENABLED_PATH);
    assert!(state.locked);
    assert_eq!(state.value, Some(json!(true)));
    assert_eq!(effective_value(&state, Some(&json!(false))), Some(json!(true)), "stored off, shown and run as on");
    assert_eq!(effective_value(&state, None), Some(json!(true)));
    assert!(!r.engine.lock_state("ideal.network.wifiGuard.baseline").locked, "trust data stays editable");
    assert!(!r.engine.lock_state("ideal.network.wifiGuard.pollIntervalSecs").locked);

    // "Trust current access point and enable" writes enabled:true with the new baseline over a stored off.
    let before = json!({"ideal": {"network": {"wifiGuard": {"enabled": false, "baseline": []}}}});
    let mut after = json!({"ideal": {"network": {"wifiGuard": {"enabled": true, "baseline": [{"ssid": "Office"}]}}}});
    assert!(restore_forced_echoes(&snap, &before, &mut after));
    assert_eq!(after["ideal"]["network"]["wifiGuard"]["baseline"], json!([{"ssid": "Office"}]), "the trust is saved");
    assert_eq!(after["ideal"]["network"]["wifiGuard"]["enabled"], json!(false), "the stored switch is never rewritten");
    assert!(locked_change_refusal(&snap, &before, &after).is_none());

    // Switching it off from a stored on is refused.
    let before = json!({"ideal": {"network": {"wifiGuard": {"enabled": true}}}});
    let mut off = json!({"ideal": {"network": {"wifiGuard": {"enabled": false}}}});
    assert!(!restore_forced_echoes(&snap, &before, &mut off));
    assert!(locked_change_refusal(&snap, &before, &off).unwrap().contains("Group Policy"));
}

#[test]
fn enforce_wifi_guard_set_to_zero_or_absent_forces_nothing() {
    use super::super::model::WIFI_GUARD_ENABLED_PATH;
    let r = rig();
    assert!(!r.engine.lock_state(WIFI_GUARD_ENABLED_PATH).locked);
    r.set(|h| h.gp = vec![dw("EnforceWifiGuard", 0)]);
    assert!(!r.engine.lock_state(WIFI_GUARD_ENABLED_PATH).locked);
}

#[test]
fn changing_a_stored_forced_value_to_something_else_is_still_refused() {
    let r = rig();
    r.set(|h| h.gp = vec![dw("ForceCasualPersona", 1)]);
    let snap = r.engine.snapshot();
    let before = json!({"app": {"persona": "casual"}});
    let mut after = json!({"app": {"persona": "secure"}});
    assert!(!restore_forced_echoes(&snap, &before, &mut after), "not an echo");
    let m = locked_change_refusal(&snap, &before, &after).unwrap();
    assert!(m.contains("Group Policy") && m.contains("app.persona"), "{m}");
}

#[test]
fn force_secure_dns_makes_every_dns_setting_read_only_and_nothing_else() {
    let r = rig();
    r.set(|h| h.gp = vec![sz("ForceSecureDNS", "https://1.1.1.1/dns-query")]);
    let before = json!({ "ideal": { "network": {
        "dns": { "provider": "adguard", "censorshipProtection": false },
        "hosts": { "enabledBlocklists": [] },
    } } });
    let snapshot = r.engine.snapshot();

    let mut provider = before.clone();
    provider["ideal"]["network"]["dns"]["provider"] = json!("controld");
    let refusal = locked_change_refusal(&snapshot, &before, &provider).expect("a DNS change is refused");
    assert!(refusal.contains("ForceSecureDNS"), "{refusal}");

    let mut censorship = before.clone();
    censorship["ideal"]["network"]["dns"]["censorshipProtection"] = json!(true);
    assert!(locked_change_refusal(&snapshot, &before, &censorship).is_some());

    let mut hosts = before.clone();
    hosts["ideal"]["network"]["hosts"]["enabledBlocklists"] = json!(["ads"]);
    assert!(locked_change_refusal(&snapshot, &before, &hosts).is_none(), "hosts are not DNS");

    // Removing the policy hands the settings back.
    r.set(|h| h.gp = vec![]);
    assert!(locked_change_refusal(&r.engine.snapshot(), &before, &provider).is_none());
}

#[test]
fn force_secure_dns_from_fleet_locks_the_same_settings_and_group_policy_wins() {
    let r = rig();
    r.set(|h| h.fleet = vec![sz("ForceSecureDNS", "https://fleet.example/dns-query")]);
    let state = r.engine.lock_state("ideal.network.dns.provider");
    assert!(state.locked);
    assert_eq!(state.source, LockSource::Fleet);
    r.set(|h| h.gp = vec![sz("ForceSecureDNS", "https://gp.example/dns-query")]);
    let state = r.engine.lock_state("ideal.network.dns");
    assert_eq!(state.source, LockSource::GroupPolicy);
    assert_eq!(state.value, Some(json!("https://gp.example/dns-query")));
}
