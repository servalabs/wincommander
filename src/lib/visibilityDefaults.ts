// src/lib/visibilityDefaults.ts
//
// Default panel / feature visibility, applied ONLY when the user has never
// configured it (the stored setting is undefined/null). An explicit array —
// even an empty one — means the user set it and overrides these.
//
// Kept in ONE place so the sidebar, the Secret Settings table, the command
// palette, and every borrowed-mode consumer agree on the starting state.
//
// Semantics requested by the owner:
//   • Productivity + Saved Sites (server-apps) + Flows + Dev Tools (dev) → hidden ALWAYS by
//     default, for every persona and density, until revealed from the Secret
//     Settings visibility table. Every other panel starts visible. (Secret
//     Settings itself is hidden-until-revealed via its own 5×-click gate.)
//   • When Borrowed Mode is active, only dashboard / tweaks / apps / system-identity
//     remain visible; all other panels are hidden.
//   • Borrowed Mode also conceals the dashboard's alternate views, all
//     notification surfaces, and the sidebar's persona/interface controls.
//   • Right-sidebar: only Search remains when borrowed; all other quick
//     actions are hidden.

// Panels hidden while Borrowed Mode is active. Everything except the four
// "safe" panels (dashboard, tweaks, apps, system-identity).
import type { PanelId } from "../types/panels";

// "secret" is intentionally absent — it is gated solely by the title-bar
// 5× brand-click reveal, never by Borrowed Mode (see Sidebar.tsx).
export const DEFAULT_BORROWED_PANELS = [
  "privacy",
  "network",
  "cleanup",
  "vault",
  "private-mesh",
  "server-apps",
  "productivity",
  "flows",
  "fleet",
  "dev",
] satisfies PanelId[];

// An explicit persisted array, including an empty one, is always respected.
// Must equal DEFAULT_PERMANENTLY_HIDDEN_PANELS in commander-free settings.rs,
// which seeds every new profile: emptying both in 3.6.0 exposed these panels.
// A profile saved by 3.6.0-3.6.9 holds an explicit `[]`; the backend adds all
// four to it once on upgrade (hiddenPanelDefaultsRevision), after which an
// explicit reveal is kept.
export const DEFAULT_ALWAYS_PANELS = ["productivity", "server-apps", "flows", "dev"] satisfies PanelId[];

// Extra surfaces hidden when borrowed. This covers the dashboard's alternate
// views, every notification surface, and the sidebar's persona/interface
// controls as well as the sensitive quick actions.
export const DEFAULT_BORROWED_EXTRAS: string[] = [
  "risk-matrix",
  "more-products",
  "notif-bell",
  "popup-alerts",
  "desktop-alerts",
  "sidebar-preferences",
  "license-panel",
  "tour",
  "action:ai-advisor",
  "action:dismount",
  "action:delete",
  "action:scrubMeta",
  "action:lockdown",
  "engines-section",
];

// AI Advisor starts hidden until explicitly enabled in Secret Settings.
export const DEFAULT_ALWAYS_HIDDEN_SIDEBAR_ACTIONS = ["ai-advisor"];

export function sidebarHiddenActions(actions: readonly string[] | undefined, showAdvisor: boolean | undefined): string[] {
  const hidden = new Set(actions ?? DEFAULT_ALWAYS_HIDDEN_SIDEBAR_ACTIONS);
  if (!showAdvisor) hidden.add("ai-advisor");
  return [...hidden];
}
