import type { LocalShieldSensitivity, ShieldSensitivityMode } from "../types/settings";

/** Fully resolved look-away profile. Mirrors `shield_sensitivity.rs`; the backend
 * resolves again at start, so these values drive the UI only. */
export interface ResolvedShieldSensitivity {
  mode: ShieldSensitivityMode;
  yawBlur: number;
  yawBlackout: number;
  lookAwayDelaySeconds: number;
  blurToBlackoutSeconds: number;
  awayGraceSeconds: number;
  edgeMargin: number;
  degenerateGraceFrames: number;
  presenceOnly: boolean;
  fullTurnGraceSeconds: number;
  /** Not user-editable: 0 for Strict, otherwise the Balanced value. */
  yawHysteresis: number;
}

type PresetMode = Exclude<ShieldSensitivityMode, "custom">;

/** Strict reproduces the detector's original constants exactly. */
export const SHIELD_SENSITIVITY_PRESETS: Record<PresetMode, ResolvedShieldSensitivity> = {
  strict: { mode: "strict", yawBlur: 0.12, yawBlackout: 0.46, lookAwayDelaySeconds: 0, blurToBlackoutSeconds: 0, awayGraceSeconds: 0, edgeMargin: 0.02, degenerateGraceFrames: 0, presenceOnly: false, fullTurnGraceSeconds: 0, yawHysteresis: 0 },
  balanced: { mode: "balanced", yawBlur: 0.2, yawBlackout: 0.5, lookAwayDelaySeconds: 3, blurToBlackoutSeconds: 30, awayGraceSeconds: 15, edgeMargin: 0.01, degenerateGraceFrames: 8, presenceOnly: false, fullTurnGraceSeconds: 8, yawHysteresis: 0.2 },
  relaxed: { mode: "relaxed", yawBlur: 0.28, yawBlackout: 0.55, lookAwayDelaySeconds: 6, blurToBlackoutSeconds: 60, awayGraceSeconds: 30, edgeMargin: 0, degenerateGraceFrames: 15, presenceOnly: false, fullTurnGraceSeconds: 15, yawHysteresis: 0.2 },
};

export const SHIELD_SENSITIVITY_MODES: readonly ShieldSensitivityMode[] = ["strict", "balanced", "relaxed", "custom"];

/** Slider bounds; the same limits are enforced in `shield_sensitivity.rs`. */
export const SHIELD_SENSITIVITY_LIMITS = {
  yawBlur: { min: 0.1, max: 0.35, step: 0.01 },
  yawBlackout: { min: 0.3, max: 0.6 },
  lookAwayDelaySeconds: { min: 0, max: 30, step: 1 },
  blurToBlackoutSeconds: { min: 0, max: 120, step: 5 },
  awayGraceSeconds: { min: 0, max: 60, step: 1 },
  edgeMargin: { min: 0, max: 0.03, step: 0.005 },
  degenerateGraceFrames: { min: 0, max: 30, step: 1 },
  fullTurnGraceSeconds: { min: 0, max: 30, step: 1 },
} as const;

const MIN_BLACKOUT_GAP = 0.05;
const LEGACY_DELAY_MAX = 300;

const hundredths = (value: number) => Math.round(value * 100) / 100;
const thousandths = (value: number) => Math.round(value * 1000) / 1000;

function clampNumber(value: number | null | undefined, min: number, max: number, fallback: number): number {
  return typeof value === "number" && Number.isFinite(value) ? Math.min(max, Math.max(min, value)) : fallback;
}

function clampInteger(value: number | null | undefined, min: number, max: number, fallback: number): number {
  return Math.round(clampNumber(value, min, max, fallback));
}

function finish(profile: ResolvedShieldSensitivity): ResolvedShieldSensitivity {
  const yawBlur = hundredths(profile.yawBlur);
  const yawBlackout = Math.max(hundredths(profile.yawBlackout), hundredths(yawBlur + MIN_BLACKOUT_GAP));
  return { ...profile, yawBlur, yawBlackout, edgeMargin: thousandths(profile.edgeMargin) };
}

function customProfile(stored: LocalShieldSensitivity): ResolvedShieldSensitivity {
  const base = SHIELD_SENSITIVITY_PRESETS.balanced;
  const limits = SHIELD_SENSITIVITY_LIMITS;
  return finish({
    mode: "custom",
    yawBlur: clampNumber(stored.yawBlur, limits.yawBlur.min, limits.yawBlur.max, base.yawBlur),
    yawBlackout: clampNumber(stored.yawBlackout, limits.yawBlackout.min, limits.yawBlackout.max, base.yawBlackout),
    lookAwayDelaySeconds: clampInteger(stored.lookAwayDelaySeconds, limits.lookAwayDelaySeconds.min, limits.lookAwayDelaySeconds.max, base.lookAwayDelaySeconds),
    blurToBlackoutSeconds: clampInteger(stored.blurToBlackoutSeconds, limits.blurToBlackoutSeconds.min, limits.blurToBlackoutSeconds.max, base.blurToBlackoutSeconds),
    awayGraceSeconds: clampInteger(stored.awayGraceSeconds, limits.awayGraceSeconds.min, limits.awayGraceSeconds.max, base.awayGraceSeconds),
    edgeMargin: clampNumber(stored.edgeMargin, limits.edgeMargin.min, limits.edgeMargin.max, base.edgeMargin),
    degenerateGraceFrames: clampInteger(stored.degenerateGraceFrames, limits.degenerateGraceFrames.min, limits.degenerateGraceFrames.max, base.degenerateGraceFrames),
    presenceOnly: stored.presenceOnly === true,
    fullTurnGraceSeconds: clampInteger(stored.fullTurnGraceSeconds, limits.fullTurnGraceSeconds.min, limits.fullTurnGraceSeconds.max, base.fullTurnGraceSeconds),
    yawHysteresis: base.yawHysteresis,
  });
}

/** What a local start will use: the new object wins, the legacy delay is a
 * migration input that keeps the Strict thresholds that user already had, and
 * nothing at all means Balanced. An unknown mode (a newer build) falls back to Strict. */
export function resolveShieldSensitivity(
  stored: LocalShieldSensitivity | null | undefined,
  legacyDelaySeconds?: number | null,
): ResolvedShieldSensitivity {
  if (stored) {
    switch (stored.mode ?? "balanced") {
      case "strict": return SHIELD_SENSITIVITY_PRESETS.strict;
      case "balanced": return SHIELD_SENSITIVITY_PRESETS.balanced;
      case "relaxed": return { ...SHIELD_SENSITIVITY_PRESETS.relaxed, presenceOnly: stored.presenceOnly === true };
      case "custom": return customProfile(stored);
      default: return SHIELD_SENSITIVITY_PRESETS.strict;
    }
  }
  if (typeof legacyDelaySeconds === "number" && Number.isFinite(legacyDelaySeconds)) {
    return { ...SHIELD_SENSITIVITY_PRESETS.strict, mode: "custom", lookAwayDelaySeconds: clampInteger(legacyDelaySeconds, 0, LEGACY_DELAY_MAX, 0) };
  }
  return SHIELD_SENSITIVITY_PRESETS.balanced;
}

/** The complete object to store: every key is explicit so a later patch cannot
 * leave a stale custom value behind. Presets store only the mode (and the
 * presence-only choice where it applies). */
export function shieldSensitivityToStored(profile: ResolvedShieldSensitivity): LocalShieldSensitivity {
  const presenceOnly = profile.mode === "relaxed" || profile.mode === "custom" ? profile.presenceOnly : null;
  if (profile.mode !== "custom") {
    return {
      mode: profile.mode, yawBlur: null, yawBlackout: null, lookAwayDelaySeconds: null, blurToBlackoutSeconds: null,
      awayGraceSeconds: null, edgeMargin: null, degenerateGraceFrames: null, presenceOnly, fullTurnGraceSeconds: null,
    };
  }
  return {
    mode: "custom", yawBlur: profile.yawBlur, yawBlackout: profile.yawBlackout, lookAwayDelaySeconds: profile.lookAwayDelaySeconds,
    blurToBlackoutSeconds: profile.blurToBlackoutSeconds, awayGraceSeconds: profile.awayGraceSeconds, edgeMargin: profile.edgeMargin,
    degenerateGraceFrames: profile.degenerateGraceFrames, presenceOnly, fullTurnGraceSeconds: profile.fullTurnGraceSeconds,
  };
}

/** Choosing a preset keeps the user's presence-only choice only where the backend honours it. */
export function selectShieldSensitivityMode(current: ResolvedShieldSensitivity, mode: ShieldSensitivityMode): ResolvedShieldSensitivity {
  if (mode === "custom") return { ...current, mode: "custom" };
  const preset = SHIELD_SENSITIVITY_PRESETS[mode];
  return mode === "relaxed" ? { ...preset, presenceOnly: current.presenceOnly } : preset;
}

/** Editing any fine-tune value turns the profile into Custom, starting from what was on screen. */
export function editShieldSensitivity(
  current: ResolvedShieldSensitivity,
  change: Partial<Omit<ResolvedShieldSensitivity, "mode">>,
): ResolvedShieldSensitivity {
  return customProfile(shieldSensitivityToStored({ ...current, ...change, mode: "custom" }));
}

/** A Fleet-bound machine always runs the strict detector defaults, so the
 * selector is shown read-only there. */
export function shieldSensitivityManagedByFleet(fleetEnabled: boolean): boolean {
  return fleetEnabled;
}
