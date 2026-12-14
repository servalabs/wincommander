// SPDX-License-Identifier: AGPL-3.0-or-later
//! Local Privacy Shield look-away sensitivity.
//!
//! One preference object, `app.localPrivacyShieldSensitivity`, lives in the
//! user-local `app` settings. It is NOT part of the Fleet policy or the signed
//! `ShieldNativeOptions` wire contract, so a Fleet epoch can neither overwrite
//! it nor be confused by it.
//!
//! Resolution (new value wins, legacy is only a migration input):
//! 1. `localPrivacyShieldSensitivity` present -> its preset or custom values;
//! 2. else the legacy `localPrivacyShieldLookAwayDelaySeconds` -> Strict
//!    thresholds with that delay (exactly what such a user had before);
//! 3. else Balanced.
//!
//! Fleet-bound machines never use any of this: the start path strips every
//! sensitivity parameter, so the detector runs its built-in Strict defaults.

use serde::{Deserialize, Serialize};

pub const MODE_STRICT: &str = "strict";
pub const MODE_BALANCED: &str = "balanced";
pub const MODE_RELAXED: &str = "relaxed";
pub const MODE_CUSTOM: &str = "custom";

const YAW_BLUR: (f64, f64) = (0.10, 0.35);
const YAW_BLACKOUT: (f64, f64) = (0.30, 0.60);
const MIN_BLACKOUT_GAP: f64 = 0.05;
const DELAY_SECONDS_MAX: u32 = 30;
const LEGACY_DELAY_SECONDS_MAX: u32 = 300;
const ESCALATE_SECONDS_MAX: u32 = 120;
const AWAY_GRACE_SECONDS_MAX: u32 = 60;
const EDGE_MARGIN: (f64, f64) = (0.0, 0.03);
const DEGENERATE_FRAMES_MAX: u32 = 30;
const FULL_TURN_GRACE_SECONDS_MAX: u32 = 30;


/// What is stored. Every field is optional so an absent or partial object
/// degrades to the preset, and an unknown future field is ignored.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LocalShieldSensitivity {
    /// `strict` | `balanced` | `relaxed` | `custom`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mode: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub yaw_blur: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub yaw_blackout: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub look_away_delay_seconds: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub blur_to_blackout_seconds: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub away_grace_seconds: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub edge_margin: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub degenerate_grace_frames: Option<u32>,
    /// Honoured only in `relaxed` and `custom`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub presence_only: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub full_turn_grace_seconds: Option<u32>,
}

/// The values the detector is started with.
#[derive(Debug, Clone, PartialEq)]
pub struct ResolvedSensitivity {
    pub mode: &'static str,
    pub yaw_blur: f64,
    pub yaw_blackout: f64,
    pub look_away_delay_seconds: u32,
    pub blur_to_blackout_seconds: u32,
    pub away_grace_seconds: u32,
    pub edge_margin: f64,
    pub degenerate_grace_frames: u32,
    pub presence_only: bool,
    pub full_turn_grace_seconds: u32,
    /// Not user-editable: 0 for Strict, otherwise the Balanced value.
    pub yaw_hysteresis: f64,
}

/// Strict reproduces the detector's pre-sensitivity constants exactly.
pub fn preset(mode: &str) -> ResolvedSensitivity {
    match mode {
        MODE_STRICT => ResolvedSensitivity {
            mode: MODE_STRICT,
            yaw_blur: 0.12,
            yaw_blackout: 0.46,
            look_away_delay_seconds: 0,
            blur_to_blackout_seconds: 0,
            away_grace_seconds: 0,
            edge_margin: 0.02,
            degenerate_grace_frames: 0,
            presence_only: false,
            full_turn_grace_seconds: 0,
            yaw_hysteresis: 0.0,
        },
        MODE_RELAXED => ResolvedSensitivity {
            mode: MODE_RELAXED,
            yaw_blur: 0.28,
            yaw_blackout: 0.55,
            look_away_delay_seconds: 6,
            blur_to_blackout_seconds: 60,
            away_grace_seconds: 30,
            edge_margin: 0.0,
            degenerate_grace_frames: 15,
            presence_only: false,
            full_turn_grace_seconds: 15,
            yaw_hysteresis: 0.2,
        },
        // Balanced, and the base every custom profile starts from.
        _ => ResolvedSensitivity {
            mode: MODE_BALANCED,
            yaw_blur: 0.20,
            yaw_blackout: 0.50,
            look_away_delay_seconds: 3,
            blur_to_blackout_seconds: 30,
            away_grace_seconds: 15,
            edge_margin: 0.01,
            degenerate_grace_frames: 8,
            presence_only: false,
            full_turn_grace_seconds: 8,
            yaw_hysteresis: 0.2,
        },
    }
}

fn clamp_f64(value: Option<f64>, range: (f64, f64), fallback: f64) -> f64 {
    match value {
        Some(v) if v.is_finite() => v.clamp(range.0, range.1),
        _ => fallback,
    }
}

fn clamp_u32(value: Option<u32>, max: u32, fallback: u32) -> u32 {
    value.map_or(fallback, |v| v.min(max))
}

/// Keeps float drift (0.1 + 0.08) off the detector command line.
fn hundredths(value: f64) -> f64 {
    (value * 100.0).round() / 100.0
}

fn finish(mut resolved: ResolvedSensitivity) -> ResolvedSensitivity {
    resolved.yaw_blur = hundredths(resolved.yaw_blur);
    resolved.yaw_blackout = hundredths(resolved.yaw_blackout);
    resolved.edge_margin = hundredths(resolved.edge_margin);
    if resolved.yaw_blackout < resolved.yaw_blur + MIN_BLACKOUT_GAP {
        resolved.yaw_blackout = hundredths(resolved.yaw_blur + MIN_BLACKOUT_GAP);
    }
    resolved
}

fn custom(stored: &LocalShieldSensitivity) -> ResolvedSensitivity {
    let base = preset(MODE_BALANCED);
    finish(ResolvedSensitivity {
        mode: MODE_CUSTOM,
        yaw_blur: clamp_f64(stored.yaw_blur, YAW_BLUR, base.yaw_blur),
        yaw_blackout: clamp_f64(stored.yaw_blackout, YAW_BLACKOUT, base.yaw_blackout),
        look_away_delay_seconds: clamp_u32(
            stored.look_away_delay_seconds,
            DELAY_SECONDS_MAX,
            base.look_away_delay_seconds,
        ),
        blur_to_blackout_seconds: clamp_u32(
            stored.blur_to_blackout_seconds,
            ESCALATE_SECONDS_MAX,
            base.blur_to_blackout_seconds,
        ),
        away_grace_seconds: clamp_u32(
            stored.away_grace_seconds,
            AWAY_GRACE_SECONDS_MAX,
            base.away_grace_seconds,
        ),
        edge_margin: clamp_f64(stored.edge_margin, EDGE_MARGIN, base.edge_margin),
        degenerate_grace_frames: clamp_u32(
            stored.degenerate_grace_frames,
            DEGENERATE_FRAMES_MAX,
            base.degenerate_grace_frames,
        ),
        presence_only: stored.presence_only.unwrap_or(false),
        full_turn_grace_seconds: clamp_u32(
            stored.full_turn_grace_seconds,
            FULL_TURN_GRACE_SECONDS_MAX,
            base.full_turn_grace_seconds,
        ),
        yaw_hysteresis: base.yaw_hysteresis,
    })
}

/// Resolve what a local (non-Fleet-bound) start should use.
pub fn resolve(
    stored: Option<&LocalShieldSensitivity>,
    legacy_delay_seconds: Option<u32>,
) -> ResolvedSensitivity {
    if let Some(stored) = stored {
        return match stored.mode.as_deref() {
            Some(MODE_STRICT) => preset(MODE_STRICT),
            Some(MODE_BALANCED) | None => preset(MODE_BALANCED),
            Some(MODE_RELAXED) => {
                let mut relaxed = preset(MODE_RELAXED);
                relaxed.presence_only = stored.presence_only.unwrap_or(false);
                relaxed
            }
            Some(MODE_CUSTOM) => custom(stored),
            // A mode written by a newer build: fall back to today's behaviour.
            Some(_) => preset(MODE_STRICT),
        };
    }
    if let Some(delay) = legacy_delay_seconds {
        // Migration input: the legacy delay on top of the thresholds that user
        // already had (Strict), not a silent switch to the new default.
        let mut migrated = preset(MODE_STRICT);
        migrated.mode = MODE_CUSTOM;
        migrated.look_away_delay_seconds = delay.min(LEGACY_DELAY_SECONDS_MAX);
        return migrated;
    }
    preset(MODE_BALANCED)
}

#[path = "shield_sensitivity_launch.rs"]
mod launch;
pub use launch::{apply_start_params, validate};
#[cfg(test)]
use launch::PARAM_NAMES;

#[cfg(test)]
#[path = "shield_sensitivity_tests.rs"]
mod tests;
