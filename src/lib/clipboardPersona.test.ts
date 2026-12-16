import { describe, expect, test } from "bun:test";
import { ALL_TOGGLES } from "../registry";
import type { ThreatPersona } from "../types/settings";
import {
  getToggleAudience,
  isFindingOfferedTo,
  isToggleOfferedTo,
  isToggleRowVisible,
  isToggleShownTo,
} from "./toggleAudience";
import { ACCESS_OPEN } from "./rolloutPolicy";
import { buildRadarReport } from "./radarScan";
import { mayAutoHeal } from "./autoHeal";
import { isPanelSurfaceVisible } from "./panelSurfaces";
import {
  ALL_LICENSED,
  AUDIENCES,
  DENSITIES,
  PERSONAS,
  PROFILE_SETS,
  settingsFor,
  toggle,
  toggleFindingIds,
} from "./toggleAudienceTestKit";

// Clipboard features belong to the Secure persona. Casual never sees a clipboard
// row, card, Fix All entry or radar nudge, in either density.
const clipboardToggles = ALL_TOGGLES.filter((t) =>
  [t.id, t.settingsPath, t.currentPath, t.enableCmd, t.disableCmd, t.statusCmd]
    .some((v) => typeof v === "string" && /clipboard/i.test(v)));

describe("clipboard features are Secure persona only", () => {
  test("the registry has exactly the three known clipboard toggles", () => {
    expect(clipboardToggles.map((t) => t.id).sort()).toEqual(["clipboardHistory", "clipboardHistoryOff", "cloudClipboard"]);
  });

  for (const { density, profiles, isServerSku } of AUDIENCES.filter((a) => a.persona === "casual")) {
    test(`casual + ${density} + [${profiles.join(", ")}]${isServerSku ? " on Server" : ""}: no clipboard toggle is shown, offered, healed or flagged`, () => {
      const settings = settingsFor("casual", density, profiles, isServerSku);
      const audience = getToggleAudience(settings, { canUse: ALL_LICENSED });
      const findings = toggleFindingIds(settings);
      for (const t of clipboardToggles) {
        expect([t.id, isToggleShownTo(audience, t)]).toEqual([t.id, false]);
        expect([t.id, isToggleRowVisible(t, audience)]).toEqual([t.id, false]);
        expect([t.id, isToggleOfferedTo(audience, t)]).toEqual([t.id, false]);
        expect([t.id, isFindingOfferedTo(audience, t.id)]).toEqual([t.id, false]);
        expect([t.id, isFindingOfferedTo(audience, `drift:${t.id}`)]).toEqual([t.id, false]);
        expect([t.id, findings.has(t.id)]).toEqual([t.id, false]);
        expect([t.id, mayAutoHeal(settings, t, ALL_LICENSED)]).toEqual([t.id, false]);
      }
    });
  }

  test("an unset persona (a fresh install) sees no clipboard toggle or Paste Monitor card in either density", () => {
    for (const density of DENSITIES) {
      const settings = settingsFor("secure", density, PROFILE_SETS[2]);
      delete (settings.app as { persona?: ThreatPersona }).persona;
      const audience = getToggleAudience(settings, { canUse: ALL_LICENSED });
      expect(clipboardToggles.filter((t) => isToggleShownTo(audience, t)).map((t) => t.id)).toEqual([]);
      expect(isPanelSurfaceVisible("clipboardGuard", audience)).toBe(false);
    }
  });

  test("secure + expert sees every clipboard toggle and Fix All carries the two it always did", () => {
    const settings = settingsFor("secure", "expert", PROFILE_SETS[2]);
    const audience = getToggleAudience(settings, { canUse: ALL_LICENSED, rollout: ACCESS_OPEN });
    expect(clipboardToggles.filter((t) => !isToggleShownTo(audience, t)).map((t) => t.id)).toEqual([]);
    expect(isToggleOfferedTo(audience, toggle("cloudClipboard"))).toBe(true);
    expect(isToggleOfferedTo(audience, toggle("clipboardHistoryOff"))).toBe(true);
    // clipboardHistory stays a manual switch: clipboardHistoryOff is the one Fix All applies.
    expect(isToggleOfferedTo(audience, toggle("clipboardHistory"))).toBe(false);
  });

  test("secure + guided keeps the two Privacy rows; the Tweaks duplicate stays Expert-only", () => {
    const audience = getToggleAudience(settingsFor("secure", "guided", PROFILE_SETS[0]), { canUse: ALL_LICENSED });
    expect(isToggleShownTo(audience, toggle("clipboardHistory"))).toBe(true);
    expect(isToggleShownTo(audience, toggle("cloudClipboard"))).toBe(true);
    expect(isToggleShownTo(audience, toggle("clipboardHistoryOff"))).toBe(false);
  });

  test("the Paste Monitor card is Secure only for every density and capability set", () => {
    for (const density of DENSITIES) {
      for (const profiles of PROFILE_SETS) {
        for (const persona of PERSONAS) {
          const audience = getToggleAudience(settingsFor(persona, density, profiles));
          expect([persona, density, isPanelSurfaceVisible("clipboardGuard", audience)])
            .toEqual([persona, density, persona === "secure"]);
        }
      }
    }
  });

  test("the Monitor tab itself still opens for Casual, so the other monitors stay", () => {
    const casualExpert = getToggleAudience(settingsFor("casual", "expert", PROFILE_SETS[0]));
    expect(isPanelSurfaceVisible("privacyMonitor", casualExpert)).toBe(true);
    const casualMonitoring = getToggleAudience(settingsFor("casual", "guided", PROFILE_SETS[2]));
    expect(isPanelSurfaceVisible("privacyMonitor", casualMonitoring)).toBe(true);
  });

  test("the Clipboard Secret Guard radar nudge is never raised for Casual", () => {
    for (const density of DENSITIES) {
      const settings = settingsFor("casual", density, PROFILE_SETS[2]);
      const report = buildRadarReport({ appSettings: settings, canUse: ALL_LICENSED });
      expect(report.findings.some((f) => f.id === "paste-monitor")).toBe(false);
    }
  });
});
