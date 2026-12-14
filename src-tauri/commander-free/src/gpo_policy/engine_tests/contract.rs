// SPDX-License-Identifier: AGPL-3.0-or-later
// src-tauri/commander-free/src/gpo_policy/engine_tests/contract.rs
//
// Engine tests: the contract view: banner, catalogue vs registry, effective policy, provisioning inputs.
// Moved out of engine_tests.rs unchanged; the shared fakes and helpers stay in the parent.

use super::*;

#[test]
fn managed_banner_view_recognises_new_names_in_canonical_case() {
    use super::super::parse_policy;
    let p = parse_policy(&[
        ("forceguidedinterface".to_string(), json!(1u32)),
        ("HideFlowsPanel".to_string(), json!(0u32)),
    ]);
    assert!(p.managed);
    assert_eq!(p.values["ForceGuidedInterface"], json!(true));
    assert_eq!(p.values["HideFlowsPanel"], json!(false));
}

// ── contract alignment ──────────────────────────────────────────────────────

#[test]
fn catalogue_contains_every_contract_policy_with_the_same_type() {
    for d in POLICY_REGISTRY {
        let mine = POLICIES.iter().find(|p| p.name == d.name).unwrap_or_else(|| panic!("{} missing", d.name));
        assert_eq!(mine.fleet_settable, d.fleet_settable, "{}", d.name);
        match (d.kind, mine.kind) {
            (PolicyKind::Flag, Kind::Flag) => {}
            (PolicyKind::Count { min, max }, Kind::Count { min: a, max: b }) => assert_eq!((min, max), (a, b), "{}", d.name),
            (PolicyKind::Text, Kind::Text { max_len }) => assert_eq!(max_len, 1024, "{}", d.name),
            other => panic!("{}: type mismatch {other:?}", d.name),
        }
    }
}

#[test]
fn every_catalogue_policy_is_in_the_contract_registry_so_fleet_can_deliver_it() {
    for p in POLICIES {
        let d = wincmd_rollout::policy_def(p.name).unwrap_or_else(|| panic!("{} is not in POLICY_REGISTRY", p.name));
        assert_eq!(d.fleet_settable, p.fleet_settable, "{}", p.name);
    }
    assert_eq!(POLICIES.len(), POLICY_REGISTRY.len());
}

fn contract_raw(values: &Values) -> Vec<(String, Value)> {
    values
        .iter()
        .map(|(n, v)| {
            let j = match v {
                RawValue::Dword(d) => json!(*d),
                RawValue::Str(s) => json!(s),
                RawValue::Unsupported => Value::Null,
            };
            (n.clone(), j)
        })
        .collect()
}

#[test]
fn a_wrong_typed_group_policy_value_enforces_nothing_and_fleet_cannot_fill_the_name() {
    let r = rig();
    // HideShred is a DWORD flag; Group Policy wrote a string (or a different letter case).
    r.set(|h| {
        h.gp = vec![sz("HideShred", "junk"), sz("hidelockdown", "yes")];
        h.fleet = vec![dw("HideShred", 1), dw("HideLockdown", 1), dw("HideTraceWipes", 1)];
    });
    let p = r.engine.effective_policy();
    assert!(!p.is_locked("HideShred"));
    assert!(!p.is_locked("HideLockdown"));
    assert_eq!(p.values["HideTraceWipes"].source, PolicySource::Fleet, "names Group Policy left alone still come from Fleet");
    // Only Fleet's HideTraceWipes reaches the hidden-actions list; the two Group Policy names stay out.
    assert_eq!(r.engine.lock_state(HIDDEN_ACTIONS_PATH).value, Some(json!(["scrubMeta"])));
}

#[test]
fn group_policy_names_match_the_registry_in_any_letter_case() {
    let r = rig();
    r.set(|h| {
        h.gp = vec![dw("hideshred", 0)];
        h.fleet = vec![dw("HideShred", 1)];
    });
    let p = r.engine.effective_policy();
    assert_eq!(p.values["HideShred"].value, json!(false));
    assert_eq!(p.values["HideShred"].source, PolicySource::Group);
}

#[test]
fn effective_policy_matches_the_contract_merge_rule() {
    let cases: Vec<(Values, Values)> = vec![
        (vec![dw("HideShred", 0)], vec![dw("HideShred", 1)]),
        (vec![dw("HideShred", 1)], vec![dw("HideLockdown", 1), dw("HideShred", 0)]),
        (vec![], vec![dw("EnableMachineMode", 1), sz("FleetServerUrl", "https://x")]),
        (vec![sz("HideShred", "junk")], vec![dw("HideShred", 1)]),
        (vec![dw("hideshred", 0)], vec![dw("HideShred", 1)]),
        (vec![dw("AdminModeIdleMinutes", 99)], vec![dw("AdminModeIdleMinutes", 15)]),
        (vec![sz("ManagedBannerText", "Call IT"), dw("LockTelemetryOff", 1)], vec![sz("ManagedBannerText", "Fleet")]),
        (vec![sz("UpdateSharePath", "\\\\srv\\share")], vec![sz("UpdateSharePath", "other")]),
    ];
    for (gp, fleet) in cases {
        let r = rig();
        r.set(|h| {
            h.gp = gp.clone();
            h.fleet = fleet.clone();
        });
        let mine = r.engine.effective_policy();
        let theirs = merge_policy(&contract_raw(&gp), &contract_raw(&fleet));
        assert_eq!(mine.values.len(), theirs.values.len(), "gp={gp:?} fleet={fleet:?}");
        for (name, entry) in &theirs.values {
            let got = &mine.values[name];
            assert_eq!(got.value, entry.value, "{name}");
            assert_eq!(got.source, entry.source, "{name}");
        }
        assert_eq!(mine.locked_by_group, theirs.locked_by_group);
        assert_eq!(mine.locked_by_fleet, theirs.locked_by_fleet);
    }
}

#[test]
fn policy_level_lock_counts_a_zero_set_by_group_policy() {
    let r = rig();
    r.set(|h| h.gp = vec![dw("HideShred", 0)]);
    let p = r.engine.effective_policy();
    assert!(p.is_locked("HideShred"));
    assert_eq!(p.values["HideShred"].source, PolicySource::Group);
    // ...but a 0 locks no setting path.
    assert_free(&r.engine.lock_state(HIDDEN_ACTIONS_PATH));
}

#[test]
fn provisioning_inputs_come_from_group_policy_only() {
    let r = rig();
    r.set(|h| h.fleet = vec![dw("EnableMachineMode", 1), sz("UpdateSharePath", "x"), sz("FleetServerUrl", "y")]);
    assert!(r.engine.effective_policy().values.is_empty());
    r.set(|h| h.gp = vec![dw("EnableMachineMode", 1)]);
    assert!(r.engine.effective_policy().is_locked("EnableMachineMode"));
}

#[test]
fn fleet_ignores_the_locked_settings_subkey() {
    let r = rig();
    r.set(|h| h.fleet_list = vec![sz("app.persona", "casual")]);
    assert_free(&r.engine.lock_state("app.persona"));
}

#[test]
fn effective_policy_survives_a_failed_refresh_with_the_last_good_read() {
    let r = rig();
    r.set(|h| h.gp = vec![dw("HideShred", 1)]);
    assert!(r.engine.effective_policy().is_locked("HideShred"));
    r.set(|h| h.fail = true);
    assert!(r.engine.effective_policy().is_locked("HideShred"));
}

// ── whole-document change check (the settings write path) ───────────────────
