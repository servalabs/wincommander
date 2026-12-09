import type { PanelId } from "../types/panels";
import type { AppSettings } from "../types/settings";
import { getPersona } from "../types/settings";
import { getToggleById } from "../registry";
import { getModuleForPanel, isModuleEnabled, type ModuleConfig } from "../types/modules";
import { getByPath, getToggleVisibility, type Tier, type ToggleDef } from "../types/toggles";
import { getCapabilitiesForSettings, getDensityForSettings } from "./personaMigration";
import { isPanelSurfaceVisible, type PanelSurface } from "./panelSurfaces";
import { isVisible, type VisibilityCtx } from "./visibility";
import { toggleLockInfo, type RolloutAccess } from "./rolloutPolicy";
import { getRolloutAccess } from "./rolloutStore";

/** False only when the probe confirmed the product the toggle controls is absent. */
export function isToggleApplicable(
  appSettings: AppSettings | null | undefined,
  toggle: ToggleDef,
): boolean {
  if (!toggle.applicableWhen || !appSettings) return true;
  return getByPath(appSettings, toggle.applicableWhen) !== false;
}

interface SectionPlacement {
  panel: PanelId;
  /** Panel area that renders the section; omitted = always rendered with its panel. */
  surface?: PanelSurface;
  requiresServerSku?: boolean;
}

/**
 * Where each registry section is rendered (src/panels/privacy and
 * src/panels/tweaks). A section missing here is rendered nowhere, so its
 * toggles are never shown or offered ("rdp" has backend commands but no panel).
 */
export const TOGGLE_SECTION_PLACEMENT: Readonly<Record<string, SectionPlacement>> = {
  tracking: { panel: "privacy", surface: "privacyControls" },
  capabilities: { panel: "privacy", surface: "privacyControls" },
  argus: { panel: "privacy", surface: "privacyMonitor" },
  ui: { panel: "tweaks" },
  performance: { panel: "tweaks" },
  power: { panel: "tweaks" },
  gpu: { panel: "tweaks", surface: "tweaksExpert" },
  os: { panel: "tweaks", surface: "tweaksExpert" },
  boot: { panel: "tweaks", surface: "tweaksExpert" },
  security: { panel: "tweaks", surface: "tweaksExpert" },
  ai: { panel: "tweaks" },
  exploitProtection: { panel: "tweaks", surface: "tweaksExpert" },
  // ContextMenuIntegrationCard.
  "radar-only": { panel: "tweaks", surface: "tweaksExpert" },
  server: { panel: "tweaks", requiresServerSku: true },
};

/** Everything that decides whether a toggle reaches this user, built once per pass. */
export interface ToggleAudience extends VisibilityCtx {
  modules: ModuleConfig | undefined;
  isServerSku: boolean;
  canUse: (tier: Tier) => boolean;
  /** Settings the audience was built from; used for product-applicability gates. */
  settings: AppSettings | null | undefined;
  /** Group Policy / Fleet locks and the administrator session (3.7.0 rollout). */
  rollout: RolloutAccess;
  /** Staff on a managed PC cannot run administrator-only changes, so Fix All skips them. */
  skipAdminOnly: boolean;
}

/** Without a licence check, only free toggles are usable (fail closed). */
const FREE_ONLY = (tier: Tier) => tier === "free";

export function getToggleAudience(
  appSettings: AppSettings | null | undefined,
  options: {
    canUse?: (tier: Tier) => boolean;
    dependencies?: Set<string>;
    /** Defaults to the shared rollout state. */
    rollout?: RolloutAccess;
    /** Whether this window runs with an administrator token. Unknown counts as not elevated. */
    isAdmin?: boolean | null;
  } = {},
): ToggleAudience {
  const rollout = options.rollout ?? getRolloutAccess();
  return {
    density: getDensityForSettings(appSettings),
    persona: getPersona(appSettings),
    profiles: new Set(getCapabilitiesForSettings(appSettings)),
    dependencies: options.dependencies ?? new Set(),
    modules: appSettings?.app?.modules,
    isServerSku: appSettings?.current?.tweaks?.server?.isServerSku === true,
    canUse: options.canUse ?? FREE_ONLY,
    settings: appSettings,
    rollout,
    skipAdminOnly: rollout.staffRestricted && options.isAdmin !== true,
  };
}

function getPlacement(toggle: ToggleDef): SectionPlacement | undefined {
  return toggle.section ? TOGGLE_SECTION_PLACEMENT[toggle.section] : undefined;
}

/**
 * Whether a toggle row is rendered for this visibility context: its own
 * density/persona/capability gates plus its section's panel gate. Panels,
 * search and the command palette use this, and so does every path below.
 */
export function isToggleRowVisible(toggle: ToggleDef, ctx: VisibilityCtx): boolean {
  const placement = getPlacement(toggle);
  if (!placement) return false;
  if (placement.surface && !isPanelSurfaceVisible(placement.surface, ctx)) return false;
  return isVisible(getToggleVisibility(toggle, ctx.profiles), ctx);
}

/** Row visibility plus the environment gates of its panel: module switched on, Server-only tab. */
export function isToggleShownTo(audience: ToggleAudience, toggle: ToggleDef): boolean {
  const placement = getPlacement(toggle);
  if (!placement) return false;
  const moduleId = getModuleForPanel(placement.panel);
  if (moduleId && !isModuleEnabled(audience.modules, moduleId)) return false;
  if (placement.requiresServerSku && !audience.isServerSku) return false;
  if (!isToggleApplicable(audience.settings, toggle)) return false;
  return isToggleRowVisible(toggle, audience);
}

/** Shown and switchable by this user: the basis for scores and Auto Heal. */
export function isToggleUsableBy(audience: ToggleAudience, toggle: ToggleDef): boolean {
  // A value Group Policy or Fleet locked cannot be switched here, by anyone.
  if (toggleLockInfo(audience.rollout.policy, toggle.id).locked) return false;
  return isToggleShownTo(audience, toggle) && audience.canUse(toggle.tier);
}

/**
 * The single gate for Needs Attention, Fix All, automatic Fix All and drift
 * repair: a toggle the user cannot see, cannot switch, or that is excluded
 * from Fix All is never listed or applied there.
 */
export function isToggleOfferedTo(audience: ToggleAudience, toggle: ToggleDef): boolean {
  if (toggle.excludeFromFixAll) return false;
  if (toggle.excludeFromFixAllPersonas?.includes(audience.persona)) return false;
  if (audience.skipAdminOnly && toggle.needsAdmin) return false;
  return isToggleUsableBy(audience, toggle);
}

/**
 * Finding-level form of isToggleOfferedTo for Needs Attention entries.
 * Toggle findings (`<id>` and `drift:<id>`) obey the toggle gate; findings
 * that are not registry toggles (updates, dependencies, cleanup runs) carry
 * their own conditions and pass through.
 */
export function isFindingOfferedTo(audience: ToggleAudience, findingId: string): boolean {
  const toggle = getToggleById(findingId.replace(/^drift:/, ""));
  return !toggle || isToggleOfferedTo(audience, toggle);
}
