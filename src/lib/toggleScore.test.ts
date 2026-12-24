import { describe, expect, test } from "bun:test";
import { ALL_TOGGLES } from "../registry";
import { setByPath, type ToggleDef } from "../types/toggles";
import type { AppSettings } from "../types/settings";
import type { Density } from "../types/persona";
import { getToggleAudience, isToggleUsableBy } from "./toggleAudience";
import { computeToggleScores } from "./toggleScore";

function settingsWith(density: Density, active: (toggle: ToggleDef) => boolean, capabilities = ["privacy"]): AppSettings {
  const settings: Record<string, unknown> = {
    app: { persona: "secure", density, capabilities, modules: { privacy: true, tweaks: true } },
    current: {},
  };
  for (const t of ALL_TOGGLES) {
    const on = active(t);
    setByPath(settings, t.currentPath, t.checkedWhen !== undefined ? (on ? t.checkedWhen : "Allow") : on);
  }
  return settings as unknown as AppSettings;
}

function scoresFor(settings: AppSettings) {
  const audience = getToggleAudience(settings, { canUse: () => true });
  return computeToggleScores(settings, ALL_TOGGLES, ALL_TOGGLES.filter((t) => isToggleUsableBy(audience, t)));
}

describe("privacy score over the toggles a user can use", () => {
  test("a Guided user who switches on every visible protection reaches the top score", () => {
    // Without the privacy capability only a few Windows Settings rows carry points.
    const guidedOnly = settingsWith("guided", () => false, ["network"]);
    const audience = getToggleAudience(guidedOnly, { canUse: () => true });
    const allVisibleOn = settingsWith("guided", (t) => isToggleUsableBy(audience, t), ["network"]);
    const scores = scoresFor(allVisibleOn);
    expect(scores.total).toBe(95);
    for (const category of ["telemetry", "surface", "hardening", "capabilities"]) {
      expect([category, scores.byCategory[category]]).toEqual([category, scores.maxByCategory[category]]);
    }
  });

  test("hidden rows count neither as points nor towards the maximum", () => {
    const onlyHiddenOn = settingsWith("guided", (t) => t.section === "security");
    const scores = scoresFor(onlyHiddenOn);
    expect(scores.total).toBe(0);
    const registryHardening = ALL_TOGGLES
      .filter((t) => t.privacyScoreCategory === "hardening")
      .reduce((sum, t) => sum + (t.privacyScore ?? 0), 0);
    expect(scores.maxByCategory.hardening < registryHardening).toBe(true);
  });

  test("a user who sees the whole registry keeps the unscaled point total", () => {
    const telemetryOnly = settingsWith("expert", (t) => t.id === "telemetry");
    const telemetry = ALL_TOGGLES.find((t) => t.id === "telemetry");
    const usableEverything = computeToggleScores(telemetryOnly, ALL_TOGGLES, ALL_TOGGLES);
    expect(usableEverything.total).toBe(telemetry?.privacyScore);
  });

  test("with nothing usable the score is zero, not a division error", () => {
    expect(computeToggleScores({}, ALL_TOGGLES, []).total).toBe(0);
    expect(computeToggleScores({}, ALL_TOGGLES, []).cleanupTotal).toBe(0);
  });
});
