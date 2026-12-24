// SPDX-License-Identifier: AGPL-3.0-or-later
// src-tauri/commander-free/src/gpo_policy/engine_tests/locks.rs
//
// Engine tests: basic locking, precedence between Group Policy and Fleet, and LockedSettings entries.
// Moved out of engine_tests.rs unchanged; the shared fakes and helpers stay in the parent.

use super::*;

#[test]
fn unmanaged_machine_is_free_and_confirmed() {
    let r = rig();
    assert_free(&r.engine.lock_state("app.persona"));
    assert_free(&r.engine.lock_state("anything.else"));
}

#[test]
fn group_policy_flag_locks_to_the_forced_value() {
    let r = rig();
    r.set(|h| h.gp = vec![dw("ForceCasualPersona", 1)]);
    let s = r.engine.lock_state("app.persona");
    assert!(s.locked && s.confirmed);
    assert_eq!(s.source, LockSource::GroupPolicy);
    assert_eq!(s.mode, Some(LockMode::Replace));
    assert_eq!(s.value, Some(json!("casual")));
    assert_eq!(s.policy.as_deref(), Some("ForceCasualPersona"));
    assert_free(&r.engine.lock_state("app.density"));
}

#[test]
fn interface_lock_covers_density_and_legacy_experience_level() {
    let r = rig();
    r.set(|h| h.gp = vec![dw("ForceGuidedInterface", 1)]);
    assert_eq!(r.engine.lock_state("app.density").value, Some(json!("guided")));
    assert_eq!(r.engine.lock_state("app.experienceLevel").value, Some(json!("simple")));
}

#[test]
fn skip_tour_and_updates_policies_lock_both_of_their_settings() {
    let r = rig();
    r.set(|h| h.gp = vec![dw("SkipFirstRunTour", 1), dw("UpdatesManagedByIT", 1)]);
    for (path, v) in [
        ("app.hasSeenMandatoryTour", true),
        ("app.hideTour", true),
        ("app.disableUpdates", true),
        ("app.autoUpdate", false),
    ] {
        assert_eq!(r.engine.lock_state(path).value, Some(json!(v)), "{path}");
    }
}

#[test]
fn existing_five_policies_lock_what_they_say() {
    let r = rig();
    r.set(|h| {
        h.gp = vec![
            dw("LockTelemetryOff", 1),
            sz("ForceSecureDNS", "https://1.1.1.1/dns-query"),
            dw("DisableSelfDestruct", 1),
            dw("RequireStartupPin", 1),
            sz("ManagedBannerText", "Call IT"),
        ]
    });
    assert_eq!(r.engine.lock_state("ideal.privacy.telemetry.windowsDisabled").value, Some(json!(true)));
    assert_eq!(r.engine.lock_state("ideal.privacy.selfDestruct.enabled").value, Some(json!(false)));
    assert_eq!(r.engine.lock_state("ideal.privacy.startupPin.enabled").value, Some(json!(true)));
    // The DNS settings object is locked as a whole; the URL is the policy's value, reported with the lock.
    let dns = r.engine.lock_state("ideal.network.dns");
    assert_eq!(dns.value, Some(json!("https://1.1.1.1/dns-query")));
    assert_eq!(dns.policy.as_deref(), Some("ForceSecureDNS"));
    for field in ["provider", "controlDFilterSlug", "censorshipProtection", "ipv4Preference", "swissFirewallConfig.dohId"] {
        let state = r.engine.lock_state(&format!("ideal.network.dns.{field}"));
        assert!(state.locked && state.mode == Some(LockMode::Subtree), "{field}: {state:?}");
        assert_eq!(state.policy.as_deref(), Some("ForceSecureDNS"));
    }
    assert_free(&r.engine.lock_state("ideal.network.hosts.enabledBlocklists"));
    assert_free(&r.engine.lock_state("ideal.network.wifiGuard.enabled"));
    assert_eq!(r.engine.banner_text().as_deref(), Some("Call IT"));
}

#[test]
fn zero_or_absent_flag_does_not_lock() {
    let r = rig();
    r.set(|h| h.gp = vec![dw("ForceCasualPersona", 0)]);
    assert_free(&r.engine.lock_state("app.persona"));
}

#[test]
fn flag_accepts_any_nonzero_dword_and_any_name_case() {
    let r = rig();
    r.set(|h| h.gp = vec![dw("forcecasualpersona", 7), dw("HideFlowsPanel", 1)]);
    assert!(r.engine.lock_state("app.persona").locked);
    assert!(r.engine.lock_state(HIDDEN_PANELS_PATH).locked);
}

#[test]
fn fleet_alone_can_lock_and_is_labelled_fleet() {
    let r = rig();
    r.set(|h| h.fleet = vec![dw("ForceCasualPersona", 1)]);
    let s = r.engine.lock_state("app.persona");
    assert!(s.locked);
    assert_eq!(s.source, LockSource::Fleet);
    assert_eq!(s.value, Some(json!("casual")));
}

#[test]
fn group_policy_value_beats_fleet_for_the_same_setting() {
    let r = rig();
    r.set(|h| {
        h.gp_list = vec![sz("app.persona", "secure")];
        h.fleet = vec![dw("ForceCasualPersona", 1)];
    });
    let s = r.engine.lock_state("app.persona");
    assert_eq!(s.source, LockSource::GroupPolicy);
    assert_eq!(s.value, Some(json!("secure")));
}

#[test]
fn group_policy_zero_masks_the_same_policy_from_fleet() {
    let r = rig();
    r.set(|h| {
        h.gp = vec![dw("ForceCasualPersona", 0)];
        h.fleet = vec![dw("ForceCasualPersona", 1), dw("ForceGuidedInterface", 1)];
    });
    assert_free(&r.engine.lock_state("app.persona"));
    // Policies GP did not set still come from Fleet.
    assert_eq!(r.engine.lock_state("app.density").source, LockSource::Fleet);
}

#[test]
fn removing_the_policy_returns_the_users_own_value() {
    let r = rig();
    let user = json!("secure"); // what the user stored; the engine must never touch it
    r.set(|h| h.gp = vec![dw("ForceCasualPersona", 1)]);
    let locked = r.engine.lock_state("app.persona");
    assert_eq!(effective_value(&locked, Some(&user)), Some(json!("casual")));

    r.set(|h| h.gp.clear());
    let free = r.engine.lock_state("app.persona");
    assert_free(&free);
    assert_eq!(effective_value(&free, Some(&user)), Some(json!("secure")));
    assert_eq!(user, json!("secure"));
}

#[test]
fn locked_settings_list_locks_arbitrary_paths_with_typed_values() {
    let r = rig();
    r.set(|h| {
        h.gp_list = vec![sz("app.hideNotificationBell", "TRUE"), sz("app.theme", "dark"), sz("app.startMinimized", "0")]
    });
    assert_eq!(r.engine.lock_state("app.hideNotificationBell").value, Some(json!(true)));
    assert_eq!(r.engine.lock_state("app.theme").value, Some(json!("dark")));
    assert_eq!(r.engine.lock_state("app.startMinimized").value, Some(json!(false)));
    assert_eq!(r.engine.lock_state("app.theme").policy.as_deref(), Some("LockedSettings"));
}

#[test]
fn named_policy_beats_a_list_entry_for_the_same_path_in_one_source() {
    let r = rig();
    r.set(|h| {
        h.gp = vec![dw("ForceCasualPersona", 1)];
        h.gp_list = vec![sz("app.persona", "secure")];
    });
    assert_eq!(r.engine.lock_state("app.persona").value, Some(json!("casual")));
}

#[test]
fn list_path_matching_is_segment_aware() {
    let r = rig();
    r.set(|h| h.gp_list = vec![sz("app.persona", "casual"), sz("app.fileSearch", "locked")]);
    assert_free(&r.engine.lock_state("app.personaX"));
    assert_free(&r.engine.lock_state("app.fileSearchX.resultLimit"));
    let child = r.engine.lock_state("app.fileSearch.resultLimit");
    assert!(child.locked);
    assert_eq!(child.mode, Some(LockMode::Subtree));
    assert!(write_refusal("app.fileSearch.resultLimit", &child, None, None).is_some());
}

#[test]
fn unusable_list_names_are_ignored() {
    let r = rig();
    r.set(|h| h.gp_list = vec![sz("", "1"), sz("a..b", "1"), sz("has space", "1"), sz("a.b\\c", "1")]);
    assert_free(&r.engine.lock_state("a.b"));
}
