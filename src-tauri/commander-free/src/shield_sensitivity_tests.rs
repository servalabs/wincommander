use super::*;
use std::collections::HashMap;

fn stored(mode: &str) -> LocalShieldSensitivity {
    LocalShieldSensitivity {
        mode: Some(mode.into()),
        ..Default::default()
    }
}

#[test]
fn strict_is_the_exact_pre_sensitivity_behaviour() {
    let strict = preset(MODE_STRICT);
    assert_eq!(
        (
            strict.yaw_blur,
            strict.yaw_blackout,
            strict.look_away_delay_seconds,
            strict.blur_to_blackout_seconds,
            strict.away_grace_seconds,
            strict.edge_margin,
            strict.degenerate_grace_frames,
            strict.presence_only
        ),
        (0.12, 0.46, 0, 0, 0, 0.02, 0, false)
    );
    assert_eq!((strict.full_turn_grace_seconds, strict.yaw_hysteresis), (0, 0.0));
}

#[test]
fn preset_table_is_pinned() {
    let balanced = preset(MODE_BALANCED);
    assert_eq!(
        (
            balanced.yaw_blur,
            balanced.look_away_delay_seconds,
            balanced.blur_to_blackout_seconds,
            balanced.yaw_blackout,
            balanced.away_grace_seconds,
            balanced.edge_margin,
            balanced.degenerate_grace_frames
        ),
        (0.20, 3, 30, 0.50, 15, 0.01, 8)
    );
    assert_eq!((balanced.full_turn_grace_seconds, balanced.yaw_hysteresis), (8, 0.2));
    let relaxed = preset(MODE_RELAXED);
    assert_eq!(
        (
            relaxed.yaw_blur,
            relaxed.look_away_delay_seconds,
            relaxed.blur_to_blackout_seconds,
            relaxed.yaw_blackout,
            relaxed.away_grace_seconds,
            relaxed.edge_margin,
            relaxed.degenerate_grace_frames
        ),
        (0.28, 6, 60, 0.55, 30, 0.0, 15)
    );
    assert_eq!((relaxed.full_turn_grace_seconds, relaxed.yaw_hysteresis), (15, 0.2));
}

#[test]
fn absent_setting_is_balanced_and_legacy_delay_keeps_strict_thresholds() {
    assert_eq!(resolve(None, None).mode, MODE_BALANCED);
    let migrated = resolve(None, Some(7));
    assert_eq!(migrated.mode, MODE_CUSTOM);
    assert_eq!(migrated.look_away_delay_seconds, 7);
    assert_eq!(
        (migrated.yaw_blur, migrated.yaw_blackout, migrated.edge_margin),
        (0.12, 0.46, 0.02)
    );
    assert_eq!(migrated.blur_to_blackout_seconds, 0);
    assert_eq!(resolve(None, Some(0)).look_away_delay_seconds, 0);
    assert_eq!(resolve(None, Some(9999)).look_away_delay_seconds, 300);
}

#[test]
fn new_object_wins_over_the_legacy_delay() {
    let resolved = resolve(Some(&stored(MODE_RELAXED)), Some(99));
    assert_eq!(resolved.mode, MODE_RELAXED);
    assert_eq!(resolved.look_away_delay_seconds, 6);
    // An object with no mode is still "the new setting": Balanced.
    assert_eq!(
        resolve(Some(&LocalShieldSensitivity::default()), Some(99)).mode,
        MODE_BALANCED
    );
}

#[test]
fn unknown_mode_from_a_newer_build_degrades_to_strict() {
    assert_eq!(resolve(Some(&stored("paranoid")), None).mode, MODE_STRICT);
}

#[test]
fn presence_only_applies_to_relaxed_and_custom_only() {
    for mode in [MODE_STRICT, MODE_BALANCED] {
        let mut s = stored(mode);
        s.presence_only = Some(true);
        assert!(!resolve(Some(&s), None).presence_only, "{mode}");
    }
    for mode in [MODE_RELAXED, MODE_CUSTOM] {
        let mut s = stored(mode);
        s.presence_only = Some(true);
        assert!(resolve(Some(&s), None).presence_only, "{mode}");
    }
}

#[test]
fn custom_values_are_clamped_and_blackout_stays_above_blur() {
    let wild = LocalShieldSensitivity {
        mode: Some(MODE_CUSTOM.into()),
        yaw_blur: Some(9.0),
        yaw_blackout: Some(f64::NAN),
        look_away_delay_seconds: Some(9999),
        blur_to_blackout_seconds: Some(9999),
        away_grace_seconds: Some(9999),
        edge_margin: Some(-1.0),
        degenerate_grace_frames: Some(9999),
        presence_only: None,
        full_turn_grace_seconds: Some(9999),
    };
    let r = resolve(Some(&wild), None);
    assert_eq!(r.yaw_blur, 0.35);
    assert_eq!(r.yaw_blackout, 0.50);
    assert_eq!(r.full_turn_grace_seconds, 30);
    assert_eq!(
        (r.look_away_delay_seconds, r.blur_to_blackout_seconds, r.away_grace_seconds),
        (30, 120, 60)
    );
    assert_eq!((r.edge_margin, r.degenerate_grace_frames), (0.0, 30));
    let tight = LocalShieldSensitivity {
        mode: Some(MODE_CUSTOM.into()),
        yaw_blur: Some(0.33),
        yaw_blackout: Some(0.34),
        ..Default::default()
    };
    let r = resolve(Some(&tight), None);
    assert!(r.yaw_blackout >= r.yaw_blur + 0.05 - 1e-9);
}

#[test]
fn custom_blank_fields_fall_back_to_balanced_values() {
    let r = resolve(Some(&stored(MODE_CUSTOM)), None);
    let balanced = preset(MODE_BALANCED);
    assert_eq!(
        (r.yaw_blur, r.look_away_delay_seconds, r.away_grace_seconds),
        (balanced.yaw_blur, balanced.look_away_delay_seconds, balanced.away_grace_seconds)
    );
}

#[test]
fn validation_rejects_values_no_ui_writes() {
    assert!(validate(&LocalShieldSensitivity::default()).is_ok());
    assert!(validate(&stored(MODE_CUSTOM)).is_ok());
    for bad in [
        LocalShieldSensitivity { mode: Some("loud".into()), ..Default::default() },
        LocalShieldSensitivity { yaw_blur: Some(0.05), ..Default::default() },
        LocalShieldSensitivity { yaw_blur: Some(f64::NAN), ..Default::default() },
        LocalShieldSensitivity { yaw_blackout: Some(0.9), ..Default::default() },
        LocalShieldSensitivity { edge_margin: Some(0.5), ..Default::default() },
        LocalShieldSensitivity { look_away_delay_seconds: Some(31), ..Default::default() },
        LocalShieldSensitivity { blur_to_blackout_seconds: Some(121), ..Default::default() },
        LocalShieldSensitivity { away_grace_seconds: Some(61), ..Default::default() },
        LocalShieldSensitivity { degenerate_grace_frames: Some(31), ..Default::default() },
        LocalShieldSensitivity { full_turn_grace_seconds: Some(31), ..Default::default() },
    ] {
        assert!(validate(&bad).is_err(), "{bad:?}");
    }
}

#[test]
fn json_round_trip_ignores_unknown_fields_and_omits_unset_ones() {
    let parsed: LocalShieldSensitivity =
        serde_json::from_str(r#"{"mode":"relaxed","presenceOnly":true,"futureKnob":1}"#).unwrap();
    assert_eq!(parsed.mode.as_deref(), Some("relaxed"));
    assert_eq!(parsed.presence_only, Some(true));
    let text = serde_json::to_string(&stored(MODE_BALANCED)).unwrap();
    assert_eq!(text, r#"{"mode":"balanced"}"#);
    // f64 round-trips without f32 style noise.
    let value = LocalShieldSensitivity { yaw_blur: Some(0.12), ..Default::default() };
    assert!(serde_json::to_string(&value).unwrap().contains("0.12}"));
}

fn caller_params() -> HashMap<String, String> {
    HashMap::from([
        ("yawblurratio".to_string(), "0.35".to_string()),
        ("PRESENCEONLY".to_string(), "true".to_string()),
        ("LookAwayDelaySeconds".to_string(), "99".to_string()),
        ("Camera".to_string(), "0".to_string()),
    ])
}

#[test]
fn local_start_writes_the_resolved_profile_over_caller_values() {
    let mut params = caller_params();
    apply_start_params(&mut params, None, None, false);
    assert_eq!(params["YawBlurRatio"], "0.2");
    assert_eq!(params["YawBlackoutRatio"], "0.5");
    assert_eq!(params["LookAwayDelaySeconds"], "3");
    assert_eq!(params["EscalateBlackoutSeconds"], "30");
    assert_eq!(params["AwayGraceSeconds"], "15");
    assert_eq!(params["EdgeMargin"], "0.01");
    assert_eq!(params["DegenerateGraceFrames"], "8");
    assert_eq!(params["PresenceOnly"], "false");
    assert_eq!(params["FullTurnGraceSeconds"], "8");
    assert_eq!(params["YawHysteresis"], "0.2");
    assert_eq!(params["Camera"], "0");
    assert!(!params.contains_key("yawblurratio"));
    assert!(!params.contains_key("PRESENCEONLY"));
}

#[test]
fn strict_local_start_matches_the_detector_defaults() {
    let mut params = HashMap::new();
    apply_start_params(&mut params, Some(&stored(MODE_STRICT)), None, false);
    assert_eq!(params["YawBlurRatio"], "0.12");
    assert_eq!(params["YawBlackoutRatio"], "0.46");
    assert_eq!(params["LookAwayDelaySeconds"], "0");
    assert_eq!(params["EscalateBlackoutSeconds"], "0");
    assert_eq!(params["AwayGraceSeconds"], "0");
    assert_eq!(params["EdgeMargin"], "0.02");
    assert_eq!(params["DegenerateGraceFrames"], "0");
    assert_eq!(params["PresenceOnly"], "false");
    assert_eq!(params["FullTurnGraceSeconds"], "0");
    assert_eq!(params["YawHysteresis"], "0");
}

#[test]
fn fleet_bound_start_gets_no_sensitivity_and_keeps_the_fleet_delay() {
    let mut params = caller_params();
    params.insert("LookAwayDelaySeconds".into(), "10".into());
    apply_start_params(&mut params, Some(&stored(MODE_RELAXED)), Some(3), true);
    for name in PARAM_NAMES {
        assert!(
            !params.keys().any(|key| key.eq_ignore_ascii_case(name)),
            "{name} must not reach a Fleet-bound detector"
        );
    }
    assert_eq!(params["LookAwayDelaySeconds"], "10");
    assert_eq!(params["Camera"], "0");
}

#[test]
fn hundredths_rounding_prevents_float_noise_on_the_command_line() {
    let drifting = LocalShieldSensitivity {
        mode: Some(MODE_CUSTOM.into()),
        yaw_blur: Some(0.1 + 0.08),
        ..Default::default()
    };
    let mut params = HashMap::new();
    apply_start_params(&mut params, Some(&drifting), None, false);
    assert_eq!(params["YawBlurRatio"], "0.18");
}
