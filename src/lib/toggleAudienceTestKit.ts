import { ALL_TOGGLES, getToggleById } from "../registry";
import { setByPath, type ToggleDef } from "../types/toggles";
import type { AppSettings, ThreatPersona } from "../types/settings";
import type { CapabilityBundle, Density } from "../types/persona";
import { buildRadarReport } from "./radarScan";

/** Shared fixtures for the toggle audience tests (toggleAudience.test.ts and clipboardPersona.test.ts). */
export const PERSONAS: ThreatPersona[] = ["casual", "secure"];
export const DENSITIES: Density[] = ["guided", "expert"];
export const PROFILE_SETS: CapabilityBundle[][] = [
  ["privacy"],
  ["network"],
  ["privacy", "network", "monitoring", "safeguards"],
];
export const ALL_LICENSED = () => true;
const UNCHECKED = "__unchecked__";

export function toggle(id: string): ToggleDef {
  const found = getToggleById(id);
  if (!found) throw new Error(`missing toggle ${id}`);
  return found;
}

/** Every toggle is wanted ON but reported OFF, so each one would become a
 *  recommendation and a drift finding if any path let it through. */
export function settingsFor(
  persona: ThreatPersona,
  density: Density,
  capabilities: CapabilityBundle[],
  isServerSku = true,
): AppSettings {
  const settings: Record<string, unknown> = {
    app: {
      persona,
      density,
      experienceLevel: density === "expert" ? "advanced" : "standard",
      capabilities,
      modules: { privacy: true, tweaks: true, network: true, cleanup: true },
      firstRunComplete: true,
      autoHeal: true,
    },
    ideal: {},
    current: {},
  };
  for (const t of ALL_TOGGLES) {
    setByPath(settings, t.settingsPath, t.checkedWhen ?? true);
    setByPath(settings, t.currentPath, t.checkedWhen !== undefined ? UNCHECKED : false);
  }
  setByPath(settings, "current.tweaks.server.isServerSku", isServerSku);
  return settings as unknown as AppSettings;
}

export function toggleFindingIds(settings: AppSettings): Set<string> {
  return new Set(buildRadarReport({ appSettings: settings, canUse: ALL_LICENSED }).findings
    .map((finding) => finding.id.replace(/^drift:/, ""))
    .filter((id) => getToggleById(id)));
}

export const AUDIENCES = PERSONAS.flatMap((persona) => DENSITIES.flatMap((density) =>
  PROFILE_SETS.flatMap((profiles) => [true, false].map((isServerSku) => ({ persona, density, profiles, isServerSku })))));
