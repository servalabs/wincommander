import { isVisible, type Visibility, type VisibilityCtx } from "./visibility";

/**
 * Panel areas whose presence depends on the visibility context. The panels
 * render them with isPanelSurfaceVisible, and Needs Attention / Fix All use
 * the same entries, so an item is only ever offered where it can be seen.
 * Each surface is shown when any one of its visibilities matches.
 */
export const PANEL_SURFACES = {
  /** Privacy > Privacy & Tracking and App Capabilities tabs. */
  privacyControls: [{ capability: ["privacy"] }],
  /** Privacy > Monitor tab (also revealed while the guided tour runs). */
  privacyMonitor: [{ capability: ["monitoring"] }, { minDensity: "expert" }],
  /** Privacy > Monitor > Paste Monitor / clipboard guard card: Secure persona only, on top of the Monitor tab. */
  clipboardGuard: [{ minPersona: "secure" }],
  /** Privacy > Monitor > Browser Hardening (also revealed during the tour). */
  browserHardening: [{ minDensity: "expert" }],
  /** Network > blocklists and DNS protection. */
  networkProtection: [{ capability: ["network"] }],
  /** Windows Settings tabs and cards reserved for the Expert interface. */
  tweaksExpert: [{ minDensity: "expert" }],
} as const satisfies Record<string, readonly Visibility[]>;

export type PanelSurface = keyof typeof PANEL_SURFACES;

export function isPanelSurfaceVisible(surface: PanelSurface, ctx: VisibilityCtx): boolean {
  return PANEL_SURFACES[surface].some((visibility: Visibility) => isVisible(visibility, ctx));
}
