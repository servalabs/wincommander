// SPDX-License-Identifier: AGPL-3.0-or-later
use super::super::{create_default_settings, GLOBAL_STATE_TEST_LOCK, SETTINGS_CACHE};
use super::*;
use serde_json::json;
use std::cell::Cell;

#[test]
fn every_import_route_rejects_legacy_root_state_instead_of_dropping_it() {
    let current = create_default_settings();
    let mut legacy = serde_json::to_value(&current).unwrap();
    legacy.as_object_mut().unwrap().remove("settingsVersion");
    legacy["privacy"] = json!({"telemetry": {"windowsDisabled": true}});
    for value in [legacy.clone(), {
        legacy["settingsVersion"] = json!(1);
        legacy
    }] {
        let error = prepare(&current, Mutation::Import(value.to_string())).unwrap_err();
        assert!(error.contains("older settings backup"));
    }
    let mut modern = serde_json::to_value(&current).unwrap();
    modern["ideal"]["privacy"]["telemetry"]["windowsDisabled"] = json!(true);
    let imported = prepare(&current, Mutation::Import(modern.to_string())).unwrap();
    assert_eq!(
        imported.ideal.privacy.telemetry.windows_disabled,
        Some(true)
    );
}

#[test]
fn quick_mount_settings_refuse_new_duplicates_and_protected_letters_but_allow_removal() {
    let current = create_default_settings();
    for letters in [vec!["Q", "q:"], vec!["C"], vec!["A"], vec!["QQ"]] {
        let mut candidate = current.clone();
        candidate.app.vault.quick_mount_slots = letters
            .into_iter()
            .map(|letter| super::super::QuickMountSlot {
                file_path: "fixture.hc".into(),
                drive_letter: letter.into(),
                ..Default::default()
            })
            .collect();
        assert!(validate(&current, &candidate).is_err());
    }
    let mut legacy = current.clone();
    legacy.app.vault.quick_mount_slots = vec![
        super::super::QuickMountSlot {
            file_path: "fixture.hc".into(),
            drive_letter: "Q".into(),
            ..Default::default()
        };
        2
    ];
    let mut repaired = legacy.clone();
    repaired.app.vault.quick_mount_slots.pop();
    assert!(validate(&legacy, &repaired).is_ok());
    assert!(validate(&legacy, &current).is_ok());
}

struct Fixture {
    _lock: std::sync::MutexGuard<'static, ()>,
    previous: Option<AppSettings>,
}
impl Fixture {
    fn managed() -> Self {
        let lock = GLOBAL_STATE_TEST_LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let mut current = create_default_settings();
        current.policy.sync_mode = "managed".into();
        current.policy.managed = true;
        current.policy.fleet_signing_key = Some("test-public-key-not-a-credential".into());
        current.policy.master_config_version = Some(10);
        current.policy.locked_paths = vec!["privacy.telemetry.windowsDisabled".into()];
        let mut raw = serde_json::to_value(current).unwrap();
        raw["ideal"]["privacy"]["telemetry"]["windowsDisabled"] = json!(true);
        let previous = SETTINGS_CACHE
            .lock()
            .unwrap()
            .replace(serde_json::from_value(raw).unwrap());
        Self {
            _lock: lock,
            previous,
        }
    }
    fn current(&self) -> Value {
        serde_json::to_value(SETTINGS_CACHE.lock().unwrap().as_ref().unwrap()).unwrap()
    }
    fn deny(&self, mutation: Mutation) -> String {
        let before = self.current();
        let attempts = Cell::new(0);
        let result = apply_with(
            mutation,
            false,
            |_| {
                attempts.set(attempts.get() + 1);
                Ok(())
            },
            |_, _| panic!("denied mutation notified observers"),
        );
        let error = result.expect_err("unauthorized mutation reached persistence");
        assert_eq!(attempts.get(), 0, "authorization must precede every write");
        assert_eq!(
            self.current(),
            before,
            "denial must not replace cached state"
        );
        error
    }
}

#[test]
fn file_search_result_limit_renderer_patch_replace_and_import_accept_legacy_and_mixed_keys() {
    let current = create_default_settings();
    for search in [
        json!({"result_limit": 50}),
        json!({"result_limit": 500, "resultLimit": 50}),
    ] {
        let patch = json!({"app": {"fileSearch": search}});
        let mut replacement = serde_json::to_value(&current).unwrap();
        let file_search = replacement["app"]["fileSearch"].as_object_mut().unwrap();
        file_search.remove("resultLimit");
        for (key, value) in patch["app"]["fileSearch"].as_object().unwrap() {
            file_search.insert(key.clone(), value.clone());
        }
        for mutation in [
            Mutation::Patch(patch),
            Mutation::Replace(replacement.clone()),
            Mutation::Import(replacement.to_string()),
        ] {
            let proposed = prepare(&current, mutation).unwrap();
            assert_eq!(proposed.app.file_search.result_limit, 50);
            let saved = serde_json::to_value(proposed).unwrap();
            assert_eq!(saved["app"]["fileSearch"]["resultLimit"], 50);
            assert!(saved["app"]["fileSearch"].get("result_limit").is_none());
        }
    }
}

#[test]
fn file_search_result_limit_legacy_and_canonical_locks_deny_all_renderer_mutations() {
    let fixture = Fixture::managed();
    for lock in ["app.fileSearch.result_limit", "app.fileSearch.resultLimit"] {
        SETTINGS_CACHE
            .lock()
            .unwrap()
            .as_mut()
            .unwrap()
            .policy
            .locked_paths = vec![lock.into()];
        let before = fixture.current();
        for spelling in ["result_limit", "resultLimit"] {
            let patch = json!({"app": {"fileSearch": {(spelling): 50}}});
            let mut replacement = before.clone();
            let search = replacement["app"]["fileSearch"].as_object_mut().unwrap();
            search.remove("resultLimit");
            search.insert(spelling.into(), json!(50));
            for mutation in [
                Mutation::Patch(patch),
                Mutation::Replace(replacement.clone()),
                Mutation::Import(replacement.to_string()),
            ] {
                let error = fixture.deny(mutation);
                assert!(error.contains("locked by admin policy"), "{error}");
                assert_eq!(fixture.current()["policy"], before["policy"]);
            }
        }
    }
}

#[test]
fn file_search_result_limit_lock_queries_resolve_both_spellings_without_rewriting_policy() {
    let fixture = Fixture::managed();
    for lock in ["app.fileSearch.result_limit", "app.fileSearch.resultLimit"] {
        SETTINGS_CACHE
            .lock()
            .unwrap()
            .as_mut()
            .unwrap()
            .policy
            .locked_paths = vec![lock.into()];
        for query in ["app.fileSearch.result_limit", "app.fileSearch.resultLimit"] {
            assert!(super::super::is_path_locked(query).unwrap());
        }
        assert!(!super::super::is_path_locked("app.fileSearch.result_limit_extra").unwrap());
        assert_eq!(fixture.current()["policy"]["lockedPaths"], json!([lock]));
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        *SETTINGS_CACHE.lock().unwrap() = self.previous.take();
    }
}

#[test]
fn managed_startup_presentation_lock_blocks_patch_replace_and_import() {
    let fixture = Fixture::managed();
    SETTINGS_CACHE
        .lock()
        .unwrap()
        .as_mut()
        .unwrap()
        .policy
        .locked_paths = vec!["app.startSilentlyAtSignIn".into()];
    fixture.deny(Mutation::Patch(
        json!({"app":{"startSilentlyAtSignIn":false}}),
    ));
    let mut candidate = fixture.current();
    candidate["app"]["startSilentlyAtSignIn"] = json!(false);
    fixture.deny(Mutation::Replace(candidate.clone()));
    fixture.deny(Mutation::Import(candidate.to_string()));
}

#[test]
fn renderer_cannot_remove_management_or_the_pinned_key() {
    let fixture = Fixture::managed();
    fixture.deny(Mutation::Patch(json!({"policy": {
        "syncMode": "standalone", "managed": false, "lockedPaths": [], "fleetSigningKey": null
    }})));
}

#[test]
fn renderer_cannot_retarget_or_disable_managed_fleet() {
    let fixture = Fixture::managed();
    fixture.deny(Mutation::Patch(
        json!({"app": {"fleet": {"serverUrl": "http://example.invalid"}}}),
    ));
}

#[test]
fn full_replacement_cannot_bypass_a_locked_preference() {
    let fixture = Fixture::managed();
    let mut proposed = fixture.current();
    proposed["ideal"]["privacy"]["telemetry"]["windowsDisabled"] = json!(false);
    fixture.deny(Mutation::Replace(proposed));
}

#[test]
fn local_or_elevated_writes_cannot_disable_a_locked_monitor_reporter() {
    let fixture = Fixture::managed();
    {
        let mut state = SETTINGS_CACHE.lock().unwrap();
        let current = state.as_mut().unwrap();
        current.policy.locked_paths = vec!["security.monitorAlertReporting.remoteAccess".into()];
        current.ideal.security.monitor_alert_reporting.remote_access = Some(true);
    }
    fixture.deny(Mutation::Patch(json!({
        "ideal": { "security": { "monitorAlertReporting": { "remoteAccess": false } } }
    })));
}

#[test]
fn local_or_elevated_writes_cannot_disable_each_locked_extended_monitor_reporter() {
    for reporter in ["print", "usb", "dlp", "tamper"] {
        let fixture = Fixture::managed();
        {
            let mut state = SETTINGS_CACHE.lock().unwrap();
            let current = state.as_mut().unwrap();
            current.policy.locked_paths =
                vec![format!("security.monitorAlertReporting.{reporter}")];
            let reporting = &mut current.ideal.security.monitor_alert_reporting;
            match reporter {
                "print" => reporting.print = Some(true),
                "usb" => reporting.usb = Some(true),
                "dlp" => reporting.dlp = Some(true),
                "tamper" => reporting.tamper = Some(true),
                _ => unreachable!(),
            }
        }
        fixture.deny(Mutation::Patch(json!({
            "ideal": { "security": { "monitorAlertReporting": { (reporter): false } } }
        })));
    }
}

#[test]
fn imported_backup_cannot_bypass_a_locked_preference() {
    let fixture = Fixture::managed();
    let mut proposed = fixture.current();
    proposed["ideal"]["privacy"]["telemetry"]["windowsDisabled"] = json!(false);
    fixture.deny(Mutation::Import(serde_json::to_string(&proposed).unwrap()));
}

#[test]
fn a_pinned_key_still_enforces_locks_if_the_legacy_mode_is_standalone() {
    let fixture = Fixture::managed();
    SETTINGS_CACHE
        .lock()
        .unwrap()
        .as_mut()
        .unwrap()
        .policy
        .sync_mode = "standalone".into();
    fixture.deny(Mutation::Patch(
        json!({"ideal": {"privacy": {"telemetry": {"windowsDisabled": false}}}}),
    ));
}

#[test]
fn renderer_cannot_change_the_device_identity() {
    let fixture = Fixture::managed();
    fixture.deny(Mutation::Patch(
        json!({"deviceId": "44c166db-2071-4c12-8457-d8a0687b60c9"}),
    ));
}

#[test]
fn a_direct_json_import_has_the_same_size_limit_as_the_native_picker() {
    let fixture = Fixture::managed();
    let mut json = serde_json::to_string(&fixture.current()).unwrap();
    json.push_str(&" ".repeat(4 * 1024 * 1024));
    fixture.deny(Mutation::Import(json));
}

#[test]
fn the_existing_locked_patch_is_denied_before_writing() {
    let fixture = Fixture::managed();
    fixture.deny(Mutation::Patch(
        json!({"ideal": {"privacy": {"telemetry": {"windowsDisabled": false}}}}),
    ));
}

#[test]
fn a_managed_user_can_change_an_unlocked_preference() {
    let _fixture = Fixture::managed();
    let updated = apply_with(
        Mutation::Patch(json!({"app": {"theme": "light"}})),
        false,
        |_| Ok(()),
        |_, _| {},
    )
    .unwrap();
    assert_eq!(
        serde_json::to_value(updated).unwrap()["app"]["theme"],
        "light"
    );
}

#[test]
fn failed_persistence_invalidates_uncertain_cache_without_notifying_observers() {
    let _fixture = Fixture::managed();
    let result = apply_with(
        Mutation::Patch(json!({"app": {"theme": "light"}})),
        true,
        |_| Err("injected persistence failure".into()),
        |_, _| panic!("failed persistence notified observers"),
    );
    assert!(result.is_err());
    assert!(SETTINGS_CACHE.lock().unwrap().is_none());
}

#[test]
fn ancestor_replacement_cannot_reset_a_locked_subtree() {
    let fixture = Fixture::managed();
    SETTINGS_CACHE
        .lock()
        .unwrap()
        .as_mut()
        .unwrap()
        .policy
        .locked_paths = vec!["privacy.telemetry".into()];
    let mut proposed = fixture.current();
    proposed["ideal"]["privacy"]["telemetry"] = json!({});
    fixture.deny(Mutation::Replace(proposed));
}

#[test]
fn identical_locked_values_are_idempotent_but_changes_are_not() {
    let fixture = Fixture::managed();
    let before = fixture.current();
    let updated = apply_with(Mutation::Replace(before), false, |_| Ok(()), |_, _| {}).unwrap();
    assert_eq!(
        serde_json::to_value(updated).unwrap()["ideal"]["privacy"]["telemetry"]["windowsDisabled"],
        true
    );
}

#[test]
fn flows_alias_and_explicit_app_locks_cover_full_replacement() {
    let fixture = Fixture::managed();
    SETTINGS_CACHE
        .lock()
        .unwrap()
        .as_mut()
        .unwrap()
        .app
        .pro_flows = vec![json!({"name":"fixture-only"})];
    for lock in ["app.flows", "app.proFlows"] {
        SETTINGS_CACHE
            .lock()
            .unwrap()
            .as_mut()
            .unwrap()
            .policy
            .locked_paths = vec![lock.into()];
        let mut proposed = fixture.current();
        proposed["app"]["proFlows"] = json!([]);
        // A non-empty locked rule set cannot be replaced with an empty set.
        fixture.deny(Mutation::Replace(proposed));
    }
    SETTINGS_CACHE
        .lock()
        .unwrap()
        .as_mut()
        .unwrap()
        .policy
        .locked_paths = vec!["app.theme".into()];
    fixture.deny(Mutation::Patch(json!({"app": {"theme": "light"}})));
}

#[test]
fn runtime_session_observations_remain_writable_without_authority_changes() {
    let _fixture = Fixture::managed();
    let updated = apply_with(
        Mutation::Patch(json!({"app": {"fleet": {"privacyShieldSessionOwned": true}}})),
        false,
        |_| Ok(()),
        |_, _| {},
    )
    .unwrap();
    assert!(updated.app.fleet.privacy_shield_session_owned);
}

#[test]
fn local_look_away_preference_is_outside_fleet_shield_lock_and_bounded() {
    let mut current = create_default_settings();
    current.policy.sync_mode = "managed".into();
    current.policy.locked_paths = vec!["privacy.privacyShield".into()];
    let mut candidate = current.clone();
    candidate.app.local_privacy_shield_look_away_delay_seconds = Some(7);
    assert!(validate(&current, &candidate).is_ok());
    candidate.app.local_privacy_shield_look_away_delay_seconds = Some(301);
    assert!(validate(&current, &candidate).is_err());
    current.app.fleet.privacy_shield_policy_transaction =
        Some(crate::settings::ShieldPolicyTransaction {
            epoch_version: 1,
            epoch_signature_hash: "a".repeat(64),
            resolution_revision: 1,
            shield_revision: 1,
            attempt_id: "attempt".into(),
            was_running: true,
            was_fleet_owned: false,
            owner_session_id: Some(1),
            pre_pause_mode: None,
            pre_pause_camera_index: None,
            pre_pause_native_options: None,
            local_stop_requested: false,
            attempt_count: 1,
            retry_not_before_ms: 0,
            expected_hash: "hash".into(),
            last_stage: None,
        });
    let mut changed = current.clone();
    changed.app.local_privacy_shield_look_away_delay_seconds = Some(7);
    assert!(validate(&current, &changed).is_err());
}

#[test]
fn standalone_settings_remain_editable_and_import_preserves_device_identity() {
    let fixture = Fixture::managed();
    *SETTINGS_CACHE.lock().unwrap() = Some(create_default_settings());
    let before = fixture.current();
    let mut imported = before.clone();
    imported["deviceId"] = json!("a-backup-from-another-device");
    imported["createdAt"] = json!("2000-01-01T00:00:00Z");
    imported["app"]["theme"] = json!("light");
    let updated = apply_with(
        Mutation::Import(imported.to_string()),
        false,
        |_| Ok(()),
        |_, _| {},
    )
    .unwrap();
    let updated = serde_json::to_value(updated).unwrap();
    assert_eq!(updated["deviceId"], before["deviceId"]);
    assert_eq!(updated["createdAt"], before["createdAt"]);
    assert_eq!(updated["app"]["theme"], "light");
}

#[test]
fn local_shield_sensitivity_is_validated_outside_fleet_locks_and_frozen_during_policy_transition() {
    use crate::shield_sensitivity::LocalShieldSensitivity;
    let mut current = create_default_settings();
    current.policy.sync_mode = "managed".into();
    current.policy.locked_paths = vec!["privacy.privacyShield".into()];
    let mut candidate = current.clone();
    candidate.app.local_privacy_shield_sensitivity = Some(LocalShieldSensitivity {
        mode: Some("custom".into()),
        yaw_blur: Some(0.2),
        look_away_delay_seconds: Some(30),
        ..Default::default()
    });
    assert!(validate(&current, &candidate).is_ok());
    for bad in [
        LocalShieldSensitivity { mode: Some("loud".into()), ..Default::default() },
        LocalShieldSensitivity { look_away_delay_seconds: Some(31), ..Default::default() },
        LocalShieldSensitivity { yaw_blur: Some(f64::NAN), ..Default::default() },
    ] {
        let mut rejected = current.clone();
        rejected.app.local_privacy_shield_sensitivity = Some(bad);
        assert!(validate(&current, &rejected).is_err());
    }
    current.app.fleet.privacy_shield_policy_transaction =
        Some(crate::settings::ShieldPolicyTransaction {
            epoch_version: 1,
            epoch_signature_hash: "a".repeat(64),
            resolution_revision: 1,
            shield_revision: 1,
            attempt_id: "attempt".into(),
            was_running: true,
            was_fleet_owned: false,
            owner_session_id: Some(1),
            pre_pause_mode: None,
            pre_pause_camera_index: None,
            pre_pause_native_options: None,
            local_stop_requested: false,
            attempt_count: 1,
            retry_not_before_ms: 0,
            expected_hash: "hash".into(),
            last_stage: None,
        });
    assert!(validate(&current, &candidate).is_err());
}
