// SPDX-License-Identifier: AGPL-3.0-or-later
// 3.7.0 rollout: Group Policy / Fleet locks on every user-driven settings writer. The policy comes
// from the per-thread test hive (`gpo_policy::test_support`), never from the real registry.
use super::super::{
    create_default_settings, mutate_settings_with, prepare_calculator_lock_under_policy, write_settings_with,
    GLOBAL_STATE_TEST_LOCK, SETTINGS_CACHE,
};
use super::*;
use crate::gpo_policy::test_support as policy;
use serde_json::json;

/// `LockTelemetryOff` forces this path to `true`.
fn telemetry(settings: &AppSettings) -> Option<bool> {
    settings.ideal.privacy.telemetry.windows_disabled
}

fn with_telemetry(value: Option<bool>) -> AppSettings {
    let mut settings = create_default_settings();
    settings.ideal.privacy.telemetry.windows_disabled = value;
    settings
}

fn telemetry_patch(value: bool) -> Mutation {
    Mutation::Patch(json!({"ideal": {"privacy": {"telemetry": {"windowsDisabled": value}}}}))
}

fn full_document(base: &AppSettings, value: bool) -> Value {
    let mut document = serde_json::to_value(base).unwrap();
    document["ideal"]["privacy"]["telemetry"]["windowsDisabled"] = json!(value);
    document
}

#[test]
fn every_renderer_route_refuses_to_change_a_group_policy_locked_value() {
    policy::set_group_policy(&[("LockTelemetryOff", 1)]);
    let current = with_telemetry(Some(true));
    // The value is already the forced one; changing it away is the attempt to bypass the lock.
    for mutation in [
        telemetry_patch(false),
        Mutation::Replace(full_document(&current, false)),
        Mutation::Import(full_document(&current, false).to_string()),
    ] {
        let error = prepare(&current, mutation).expect_err("a locked value must not change");
        assert!(error.contains("Group Policy") && error.contains("windowsDisabled"), "{error}");
    }
    policy::clear();
}

#[test]
fn a_fleet_lock_is_refused_naming_fleet_and_group_policy_wins_over_it() {
    policy::set_fleet_policy(&[("LockTelemetryOff", 1)]);
    let current = with_telemetry(Some(true));
    let error = prepare(&current, telemetry_patch(false)).unwrap_err();
    assert!(error.contains("Fleet"), "{error}");
    policy::set_group_policy(&[("LockTelemetryOff", 0)]);
    // Group Policy set 0: it wins over Fleet's 1, and a 0 forces nothing, so the change is allowed.
    assert!(prepare(&current, telemetry_patch(false)).is_ok());
    policy::clear();
}

#[test]
fn an_unrelated_change_still_saves_while_something_else_is_locked() {
    policy::set_group_policy(&[("LockTelemetryOff", 1)]);
    let current = with_telemetry(Some(true));
    let saved = prepare(&current, Mutation::Patch(json!({"app": {"theme": "light"}}))).unwrap();
    assert_eq!(saved.app.theme, "light");
    assert_eq!(telemetry(&saved), Some(true));
    policy::clear();
}

#[test]
fn a_save_that_echoes_the_forced_value_never_overwrites_the_users_own_value() {
    policy::set_group_policy(&[("LockTelemetryOff", 1)]);
    let current = with_telemetry(Some(false));
    for mutation in [
        telemetry_patch(true),
        Mutation::Replace(full_document(&current, true)),
        Mutation::Import(full_document(&current, true).to_string()),
    ] {
        let saved = prepare(&current, mutation).unwrap();
        assert_eq!(telemetry(&saved), Some(false), "the stored value is kept; the lock is an overlay");
    }
    // An absent value stays absent (first-run wizard, a UI that shows effective values).
    let absent = with_telemetry(None);
    assert_eq!(telemetry(&prepare(&absent, telemetry_patch(true)).unwrap()), None);
    // Policy removed: the user's own choice is back and editable.
    policy::clear();
    let saved = prepare(&current, telemetry_patch(true)).unwrap();
    assert_eq!(telemetry(&saved), Some(true));
    assert_eq!(telemetry(&prepare(&current, telemetry_patch(false)).unwrap()), Some(false));
}

#[test]
fn a_pc_with_no_policy_saves_any_change() {
    // Unmanaged PC: nothing set, every route saves.
    policy::clear();
    assert!(prepare(&with_telemetry(Some(true)), telemetry_patch(false)).is_ok());
}

#[test]
fn the_calculator_lock_cannot_be_turned_off_while_the_startup_pin_is_required() {
    let mut current = create_default_settings();
    current.ideal.privacy.startup_pin.real_hash = Some("test-hash".into());
    current.ideal.privacy.startup_pin.enabled = Some(true);

    policy::set_group_policy(&[("RequireStartupPin", 1)]);
    let error = prepare_calculator_lock_under_policy(&current, false).unwrap_err();
    assert!(error.contains("Group Policy") && error.contains("startupPin"), "{error}");
    // Turning it on is what the policy wants; the stored value is not rewritten.
    assert!(prepare_calculator_lock_under_policy(&current, true).is_ok());
    // The gate itself follows the policy, whatever the stored switch says.
    let mut stored_off = current.clone();
    stored_off.ideal.privacy.startup_pin.enabled = Some(false);
    assert!(crate::startup_auth::gate_enabled(&stored_off.ideal.privacy.startup_pin));

    policy::clear();
    assert!(prepare_calculator_lock_under_policy(&current, false).is_ok());
    assert!(!crate::startup_auth::gate_enabled(&stored_off.ideal.privacy.startup_pin));
}

#[test]
fn the_full_object_write_used_by_the_pin_commands_is_checked_too() {
    let _lock = GLOBAL_STATE_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let previous = SETTINGS_CACHE.lock().unwrap().replace(with_telemetry(Some(true)));
    // Commit once so the cache carries a snapshot revision the full-object writer can match.
    let committed = mutate_settings_with(|s| Ok(s.clone()), false, |_| Ok(()), |_, _| {}).unwrap();

    policy::set_group_policy(&[("LockTelemetryOff", 1)]);
    let mut changed = committed.clone();
    changed.ideal.privacy.telemetry.windows_disabled = Some(false);
    let persisted = std::cell::Cell::new(false);
    let error = write_settings_with(&changed, |_| {
        persisted.set(true);
        Ok(())
    })
    .expect_err("a locked value must not be written through write_settings");
    assert!(error.contains("Group Policy"), "{error}");
    assert!(!persisted.get(), "a refused write must not reach persistence");

    // A write that changes something else goes through.
    let mut other = committed.clone();
    other.app.theme = "light".into();
    write_settings_with(&other, |_| Ok(())).unwrap();

    policy::clear();
    *SETTINGS_CACHE.lock().unwrap() = previous;
}
