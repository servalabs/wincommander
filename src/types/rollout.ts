// Mirrors src-tauri/wincmd-rollout (policy.rs, admin.rs). Hand-written: the Rust types carry no
// ts-rs derive, so this file is not part of gen:types. Keep field names identical (camelCase).

export type PolicySource = "group" | "fleet";

export interface EffectiveEntry {
  value: boolean | number | string;
  source: PolicySource;
}

/** Only locked names appear in `values`; a name that is absent belongs to the user. */
export interface EffectivePolicy {
  values: Record<string, EffectiveEntry>;
  lockedByGroup: string[];
  lockedByFleet: string[];
}

export type AdminModeEnd = "idle" | "window_closed" | "locked" | "manual";

export interface AdminModeStatus {
  active: boolean;
  available: boolean;
  idleMinutes?: number;
  lastEnd?: AdminModeEnd;
}
