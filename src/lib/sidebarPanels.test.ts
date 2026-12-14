import { describe, expect, test } from "bun:test";
import { readFileSync } from "node:fs";
import { modulesForPersona, PERSONA_CONTROLLED_MODULES, type ModuleConfig } from "../types/modules";
import { getSidebarManifests, type PanelId } from "../types/panels";
import type { CapabilityBundle, Density } from "../types/persona";
import { getPersona, type AppSettings, type ThreatPersona } from "../types/settings";
import { getCapabilitiesForSettings, getDensityForSettings } from "./personaMigration";
import { isSidebarPanelShown } from "./sidebarPanels";
import { deriveAccess } from "./rolloutPolicy";
import { normalizeStartupSettings } from "./startupHydration";
import { DEFAULT_ALWAYS_PANELS } from "./visibilityDefaults";

// Owner rule: these are hidden on every install with no saved choice, until revealed in Secret Settings.
const ALWAYS_HIDDEN: PanelId[] = ["productivity", "server-apps", "flows", "dev"];
const WIDEST_CAPABILITIES: CapabilityBundle[] = ["privacy", "network", "monitoring", "safeguards"];

function rustDefaultHiddenPanels(): string[] {
  const source = readFileSync("src-tauri/commander-free/src/settings.rs", "utf8");
  const match = /const DEFAULT_PERMANENTLY_HIDDEN_PANELS: &\[&str\] = &\[([^\]]*)\];/.exec(source);
  if (!match) throw new Error("DEFAULT_PERMANENTLY_HIDDEN_PANELS not found in settings.rs");
  return [...match[1].matchAll(/"([^"]+)"/g)].map(([, id]) => id);
}

/** Startup hydration of a profile, as AppContext does before first paint. */
function hydrate(app: Record<string, unknown>): AppSettings {
  return normalizeStartupSettings({ app } as unknown as AppSettings);
}

/** The persona/interface choice as PersonaSwitch and the density switch persist it. */
function choose(settings: AppSettings, persona: ThreatPersona, density: Density): AppSettings {
  const seeded = modulesForPersona(persona);
  const modules: ModuleConfig = { ...settings.app.modules };
  for (const id of PERSONA_CONTROLLED_MODULES) modules[id] = seeded[id];
  return {
    ...settings,
    app: { ...settings.app, persona, density, capabilities: WIDEST_CAPABILITIES, modules },
  };
}

function railPanels(settings: AppSettings): PanelId[] {
  const ctx = {
    density: getDensityForSettings(settings),
    persona: getPersona(settings),
    profiles: new Set(getCapabilitiesForSettings(settings)),
    dependencies: new Set<string>(),
  };
  return getSidebarManifests(ctx)
    .map(({ id }) => id)
    .filter((id) => isSidebarPanelShown(id, {
      permanentlyHiddenPanels: settings.app.permanentlyHiddenPanels,
      lockedPanelIds: settings.app.lockedPanelIds,
      borrowedActive: false,
      showUnlockedPanels: false,
      isAdmin: true,
      secretSettingsRevealed: true,
    }));
}

const PERSONAS: ThreatPersona[] = ["casual", "secure"];
const DENSITIES: Density[] = ["guided", "expert"];

describe("always-hidden panels on a new install", () => {
  test("backend and frontend defaults name the same always-hidden panels", () => {
    expect(rustDefaultHiddenPanels()).toEqual(ALWAYS_HIDDEN);
    expect(DEFAULT_ALWAYS_PANELS).toEqual(ALWAYS_HIDDEN);
  });

  const firstRunProfiles: [string, Record<string, unknown>][] = [
    ["empty settings", {}],
    ["backend-seeded defaults", { permanentlyHiddenPanels: rustDefaultHiddenPanels() }],
  ];

  for (const [name, app] of firstRunProfiles) {
    for (const persona of PERSONAS) {
      for (const density of DENSITIES) {
        test(`${name}: ${persona} / ${density} rail omits Productivity, Saved Sites, Flows and Dev Tools`, () => {
          const rail = railPanels(choose(hydrate(app), persona, density));

          expect(rail).toContain("dashboard");
          for (const id of ALWAYS_HIDDEN) expect(rail).not.toContain(id);
        });
      }
    }
  }

  for (const modules of [undefined, null, {}]) {
    test(`app.modules ${JSON.stringify(modules)} does not reveal them before persona setup`, () => {
      const settings = hydrate({ modules });

      // First-run modules are all on, so hiding must not depend on module state.
      expect(settings.app.modules?.flows).toBe(true);
      expect(settings.app.modules?.productivity).toBe(true);
      const rail = railPanels(choose(settings, "secure", "expert"));
      for (const id of ALWAYS_HIDDEN) expect(rail).not.toContain(id);
    });
  }

  test("an explicit reveal in Secret Settings shows them", () => {
    const revealed = choose(hydrate({ permanentlyHiddenPanels: [] }), "secure", "expert");

    const rail = railPanels(revealed);
    // Dev Tools has no rail item (navTier hidden); its own shortcut is checked below.
    for (const id of ALWAYS_HIDDEN.filter((p) => p !== "dev")) expect(rail).toContain(id);
  });

  const shown = (id: string, permanentlyHiddenPanels: readonly string[] | null | undefined) => isSidebarPanelShown(id as PanelId, {
    permanentlyHiddenPanels, lockedPanelIds: [], borrowedActive: false, showUnlockedPanels: false, isAdmin: true, secretSettingsRevealed: true,
  });

  test("Dev Tools: unset is hidden, an explicit empty list shows it, an explicit list is respected", () => {
    expect(shown("dev", undefined)).toBe(false);
    expect(shown("dev", null)).toBe(false);
    expect(shown("dev", [])).toBe(true);
    expect(shown("dev", ["productivity", "server-apps", "flows"])).toBe(true);
    expect(shown("dev", ["dev"])).toBe(false);
    expect(shown("flows", ["dev"])).toBe(true);
  });

  test("the command palette uses the same default list as the sidebar and the Secret Settings table", () => {
    const source = (path: string) => readFileSync(path, "utf8");
    expect(source("src/components/GlobalCommandPalette.tsx")).toContain("permanentlyHiddenPanels ?? DEFAULT_ALWAYS_PANELS");
    expect(source("src/panels/secret/VisibilityTable.tsx")).toContain("permanentlyHiddenPanels ?? DEFAULT_ALWAYS_PANELS");
    expect(source("src/lib/sidebarPanels.ts")).toContain("permanentlyHiddenPanels ?? DEFAULT_ALWAYS_PANELS");
    expect(source("src/components/Sidebar.tsx")).toContain('isSidebarPanelShown("dev"');
  });

  test("the unhideable pages stay out of the default list", () => {
    expect(DEFAULT_ALWAYS_PANELS).not.toContain("dashboard");
    expect(DEFAULT_ALWAYS_PANELS).not.toContain("system-identity");
  });
});

describe("3.7.0 rollout: panels hidden by policy", () => {
  const state = {
    permanentlyHiddenPanels: [] as string[],
    lockedPanelIds: [] as string[],
    borrowedActive: false,
    showUnlockedPanels: false,
    isAdmin: true,
    secretSettingsRevealed: true,
  };
  const staff = deriveAccess(
    { values: { HideLockdown: { value: true, source: "group" } }, lockedByGroup: ["HideLockdown"], lockedByFleet: [] },
    { active: false, available: true },
  );
  const admin = deriveAccess(staff.policy, { active: true, available: true });

  test("staff lose Saved Sites, Flows, Productivity and Secret Settings even when the person revealed them", () => {
    for (const id of ["server-apps", "flows", "productivity", "secret"] as const) {
      expect(isSidebarPanelShown(id, { ...state, rollout: staff })).toBe(false);
    }
    expect(isSidebarPanelShown("dashboard", { ...state, rollout: staff })).toBe(true);
    expect(isSidebarPanelShown("privacy", { ...state, rollout: staff })).toBe(true);
  });

  test("an administrator session reveals them; no rollout state changes nothing", () => {
    for (const id of ["server-apps", "flows", "productivity", "secret"] as const) {
      expect(isSidebarPanelShown(id, { ...state, rollout: admin })).toBe(true);
      expect(isSidebarPanelShown(id, state)).toBe(true);
    }
  });
});

describe("3.7.0 rollout: a narrow panel flag alone (no staff profile)", () => {
  const state = {
    permanentlyHiddenPanels: [] as string[],
    lockedPanelIds: [] as string[],
    borrowedActive: false,
    showUnlockedPanels: false,
    isAdmin: true,
    secretSettingsRevealed: true,
  };
  const flagsOnly = deriveAccess(
    { values: { HideFlowsPanel: { value: true, source: "fleet" } }, lockedByGroup: [], lockedByFleet: ["HideFlowsPanel"] },
    { active: false, available: false },
  );

  test("Flows disappears from the rail although the person revealed it; the other three stay", () => {
    expect(flagsOnly.managed).toBe(false);
    expect(isSidebarPanelShown("flows", { ...state, rollout: flagsOnly })).toBe(false);
    for (const id of ["server-apps", "productivity", "secret", "privacy"] as const) {
      expect(isSidebarPanelShown(id, { ...state, rollout: flagsOnly })).toBe(true);
    }
  });
});
