// src/lib/sidebarPanels.ts
//
// Which manifest-listed panels the left rail actually shows once the user's
// visibility settings are applied. Pure so a simulated first run can assert
// the same rule the Sidebar renders.

import type { PanelId } from "../types/panels";
import { canOpenFleetNavigation } from "./fleetNavigationAccess";
import { isPanelHiddenByPolicy, type RolloutAccess } from "./rolloutPolicy";
import { DEFAULT_ALWAYS_PANELS, DEFAULT_BORROWED_PANELS } from "./visibilityDefaults";

export interface SidebarPanelState {
  /** app.permanentlyHiddenPanels; unset means the defaults apply. */
  permanentlyHiddenPanels: readonly string[] | null | undefined;
  /** app.lockedPanelIds; only applied while Borrowed Mode is active. */
  lockedPanelIds: readonly string[] | null | undefined;
  borrowedActive: boolean;
  showUnlockedPanels: boolean;
  isAdmin: boolean | null | undefined;
  secretSettingsRevealed: boolean;
  /** Policy and administrator state; absent = nothing is hidden by policy. */
  rollout?: RolloutAccess;
}

export function isSidebarPanelShown(id: PanelId, state: SidebarPanelState): boolean {
  // Fleet is a device-administration surface. Do not show it to a standard
  // account, or before Windows reports this process's token.
  if (id === "fleet" && !canOpenFleetNavigation(state.isAdmin)) return false;

  // A managed PC hides Saved Sites, Flows, Productivity, Dev Tools and Secret Settings from staff. This
  // comes before the Secret Settings reveal below: policy outranks the 5x click.
  if (state.rollout && isPanelHiddenByPolicy(id, state.rollout)) return false;

  // Secret Settings is governed ONLY by the title-bar 5x brand-click reveal for
  // this session, never by Borrowed Mode or the always-hidden list: either
  // would make it (and Borrowed Mode) unreachable from the UI.
  if (id === "secret") return state.secretSettingsRevealed;

  const locked = state.borrowedActive ? (state.lockedPanelIds ?? DEFAULT_BORROWED_PANELS) : [];
  if (locked.includes(id) && !state.showUnlockedPanels) return false;

  const alwaysHidden: readonly string[] = state.permanentlyHiddenPanels ?? DEFAULT_ALWAYS_PANELS;
  return !alwaysHidden.includes(id);
}
