// What the 3.7.0 rollout policy means for the screens. Pure, so every rule is tested without a window.
// Mirrors src-tauri/commander-free/src/rollout_admin.rs; the backend is the control, this is the view.
import type { PanelId } from "../types/panels";
import type { AppSettings } from "../types/settings";
import type { AdminModeStatus, EffectivePolicy, PolicySource } from "../types/rollout";
import pagePolicy from "./policyPages.json";

export const MANAGED_BY_ORG_LABEL = "Managed by your organisation";
export const HIDDEN_BY_POLICY_MESSAGE = "This feature is turned off by your organisation. Ask your administrator.";
export const UPDATES_MANAGED_LABEL = "Updates: managed by IT";
export const UPDATES_MANAGED_DETAIL = "Your IT team installs WinCommander updates. Nothing to do here.";
export const LOCKED_WRITE_MESSAGE = "This setting is managed by your organisation and cannot be changed here.";
export const DNS_LOCKED_BY_POLICY_MESSAGE = "DNS settings are managed by your organisation (secure DNS policy) and cannot be changed here.";

export const NO_POLICY: EffectivePolicy = { values: {}, lockedByGroup: [], lockedByFleet: [] };
export const NO_ADMIN: AdminModeStatus = { active: false, available: false };

/** The feature groups policy can hide from staff; the value is the policy name. */
export const HIDE_POLICY = {
  lockdown: "HideLockdown",
  shred: "HideShred",
  traceWipes: "HideTraceWipes",
} as const;
export type HiddenFeature = keyof typeof HIDE_POLICY;

/**
 * Panels a managed PC hides from staff regardless of the person's own visibility choices:
 * Saved Sites, Flows, Productivity and the Secret Settings panel that could reveal them.
 */
export const STAFF_HIDDEN_PANELS = pagePolicy.staffHidden as readonly PanelId[];

/** Narrow flags that each hide one panel, with or without the staff profile (see policyPages.json). */
export const NARROW_PANEL_FLAGS = pagePolicy.narrowFlags as Readonly<Record<string, PanelId>>;

const PAGE_IDS = pagePolicy.pages as readonly string[];
const PROTECTED_PAGES = pagePolicy.protected as readonly string[];

/** Policy name for the page list (REG_SZ, comma-separated page ids). */
export const HIDDEN_PAGES_POLICY = "HiddenPages";

export interface HiddenPagesParse {
  /** Pages the list hides, in the order written, without repeats. */
  hidden: PanelId[];
  /** Entries that name no page (typos, pages of another version). */
  unknown: string[];
  /** Entries that name a page policy never hides (the dashboard and Settings). */
  protectedIds: string[];
}

/** Read the HiddenPages text: comma-separated page ids, case and spaces ignored. */
export function parseHiddenPages(raw: unknown): HiddenPagesParse {
  const out: HiddenPagesParse = { hidden: [], unknown: [], protectedIds: [] };
  if (typeof raw !== "string") return out;
  for (const part of raw.split(",")) {
    const id = part.trim().toLowerCase();
    if (!id) continue;
    if (PROTECTED_PAGES.includes(id)) { if (!out.protectedIds.includes(id)) out.protectedIds.push(id); continue; }
    if (!PAGE_IDS.includes(id)) { if (!out.unknown.includes(id)) out.unknown.push(id); continue; }
    if (!out.hidden.includes(id as PanelId)) out.hidden.push(id as PanelId);
  }
  return out;
}

export const ENFORCED_BLOCKLISTS_POLICY = "EnforcedBlocklists";
export const ENFORCED_PORT_BLOCKS_POLICY = "EnforcedPortBlocks";

function idList(policy: EffectivePolicy, name: string): string[] {
  const text = policy.values[name]?.value;
  if (typeof text !== "string") return [];
  const ids = text.split(",").map((part) => part.trim().toLowerCase().replace(/^blocklist\./, "")).filter(Boolean);
  return [...new Set(ids)];
}

/** Hosts blocklist ids an administrator enforces (the SYSTEM service applies them): shown on and locked in Network Control. */
export const enforcedBlocklistIds = (policy: EffectivePolicy): string[] => idList(policy, ENFORCED_BLOCKLISTS_POLICY);

/** Firewall port-block preset ids an administrator enforces (the SYSTEM service creates the rules). */
export const enforcedPortBlockIds = (policy: EffectivePolicy): string[] => idList(policy, ENFORCED_PORT_BLOCKS_POLICY);

function hiddenPagesFromPolicy(policy: EffectivePolicy): PanelId[] {
  return parseHiddenPages(policy.values[HIDDEN_PAGES_POLICY]?.value).hidden;
}

const FIX_ALL_EXCLUSIONS = pagePolicy.fixAllExclusions as Readonly<Record<string, readonly string[]>>;

/** Finding ids policy keeps out of the dashboard list and out of Fix All (FixAllExclude* flags that are on). */
export function policyExcludedFindingIds(policy: EffectivePolicy): string[] {
  return Object.entries(FIX_ALL_EXCLUSIONS).flatMap(([name, ids]) => (flagValue(policy, name) === true ? [...ids] : []));
}

/** Registry toggles a policy name locks. A name appears here only when the toggle exists. */
export const POLICY_LOCKED_TOGGLES: Readonly<Record<string, string>> = {
  telemetry: "LockTelemetryOff",
};

export function flagValue(policy: EffectivePolicy, name: string): boolean | undefined {
  const value = policy.values[name]?.value;
  if (typeof value === "boolean") return value;
  if (typeof value === "number") return value !== 0;
  return undefined;
}

export function isFeatureHiddenByPolicy(policy: EffectivePolicy, feature: HiddenFeature): boolean {
  return flagValue(policy, HIDE_POLICY[feature]) === true;
}

/**
 * A PC the rollout manages (Lane 4's definition, kept at integration): one of HideLockdown,
 * HideShred, HideTraceWipes is on, or EnableMachineMode is on, or UpdateSharePath is set. The
 * narrow panel / persona / tour / update flags act on their own item and do not make the whole PC
 * a staff PC. Mirrors `is_managed_profile` in src-tauri/commander-free/src/rollout_admin/session.rs.
 */
export function isManagedProfile(policy: EffectivePolicy): boolean {
  const share = policy.values.UpdateSharePath?.value;
  return (
    (Object.keys(HIDE_POLICY) as HiddenFeature[]).some((feature) => isFeatureHiddenByPolicy(policy, feature))
    || flagValue(policy, "EnableMachineMode") === true
    || (typeof share === "string" && share.trim().length > 0)
  );
}

export function isAdminModeAllowed(policy: EffectivePolicy): boolean {
  return flagValue(policy, "AdminModeAllowed") !== false;
}

export interface LockInfo {
  locked: boolean;
  source?: PolicySource;
}

/** A policy name locked by Group Policy or Fleet. Group Policy wins; the merge already decided. */
export function lockInfo(policy: EffectivePolicy, name: string): LockInfo {
  const entry = policy.values[name];
  return entry ? { locked: true, source: entry.source } : { locked: false };
}

/** A flag lock applies only while the policy value is on: `LockTelemetryOff` = 0 forces nothing. */
export function toggleLockInfo(policy: EffectivePolicy, toggleId: string): LockInfo {
  const name = POLICY_LOCKED_TOGGLES[toggleId];
  if (!name || flagValue(policy, name) !== true) return { locked: false };
  return lockInfo(policy, name);
}

export function sourceLabel(source: PolicySource | undefined): string {
  return source === "fleet" ? "Fleet" : "Group Policy";
}

export function lockTooltip(source: PolicySource | undefined): string {
  return `${MANAGED_BY_ORG_LABEL}. Set by ${sourceLabel(source)}; an administrator cannot change it here either.`;
}

export interface RolloutAccess {
  managed: boolean;
  adminActive: boolean;
  /** Managed PC, no administrator session: the restricted profile staff see. */
  staffRestricted: boolean;
  adminAvailable: boolean;
  /** Panels hidden from this person right now: the staff profile's four, the narrow panel flags and HiddenPages. */
  hiddenPanels: readonly PanelId[];
  /** Persona / interface are forced by policy (the staff profile, or the narrow flag alone). */
  forcesCasual: boolean;
  forcesGuided: boolean;
  tourSkipped: boolean;
  updatesManaged: boolean;
  /** EnforceWifiGuard: the guard counts as on whatever the stored setting says, and cannot be turned off here. */
  wifiGuardEnforced: boolean;
  policy: EffectivePolicy;
  admin: AdminModeStatus;
}

/** A narrow panel flag or HiddenPages hides something. Such a PC is not "managed", but an administrator session still reveals the pages. */
function hasPageHidingPolicy(policy: EffectivePolicy): boolean {
  return Object.keys(NARROW_PANEL_FLAGS).some((name) => flagValue(policy, name) === true)
    || hiddenPagesFromPolicy(policy).length > 0;
}

function policyHiddenPanels(policy: EffectivePolicy, staffRestricted: boolean, adminActive: boolean): PanelId[] {
  const hidden = new Set<PanelId>(staffRestricted ? STAFF_HIDDEN_PANELS : []);
  // Hiding a panel only changes what is shown (the lock never refused a user's edit), so an
  // administrator session lifts it, exactly as it lifts the staff profile.
  if (!adminActive) {
    for (const [name, panel] of Object.entries(NARROW_PANEL_FLAGS)) {
      if (flagValue(policy, name) === true) hidden.add(panel);
    }
    hiddenPagesFromPolicy(policy).forEach((panel) => hidden.add(panel));
  }
  return [...hidden];
}

export function deriveAccess(policy: EffectivePolicy, admin: AdminModeStatus): RolloutAccess {
  const managed = isManagedProfile(policy);
  const allowed = isAdminModeAllowed(policy);
  const adminActive = admin.active && allowed;
  const staffRestricted = managed && !adminActive;
  return {
    managed,
    adminActive,
    staffRestricted,
    adminAvailable: (managed || hasPageHidingPolicy(policy)) && !adminActive && admin.available && allowed,
    hiddenPanels: policyHiddenPanels(policy, staffRestricted, adminActive),
    // Persona, interface, tour and update flags are write-locks the backend enforces on administrators
    // too, so an administrator session does not lift them; only the staff profile does.
    forcesCasual: staffRestricted || flagValue(policy, "ForceCasualPersona") === true,
    forcesGuided: staffRestricted || flagValue(policy, "ForceGuidedInterface") === true,
    tourSkipped: staffRestricted || flagValue(policy, "SkipFirstRunTour") === true,
    updatesManaged: staffRestricted || flagValue(policy, "UpdatesManagedByIT") === true,
    wifiGuardEnforced: flagValue(policy, "EnforceWifiGuard") === true,
    policy,
    admin,
  };
}

export const ACCESS_OPEN: RolloutAccess = deriveAccess(NO_POLICY, NO_ADMIN);

/** Shown to this person right now? Hidden only while restricted. */
export function isFeatureShown(access: RolloutAccess, feature: HiddenFeature): boolean {
  return !(access.staffRestricted && isFeatureHiddenByPolicy(access.policy, feature));
}

export function isPanelHiddenByPolicy(id: PanelId, access: RolloutAccess): boolean {
  return access.hiddenPanels.includes(id);
}

/** Updates come from IT: no prompts, banners or buttons (staff profile, or UpdatesManagedByIT alone). */
export function areUpdatesManagedByIt(access: RolloutAccess): boolean {
  return access.updatesManaged;
}

/** The first-run tour and replays are skipped (staff profile, or SkipFirstRunTour alone). */
export function isTourSkippedByPolicy(access: RolloutAccess): boolean {
  return access.tourSkipped;
}

/** Casual persona and Guided interface are shown where policy forces them; the person's saved choice is untouched. */
export function applyStaffProfile(settings: AppSettings | null, access: RolloutAccess): AppSettings | null {
  if (!settings) return settings;
  const persona = access.forcesCasual ? "casual" : settings.app.persona;
  const density = access.forcesGuided ? "guided" : settings.app.density;
  if (persona === settings.app.persona && density === settings.app.density) return settings;
  return { ...settings, app: { ...settings.app, persona, density } };
}

/** Trace-wipe categories hidden for staff when `HideTraceWipes` is on (the reviewed forensic set). */
export function isCleanupCategoryHidden(
  categoryId: string,
  traceWipeIds: ReadonlySet<string>,
  access: RolloutAccess,
): boolean {
  return !isFeatureShown(access, "traceWipes") && traceWipeIds.has(categoryId);
}
