// SPDX-License-Identifier: AGPL-3.0-or-later
// Administrator-mode tests: the state machine runs on an injected clock.

use super::*;
use serde_json::{json, Value};
use wincmd_rollout::{merge_policy, PolicySource};

const MIN: Millis = 60_000;

fn visible() -> Observation {
    Observation { window_visible: true, workstation_locked: false }
}

fn policy(group: &[(&str, Value)], fleet: &[(&str, Value)]) -> EffectivePolicy {
    let own = |pairs: &[(&str, Value)]| -> Vec<(String, Value)> {
        pairs.iter().map(|(n, v)| ((*n).to_string(), v.clone())).collect()
    };
    merge_policy(&own(group), &own(fleet))
}

// ----- the state machine, with an injected clock -----

#[test]
fn a_new_session_is_inactive_and_reports_why_nothing_ended() {
    let mut s = AdminSession::new();
    let status = s.status(0, true);
    assert!(!status.active && status.available);
    assert_eq!(status.last_end, None);
}

#[test]
fn idle_ends_the_session_exactly_at_the_limit() {
    let mut s = AdminSession::new();
    s.start(0, 10);
    assert_eq!(s.tick(10 * MIN - 1, visible()), None);
    assert!(s.is_active(10 * MIN - 1));
    assert_eq!(s.tick(10 * MIN, visible()), Some(AdminModeEnd::Idle));
    assert!(!s.is_active(10 * MIN));
    assert_eq!(s.status(10 * MIN, true).last_end, Some(AdminModeEnd::Idle));
}

#[test]
fn input_restarts_the_idle_clock() {
    let mut s = AdminSession::new();
    s.start(0, 10);
    s.touch(9 * MIN);
    assert_eq!(s.tick(18 * MIN, visible()), None);
    assert_eq!(s.tick(19 * MIN, visible()), Some(AdminModeEnd::Idle));
}

#[test]
fn a_guarded_command_notices_idle_without_waiting_for_the_watcher() {
    let mut s = AdminSession::new();
    s.start(0, 1);
    assert!(!s.is_active(MIN), "the backend check itself enforces the limit");
}

#[test]
fn touch_cannot_revive_an_ended_session() {
    let mut s = AdminSession::new();
    s.start(0, 10);
    s.end(AdminModeEnd::Manual);
    s.touch(MIN);
    assert!(!s.is_active(MIN));
}

#[test]
fn closing_or_hiding_the_window_ends_it_only_after_it_was_seen() {
    let mut s = AdminSession::new();
    s.start(0, 10);
    let hidden = Observation { window_visible: false, workstation_locked: false };
    // Started to the tray: not a closed window yet.
    assert_eq!(s.tick(1_000, hidden), None);
    assert_eq!(s.tick(2_000, visible()), None);
    assert_eq!(s.tick(3_000, hidden), Some(AdminModeEnd::WindowClosed));
    assert!(!s.is_active(3_000));
}

#[test]
fn a_lock_wins_over_the_window_and_idle_causes() {
    let mut s = AdminSession::new();
    s.start(0, 1);
    let locked = Observation { window_visible: false, workstation_locked: true };
    assert_eq!(s.tick(5 * MIN, locked), Some(AdminModeEnd::Locked));
}

#[test]
fn lock_again_is_manual_and_the_reason_clears_on_the_next_unlock() {
    let mut s = AdminSession::new();
    s.start(0, 10);
    assert!(s.end(AdminModeEnd::Manual));
    assert!(!s.end(AdminModeEnd::Manual), "ending twice reports nothing new");
    assert_eq!(s.status(1, true).last_end, Some(AdminModeEnd::Manual));
    s.start(2, 10);
    let status = s.status(3, true);
    assert!(status.active);
    assert_eq!(status.last_end, None);
}

#[test]
fn a_shorter_policy_limit_applies_to_a_running_session() {
    let mut s = AdminSession::new();
    s.start(0, 30);
    s.set_idle_minutes(5);
    assert_eq!(s.tick(5 * MIN, visible()), Some(AdminModeEnd::Idle));
}

#[test]
fn idle_minutes_are_clamped_and_reported() {
    let mut s = AdminSession::new();
    s.start(0, 500);
    assert_eq!(s.status(0, true).idle_minutes, Some(60));
    s.set_idle_minutes(0);
    assert_eq!(s.status(0, true).idle_minutes, Some(1));
}

#[test]
fn a_stopped_session_is_not_ended_again_by_the_watcher() {
    let mut s = AdminSession::new();
    assert_eq!(s.tick(99 * MIN, Observation { window_visible: false, workstation_locked: true }), None);
}

// ----- policy decisions -----

#[test]
fn administrator_mode_is_allowed_unless_policy_says_zero() {
    assert!(admin_mode_allowed(&policy(&[], &[])));
    assert!(!admin_mode_allowed(&policy(&[("AdminModeAllowed", json!(0))], &[])));
    assert!(admin_mode_allowed(&policy(&[("AdminModeAllowed", json!(1))], &[])));
    // Group Policy beats a Fleet value in either direction.
    assert!(!admin_mode_allowed(&policy(&[("AdminModeAllowed", json!(0))], &[("AdminModeAllowed", json!(1))])));
}

#[test]
fn the_idle_limit_defaults_to_ten_and_honours_policy() {
    assert_eq!(idle_minutes(&policy(&[], &[])), 10);
    assert_eq!(idle_minutes(&policy(&[("AdminModeIdleMinutes", json!(25))], &[])), 25);
    assert_eq!(idle_minutes(&policy(&[], &[("AdminModeIdleMinutes", json!(3))])), 3);
    // Out of range is ignored by the merge, so the default stands.
    assert_eq!(idle_minutes(&policy(&[("AdminModeIdleMinutes", json!(99))], &[])), 10);
}

#[test]
fn a_hide_flag_of_zero_hides_nothing_even_though_it_is_locked() {
    let p = policy(&[("HideShred", json!(0))], &[("HideShred", json!(1))]);
    assert!(p.values.contains_key("HideShred"));
    assert!(!feature_hidden(&p, HiddenFeature::Shred));
    assert_eq!(p.values["HideShred"].source, PolicySource::Group);
}

#[test]
fn hidden_features_are_refused_for_staff_and_allowed_in_an_administrator_session() {
    let p = policy(&[("HideLockdown", json!(1))], &[("HideShred", json!(1))]);
    assert_eq!(feature_decision(&p, HiddenFeature::Lockdown, false), Err(HIDDEN_BY_POLICY_MESSAGE.into()));
    assert_eq!(feature_decision(&p, HiddenFeature::Shred, false), Err(HIDDEN_BY_POLICY_MESSAGE.into()));
    assert_eq!(feature_decision(&p, HiddenFeature::Lockdown, true), Ok(()));
    assert_eq!(feature_decision(&p, HiddenFeature::Shred, true), Ok(()));
    // Not hidden: always allowed.
    assert_eq!(feature_decision(&p, HiddenFeature::TraceWipes, false), Ok(()));
}

#[test]
fn administrator_mode_never_changes_a_locked_value() {
    // The decision only reads the policy; it has no way to write or relax one.
    let p = policy(&[("LockTelemetryOff", json!(1))], &[]);
    assert!(p.is_locked("LockTelemetryOff"));
    assert_eq!(feature_decision(&p, HiddenFeature::Shred, true), Ok(()));
    assert!(p.is_locked("LockTelemetryOff"));
}

#[test]
fn the_managed_profile_follows_the_rollout_signals_only() {
    assert!(!is_managed_profile(&policy(&[], &[])));
    assert!(!is_managed_profile(&policy(&[("LockTelemetryOff", json!(1))], &[])));
    assert!(is_managed_profile(&policy(&[("HideLockdown", json!(1))], &[])));
    assert!(is_managed_profile(&policy(&[], &[("HideTraceWipes", json!(1))])));
    assert!(is_managed_profile(&policy(&[("UpdateSharePath", json!("\\\\srv\\wc"))], &[])));
    assert!(is_managed_profile(&policy(&[("EnableMachineMode", json!(1))], &[])));
    assert!(!is_managed_profile(&policy(&[("UpdateSharePath", json!("  "))], &[])));
    assert!(!is_managed_profile(&policy(&[("HideShred", json!(0))], &[])));
}

#[test]
fn only_an_elevated_copy_on_a_managed_pc_starts_a_session_by_itself() {
    assert!(should_auto_start(true, true));
    assert!(!should_auto_start(true, false));
    assert!(!should_auto_start(false, true));
    assert!(!should_auto_start(false, false));
}

#[test]
fn the_hide_names_match_the_contract() {
    let names: Vec<_> = HiddenFeature::ALL.iter().map(|f| f.policy_name()).collect();
    assert_eq!(names, ["HideLockdown", "HideShred", "HideTraceWipes"]);
}

#[test]
fn a_narrow_panel_flag_alone_gives_administrator_mode_but_not_the_staff_profile() {
    for name in ["HideSavedSitesPanel", "HideFlowsPanel", "HideProductivityPanel"] {
        let p = policy(&[(name, json!(1))], &[]);
        assert!(!is_managed_profile(&p), "{name} must not switch on the staff profile");
        assert!(session::hides_content(&p), "{name}");
        assert!(admin_mode_applies(&p), "{name}");
        // Fleet may set it too.
        assert!(admin_mode_applies(&policy(&[], &[(name, json!(1))])), "{name} via Fleet");
    }
}

#[test]
fn administrator_mode_does_not_apply_to_an_unmanaged_pc_or_to_flags_set_to_zero() {
    assert!(!admin_mode_applies(&policy(&[], &[])));
    assert!(!admin_mode_applies(&policy(&[("LockTelemetryOff", json!(1)), ("ForceCasualPersona", json!(1))], &[])));
    assert!(!admin_mode_applies(&policy(&[("HideFlowsPanel", json!(0))], &[("HideFlowsPanel", json!(1))])));
    assert!(admin_mode_applies(&policy(&[("HideShred", json!(1))], &[])), "a managed PC keeps administrator mode");
}

#[test]
fn only_commands_that_change_windows_dns_are_policy_guarded() {
    for command in ["Set-SecureDNS", "Clear-SecureDNS", "Enable-DNSCensorshipProtection", "disable-dnscensorshipprotection"] {
        assert!(is_dns_change_call(command), "{command}");
    }
    for command in ["Get-DNSStatus", "Add-BlocklistToHosts", "Clear-ShellBags", "Set-SecureDNSX"] {
        assert!(!is_dns_change_call(command), "{command}");
    }
}

#[test]
fn the_backend_refuses_dns_commands_only_while_secure_dns_policy_is_set() {
    let none = std::collections::HashMap::new();
    crate::gpo_policy::test_support::clear();
    assert_eq!(require_backend_call_allowed("Set-SecureDNS", &none), Ok(()));
    crate::gpo_policy::test_support::set_group_policy_text(&[("ForceSecureDNS", "https://1.1.1.1/dns-query")]);
    assert!(require_backend_call_allowed("Set-SecureDNS", &none).is_err());
    assert!(require_backend_call_allowed("Clear-SecureDNS", &none).is_err());
    assert_eq!(require_backend_call_allowed("Get-DNSStatus", &none), Ok(()));
    crate::gpo_policy::test_support::clear();
}

#[test]
fn a_hidden_pages_list_makes_administrator_mode_apply_without_the_staff_profile() {
    let listed = policy(&[("HiddenPages", json!("network,privacy"))], &[]);
    assert!(super::session::hides_content(&listed));
    assert!(admin_mode_applies(&listed));
    assert!(!is_managed_profile(&listed));
    let only_protected = policy(&[("HiddenPages", json!("dashboard,bogus"))], &[]);
    assert!(!super::session::hides_content(&only_protected), "a list naming nothing hideable changes nothing");
}
