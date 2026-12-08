import { describe, expect, test } from "bun:test";
import type { VisibilityCtx } from "../lib/visibility";
import { DEFAULT_ALWAYS_PANELS, DEFAULT_BORROWED_PANELS } from "../lib/visibilityDefaults";
import { getSidebarManifests, PANEL_MANIFESTS } from "./panels";

describe("panel IA manifest", () => {

  test("visibility defaults only reference reachable panel manifests", () => {
    const reachable = new Set(PANEL_MANIFESTS.map((panel) => panel.id));

    for (const panelId of [...DEFAULT_ALWAYS_PANELS, ...DEFAULT_BORROWED_PANELS]) {
      expect(reachable.has(panelId)).toBe(true);
    }
  });

  test("capability tier entries obey the resolver while primary cover IA stays stable", () => {
    const guided: VisibilityCtx = {
      density: "guided",
      persona: "casual",
      profiles: new Set(),
      dependencies: new Set(),
    };
    const network: VisibilityCtx = {
      ...guided,
      profiles: new Set(["network"]),
    };
    const expert: VisibilityCtx = {
      ...guided,
      density: "expert",
    };

    expect(getSidebarManifests(guided).map((panel) => panel.label)).toEqual([
      "Dashboard",
      "Windows Settings",
      "Privacy Settings",
      "System Cleanup",
      "Maintenance",
      "Network Control",
      "Packages & Apps",
      "Productivity",
      "Secure Storage",
      "Flows",
      "Secret Settings",
      "Settings",
    ]);
    expect(getSidebarManifests(network).map((panel) => panel.label)).toContain("Private Network");
    expect(getSidebarManifests(expert).map((panel) => panel.label)).not.toContain("Fleet");
    expect(PANEL_MANIFESTS.some((panel) => panel.id === "fleet")).toBe(true);
    // AI Advisor + Search Files are right-sidebar launchers (navTier "hidden"),
    // so neither appears on the left rail even at expert density (owner 2026-06-09).
    expect(getSidebarManifests(expert).map((panel) => panel.label)).not.toContain("AI Advisor");
    expect(getSidebarManifests(expert).map((panel) => panel.label)).not.toContain("Search Files");
  });
});
