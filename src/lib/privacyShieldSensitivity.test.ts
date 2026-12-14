import { describe, expect, test } from "bun:test";
import {
  SHIELD_SENSITIVITY_PRESETS,
  editShieldSensitivity,
  resolveShieldSensitivity,
  selectShieldSensitivityMode,
  shieldSensitivityToStored,
} from "./privacyShieldSensitivity";

describe("Privacy Shield look-away sensitivity presets", () => {
  test("strict is the detector's original constants and the preset table is pinned", () => {
    const { strict, balanced, relaxed } = SHIELD_SENSITIVITY_PRESETS;
    expect([strict.yawBlur, strict.yawBlackout, strict.lookAwayDelaySeconds, strict.blurToBlackoutSeconds, strict.awayGraceSeconds, strict.edgeMargin, strict.degenerateGraceFrames, strict.presenceOnly])
      .toEqual([0.12, 0.46, 0, 0, 0, 0.02, 0, false]);
    expect([strict.fullTurnGraceSeconds, strict.yawHysteresis]).toEqual([0, 0]);
    expect([balanced.yawBlur, balanced.yawBlackout, balanced.lookAwayDelaySeconds, balanced.blurToBlackoutSeconds, balanced.awayGraceSeconds, balanced.edgeMargin, balanced.degenerateGraceFrames])
      .toEqual([0.2, 0.5, 3, 30, 15, 0.01, 8]);
    expect([balanced.fullTurnGraceSeconds, balanced.yawHysteresis]).toEqual([8, 0.2]);
    expect([relaxed.yawBlur, relaxed.yawBlackout, relaxed.lookAwayDelaySeconds, relaxed.blurToBlackoutSeconds, relaxed.awayGraceSeconds, relaxed.edgeMargin, relaxed.degenerateGraceFrames])
      .toEqual([0.28, 0.55, 6, 60, 30, 0, 15]);
    expect([relaxed.fullTurnGraceSeconds, relaxed.yawHysteresis]).toEqual([15, 0.2]);
  });

  test("an unset preference is Balanced, and the legacy delay migrates onto the strict thresholds", () => {
    expect(resolveShieldSensitivity(undefined).mode).toBe("balanced");
    expect(resolveShieldSensitivity(null, null).mode).toBe("balanced");
    const migrated = resolveShieldSensitivity(null, 7);
    expect(migrated).toEqual({ ...SHIELD_SENSITIVITY_PRESETS.strict, mode: "custom", lookAwayDelaySeconds: 7 });
    expect(resolveShieldSensitivity(undefined, 0).lookAwayDelaySeconds).toBe(0);
    expect(resolveShieldSensitivity(undefined, 9999).lookAwayDelaySeconds).toBe(300);
  });

  test("the new object wins over the legacy delay and an unknown mode degrades to strict", () => {
    expect(resolveShieldSensitivity({ mode: "relaxed" }, 99)).toEqual(SHIELD_SENSITIVITY_PRESETS.relaxed);
    expect(resolveShieldSensitivity({}, 99).mode).toBe("balanced");
    expect(resolveShieldSensitivity({ mode: "paranoid" as never }).mode).toBe("strict");
  });

  test("presence-only is honoured only in relaxed and custom", () => {
    expect(resolveShieldSensitivity({ mode: "strict", presenceOnly: true }).presenceOnly).toBe(false);
    expect(resolveShieldSensitivity({ mode: "balanced", presenceOnly: true }).presenceOnly).toBe(false);
    expect(resolveShieldSensitivity({ mode: "relaxed", presenceOnly: true }).presenceOnly).toBe(true);
    expect(resolveShieldSensitivity({ mode: "custom", presenceOnly: true }).presenceOnly).toBe(true);
  });

  test("custom values are clamped, blank fields use Balanced and blackout stays above blur", () => {
    const wild = resolveShieldSensitivity({ mode: "custom", yawBlur: 9, yawBlackout: Number.NaN, lookAwayDelaySeconds: 999, blurToBlackoutSeconds: -4, awayGraceSeconds: 999, edgeMargin: 5, degenerateGraceFrames: 999, fullTurnGraceSeconds: 999 });
    expect([wild.yawBlur, wild.yawBlackout, wild.lookAwayDelaySeconds, wild.blurToBlackoutSeconds, wild.awayGraceSeconds, wild.edgeMargin, wild.degenerateGraceFrames, wild.fullTurnGraceSeconds])
      .toEqual([0.35, 0.5, 30, 0, 60, 0.03, 30, 30]);
    const blank = resolveShieldSensitivity({ mode: "custom" });
    expect(blank).toEqual({ ...SHIELD_SENSITIVITY_PRESETS.balanced, mode: "custom" });
    const tight = resolveShieldSensitivity({ mode: "custom", yawBlur: 0.33, yawBlackout: 0.34 });
    expect(tight.yawBlackout).toBeGreaterThanOrEqual(tight.yawBlur + 0.05 - 1e-9);
  });

  test("editing a fine-tune value turns the shown profile into Custom without moving the others", () => {
    const edited = editShieldSensitivity(SHIELD_SENSITIVITY_PRESETS.relaxed, { lookAwayDelaySeconds: 9 });
    expect(edited.mode).toBe("custom");
    expect(edited.lookAwayDelaySeconds).toBe(9);
    expect(edited.yawBlur).toBe(0.28);
    expect(edited.awayGraceSeconds).toBe(30);
  });

  test("picking a preset restores its values and keeps presence-only only where it applies", () => {
    const custom = { ...SHIELD_SENSITIVITY_PRESETS.balanced, mode: "custom" as const, presenceOnly: true, yawBlur: 0.3 };
    expect(selectShieldSensitivityMode(custom, "strict")).toEqual(SHIELD_SENSITIVITY_PRESETS.strict);
    expect(selectShieldSensitivityMode(custom, "balanced").presenceOnly).toBe(false);
    expect(selectShieldSensitivityMode(custom, "relaxed").presenceOnly).toBe(true);
    expect(selectShieldSensitivityMode(SHIELD_SENSITIVITY_PRESETS.strict, "custom")).toEqual({ ...SHIELD_SENSITIVITY_PRESETS.strict, mode: "custom" });
  });

  test("stored form is complete (explicit nulls), round-trips, and never stores stale custom values for a preset", () => {
    for (const mode of ["strict", "balanced", "relaxed"] as const) {
      const stored = shieldSensitivityToStored(SHIELD_SENSITIVITY_PRESETS[mode]);
      expect(stored.yawBlur).toBeNull();
      expect(stored.lookAwayDelaySeconds).toBeNull();
      expect(resolveShieldSensitivity(JSON.parse(JSON.stringify(stored)))).toEqual(SHIELD_SENSITIVITY_PRESETS[mode]);
    }
    const custom = editShieldSensitivity(SHIELD_SENSITIVITY_PRESETS.balanced, { yawBlur: 0.22, presenceOnly: true });
    expect(resolveShieldSensitivity(JSON.parse(JSON.stringify(shieldSensitivityToStored(custom))))).toEqual(custom);
  });
});
