// SPDX-License-Identifier: AGPL-3.0-or-later
//! Validation of the stored profile and the Start-PrivacyShield parameters.

use super::*;
use std::collections::HashMap;

/// Parameter names understood by `Start-PrivacyShield`.
pub(super) const PARAM_NAMES: [&str; 9] = [
    "YawBlurRatio",
    "YawBlackoutRatio",
    "EscalateBlackoutSeconds",
    "AwayGraceSeconds",
    "EdgeMargin",
    "DegenerateGraceFrames",
    "PresenceOnly",
    "FullTurnGraceSeconds",
    "YawHysteresis",
];

/// Reject a value a UI or script could never legitimately write.
pub fn validate(stored: &LocalShieldSensitivity) -> Result<(), String> {
    if let Some(mode) = stored.mode.as_deref() {
        if !matches!(mode, MODE_STRICT | MODE_BALANCED | MODE_RELAXED | MODE_CUSTOM) {
            return Err("Unknown Privacy Shield sensitivity mode".into());
        }
    }
    let float_ok = |value: Option<f64>, range: (f64, f64)| {
        value.is_none_or(|v| v.is_finite() && v >= range.0 && v <= range.1)
    };
    if !float_ok(stored.yaw_blur, YAW_BLUR) {
        return Err("Turn tolerance must be between 0.10 and 0.35".into());
    }
    if !float_ok(stored.yaw_blackout, YAW_BLACKOUT) {
        return Err("Full-turn threshold must be between 0.30 and 0.60".into());
    }
    if !float_ok(stored.edge_margin, EDGE_MARGIN) {
        return Err("Frame-edge margin must be between 0 and 0.03".into());
    }
    if stored
        .look_away_delay_seconds
        .is_some_and(|v| v > DELAY_SECONDS_MAX)
    {
        return Err("Look-away grace must be between 0 and 30 seconds".into());
    }
    if stored
        .blur_to_blackout_seconds
        .is_some_and(|v| v > ESCALATE_SECONDS_MAX)
    {
        return Err("Blur-to-blackout time must be between 0 and 120 seconds".into());
    }
    if stored
        .away_grace_seconds
        .is_some_and(|v| v > AWAY_GRACE_SECONDS_MAX)
    {
        return Err("Away grace must be between 0 and 60 seconds".into());
    }
    if stored
        .full_turn_grace_seconds
        .is_some_and(|v| v > FULL_TURN_GRACE_SECONDS_MAX)
    {
        return Err("Full-turn grace must be between 0 and 30 seconds".into());
    }
    if stored
        .degenerate_grace_frames
        .is_some_and(|v| v > DEGENERATE_FRAMES_MAX)
    {
        return Err("Unclear-face grace must be between 0 and 30 frames".into());
    }
    Ok(())
}

fn strip_params(params: &mut HashMap<String, String>) {
    for name in PARAM_NAMES {
        params.retain(|key, _| !key.eq_ignore_ascii_case(name));
    }
}

fn set(params: &mut HashMap<String, String>, name: &str, value: String) {
    params.retain(|key, _| !key.eq_ignore_ascii_case(name));
    params.insert(name.to_string(), value);
}

/// Make the Start-PrivacyShield parameters authoritative for sensitivity.
///
/// Any caller-supplied spelling is removed first. A Fleet-bound machine then
/// gets none (the detector's built-in defaults are Strict, and the Fleet delay
/// is already set by the caller). Otherwise the resolved profile is written,
/// including the look-away delay, which supersedes whatever the renderer sent.
pub fn apply_start_params(
    params: &mut HashMap<String, String>,
    stored: Option<&LocalShieldSensitivity>,
    legacy_delay_seconds: Option<u32>,
    fleet_bound: bool,
) {
    strip_params(params);
    if fleet_bound {
        return;
    }
    let resolved = resolve(stored, legacy_delay_seconds);
    set(
        params,
        "LookAwayDelaySeconds",
        resolved.look_away_delay_seconds.to_string(),
    );
    set(params, "YawBlurRatio", resolved.yaw_blur.to_string());
    set(params, "YawBlackoutRatio", resolved.yaw_blackout.to_string());
    set(
        params,
        "EscalateBlackoutSeconds",
        resolved.blur_to_blackout_seconds.to_string(),
    );
    set(
        params,
        "AwayGraceSeconds",
        resolved.away_grace_seconds.to_string(),
    );
    set(params, "EdgeMargin", resolved.edge_margin.to_string());
    set(
        params,
        "DegenerateGraceFrames",
        resolved.degenerate_grace_frames.to_string(),
    );
    set(params, "PresenceOnly", resolved.presence_only.to_string());
    set(
        params,
        "FullTurnGraceSeconds",
        resolved.full_turn_grace_seconds.to_string(),
    );
    set(params, "YawHysteresis", resolved.yaw_hysteresis.to_string());
}

