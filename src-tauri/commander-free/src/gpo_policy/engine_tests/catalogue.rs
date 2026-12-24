// SPDX-License-Identifier: AGPL-3.0-or-later
// src-tauri/commander-free/src/gpo_policy/engine_tests/catalogue.rs
//
// Engine tests: hidden lists, malformed values, count ranges and refusal text.
// Moved out of engine_tests.rs unchanged; the shared fakes and helpers stay in the parent.

use super::*;

#[test]
fn hide_panels_union_with_the_users_own_list_per_item() {
    let r = rig();
    r.set(|h| {
        h.gp = vec![dw("HideFlowsPanel", 1), dw("HideSavedSitesPanel", 1)];
        h.fleet = vec![dw("HideProductivityPanel", 1)];
    });
    let s = r.engine.lock_state(HIDDEN_PANELS_PATH);
    assert_eq!(s.mode, Some(LockMode::RequireItems));
    assert_eq!(s.source, LockSource::GroupPolicy);
    let Some(Value::Array(items)) = &s.value else { panic!("{s:?}") };
    for want in ["flows", "server-apps", "productivity"] {
        assert!(items.contains(&json!(want)), "missing {want}");
    }
    let user = json!(["tweaks", "flows"]);
    let Some(Value::Array(eff)) = effective_value(&s, Some(&user)) else { panic!() };
    assert_eq!(eff[..2], [json!("tweaks"), json!("flows")]);
    assert_eq!(eff.len(), 4, "user items first, no duplicates: {eff:?}");

    r.set(|h| h.gp.clear());
    let after = r.engine.lock_state(HIDDEN_PANELS_PATH);
    assert_eq!(after.source, LockSource::Fleet);
    r.set(|h| h.fleet.clear());
    let free = r.engine.lock_state(HIDDEN_PANELS_PATH);
    assert_eq!(effective_value(&free, Some(&user)), Some(user));
}

#[test]
fn hide_actions_use_the_sidebar_action_keys() {
    let r = rig();
    r.set(|h| h.gp = vec![dw("HideLockdown", 1), dw("HideShred", 1), dw("HideTraceWipes", 1)]);
    let Some(Value::Array(items)) = r.engine.lock_state(HIDDEN_ACTIONS_PATH).value else { panic!() };
    assert_eq!(items, vec![json!("lockdown"), json!("delete"), json!("scrubMeta")]);
}

#[test]
fn fix_all_exclusions_cover_drift_variants() {
    let r = rig();
    r.set(|h| {
        h.gp = vec![
            dw("FixAllExcludeServiceProfile", 1),
            dw("FixAllExcludeClipboardHistory", 1),
            dw("FixAllExcludeClipboardSync", 1),
        ]
    });
    let Some(Value::Array(items)) = r.engine.lock_state(FIX_ALL_EXCLUSIONS_PATH).value else { panic!() };
    let ids: Vec<&str> = items.iter().filter_map(Value::as_str).collect();
    assert_eq!(
        ids,
        ["services-profile", "clipboardHistory", "drift:clipboardHistory", "cloudClipboard", "drift:cloudClipboard"]
    );
}

#[test]
fn require_lists_never_refuse_the_users_own_edits() {
    let r = rig();
    r.set(|h| h.gp = vec![dw("HideFlowsPanel", 1)]);
    let s = r.engine.lock_state(HIDDEN_PANELS_PATH);
    assert!(write_refusal(HIDDEN_PANELS_PATH, &s, None, None).is_none());
}

// ── malformed values: not enforced, and Group Policy's name stays closed to Fleet ──

#[test]
fn malformed_gp_value_enforces_nothing_and_fleet_cannot_take_the_name() {
    let r = rig();
    r.set(|h| {
        h.gp = vec![sz("ForceCasualPersona", "maybe")];
        h.fleet = vec![dw("ForceCasualPersona", 1)];
    });
    assert_free(&r.engine.lock_state("app.persona"));
}

#[test]
fn malformed_values_alone_leave_the_user_in_charge() {
    let r = rig();
    r.set(|h| {
        h.gp = vec![
            sz("ForceCasualPersona", "yes"),
            ("ForceGuidedInterface".into(), RawValue::Unsupported),
            sz("DisableSelfDestruct", ""),
            dw("AdminModeIdleMinutes", 0),
            dw("ForceSecureDNS", 1),
            sz("ManagedBannerText", &"x".repeat(1025)),
        ]
    });
    for path in ["app.persona", "app.density", "ideal.privacy.selfDestruct.enabled", "ideal.network.dns", "ideal.network.dns.provider"] {
        assert_free(&r.engine.lock_state(path));
    }
    assert!(r.engine.effective_policy().values.is_empty());
    assert!(r.engine.banner_text().is_none());
}

#[test]
fn count_policy_enforces_its_range() {
    for (v, ok) in [(0u32, false), (1, true), (10, true), (60, true), (61, false)] {
        let r = rig();
        r.set(|h| h.gp = vec![dw("AdminModeIdleMinutes", v)]);
        let p = r.engine.effective_policy();
        assert_eq!(p.values.contains_key("AdminModeIdleMinutes"), ok, "{v}");
        if ok {
            assert_eq!(p.values["AdminModeIdleMinutes"].value, json!(v));
        }
    }
}

#[test]
fn malformed_list_entries_are_ignored_and_only_valid_ones_lock() {
    let r = rig();
    r.set(|h| {
        h.gp_list = vec![sz("app.theme", ""), ("app.other".into(), RawValue::Unsupported), sz("app.ok", "true")]
    });
    assert_free(&r.engine.lock_state("app.theme"));
    assert_free(&r.engine.lock_state("app.other"));
    assert!(r.engine.lock_state("app.ok").locked);
}

#[test]
fn unknown_value_names_are_ignored() {
    let r = rig();
    r.set(|h| h.gp = vec![dw("SomeFuturePolicy", 1)]);
    assert_free(&r.engine.lock_state("app.persona"));
}

// ── write refusal ───────────────────────────────────────────────────────────

#[test]
fn refusal_names_the_source() {
    let r = rig();
    r.set(|h| {
        h.gp = vec![dw("ForceCasualPersona", 1)];
        h.fleet = vec![dw("ForceGuidedInterface", 1)];
    });
    let gp = r.engine.lock_state("app.persona");
    let m = write_refusal("app.persona", &gp, None, None).unwrap();
    assert!(m.contains("Group Policy") && m.contains("ForceCasualPersona") && m.contains("app.persona"), "{m}");
    let fl = r.engine.lock_state("app.density");
    let m = write_refusal("app.density", &fl, None, None).unwrap();
    assert!(m.contains("Fleet") && !m.contains("Group Policy"), "{m}");
}

#[test]
fn unchanged_value_in_a_whole_document_save_is_not_a_write() {
    let r = rig();
    r.set(|h| h.gp = vec![dw("ForceCasualPersona", 1)]);
    let s = r.engine.lock_state("app.persona");
    let same = json!("secure");
    assert!(write_refusal("app.persona", &s, Some(&same), Some(&same)).is_none());
    assert!(write_refusal("app.persona", &s, Some(&same), Some(&json!("casual"))).is_some());
}

#[test]
fn free_setting_is_never_refused() {
    let r = rig();
    let s = r.engine.lock_state("app.persona");
    assert!(write_refusal("app.persona", &s, None, None).is_none());
}

// ── cache, failure, and robustness ──────────────────────────────────────────
