// What the 3.7.0 rollout policy means for the screens. Pure, so every rule is tested without a window.
// Mirrors src-tauri/commander-free/src/rollout_admin.rs; the backend is the control, this is the view.
import type { PanelId } from "../types/panels";
import type { AppSettings } from "../types/settings";
import type { AdminModeStatus, EffectivePolicy, PolicySource } from "../types/rollout";

export const MANAGED_BY_ORG_LABEL = "Managed by your organisation";
export const HIDDEN_BY_POLICY_MESSAGE = "This feature is turned off by your organisation. Ask your administrator.";
export const UPDATES_MANAGED_LABEL = "Updates: managed by IT";
export const UPDATES_MANAGED_DETAIL = "Your IT team installs WinCommander updates. Nothing to do here.";
export const LOCKED_WRITE_MESSAGE = "This setting is managed by your organisation and cannot be changed here.";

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
export const STAFF_HIDDEN_PANELS: readonly PanelId[] = ["server-apps", "flows", "productivity", "secret"];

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
  policy: EffectivePolicy;
  admin: AdminModeStatus;
}

export function deriveAccess(policy: EffectivePolicy, admin: AdminModeStatus): RolloutAccess {
  const managed = isManagedProfile(policy);
  const adminActive = admin.active && isAdminModeAllowed(policy);
  return {
    managed,
    adminActive,
    staffRestricted: managed && !adminActive,
    adminAvailable: managed && !adminActive && admin.available && isAdminModeAllowed(policy),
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
  return access.staffRestricted && STAFF_HIDDEN_PANELS.includes(id);
}

/** Updates come from IT on a managed PC: no prompts, banners or buttons for staff. */
export function areUpdatesManagedByIt(access: RolloutAccess): boolean {
  return access.staffRestricted;
}

/** The first-run tour and replays are skipped for staff. */
export function isTourSkippedByPolicy(access: RolloutAccess): boolean {
  return access.staffRestricted;
}

/** Staff are always shown the Casual persona and the Guided interface; the person's saved choice is untouched. */
export function applyStaffProfile(settings: AppSettings | null, access: RolloutAccess): AppSettings | null {
  if (!settings || !access.staffRestricted) return settings;
  if (settings.app.persona === "casual" && settings.app.density === "guided") return settings;
  return { ...settings, app: { ...settings.app, persona: "casual", density: "guided" } };
}

/** Trace-wipe categories hidden for staff when `HideTraceWipes` is on (the reviewed forensic set). */
export function isCleanupCategoryHidden(
  categoryId: string,
  traceWipeIds: ReadonlySet<string>,
  access: RolloutAccess,
): boolean {
  return !isFeatureShown(access, "traceWipes") && traceWipeIds.has(categoryId);
}
