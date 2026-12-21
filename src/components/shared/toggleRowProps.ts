import type { ToggleDef } from "../../types/toggles";
import type { PolicySource } from "../../types/rollout";
import { lockTooltip, MANAGED_BY_ORG_LABEL } from "../../lib/rolloutPolicy";

export type ToggleRiskFlags = {
  needsAdmin: boolean;
  irreversible: boolean;
  reducesSecurity: boolean;
  proOnly: boolean;
};

export interface ToggleRowInputs {
  toggle: ToggleDef;
  label: string;
  baseDescription: string;
  checked: boolean;
  pending: boolean;
  orgLocked: boolean;
  /** Who locked it, when Group Policy or Fleet did; unset for the older admin-config lock. */
  lockSource?: PolicySource;
  needsElevation: boolean;
  extraDisabled: boolean;
  isAdmin: boolean;
}

// At most 16 distinct flag combinations exist, so interning gives every row with the
// same flags one shared object and lets a memoized tile skip re-rendering.
const riskFlagCache = new Map<string, ToggleRiskFlags>();

export function internRiskFlags(flags: ToggleRiskFlags): ToggleRiskFlags {
  const key = `${+flags.needsAdmin}${+flags.irreversible}${+flags.reducesSecurity}${+flags.proOnly}`;
  let cached = riskFlagCache.get(key);
  if (!cached) {
    cached = {
      needsAdmin: flags.needsAdmin,
      irreversible: flags.irreversible,
      reducesSecurity: flags.reducesSecurity,
      proOnly: flags.proOnly,
    };
    riskFlagCache.set(key, cached);
  }
  return cached;
}

export function toggleRowDescription(
  toggle: ToggleDef,
  baseDescription: string,
  needsElevation: boolean,
  isAdmin: boolean,
): string {
  if (needsElevation) return `${baseDescription} Requires an administrator.`;
  if (toggle.capabilityKey && !isAdmin) {
    return `${baseDescription} Current Windows account only; administrator policies still apply.`;
  }
  return baseDescription;
}

/** Derives the props a UniversalToggle row receives; every value is a primitive or an interned object. */
export function deriveToggleRowProps(input: ToggleRowInputs) {
  const { toggle } = input;
  return {
    label: input.label,
    description: toggleRowDescription(toggle, input.baseDescription, input.needsElevation, input.isAdmin),
    checked: input.checked,
    loading: input.pending,
    disabled: input.pending || input.orgLocked || input.needsElevation || input.extraDisabled,
    managedByOrg: input.orgLocked,
    managedTooltip: input.orgLocked ? (input.lockSource ? lockTooltip(input.lockSource) : MANAGED_BY_ORG_LABEL) : undefined,
    riskLevel: (toggle.irreversible || toggle.reducesSecurity || toggle.proOnly ? "high" : "low") as "high" | "low",
    riskFlags: internRiskFlags({
      needsAdmin: toggle.needsAdmin,
      irreversible: toggle.irreversible,
      reducesSecurity: toggle.reducesSecurity,
      proOnly: toggle.proOnly,
    }),
  };
}
