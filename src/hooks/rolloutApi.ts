// Typed wrappers for the 3.7.0 rollout commands (policy lock view, administrator mode).
// Lives in src/hooks because raw invoke() is lint-restricted to that folder.
import { invoke } from "@tauri-apps/api/core";
import type { AdminModeEnd, AdminModeStatus, EffectivePolicy } from "../types/rollout";

export const getEffectivePolicy = () => invoke<EffectivePolicy>("get_effective_policy");
export const isSettingLocked = (name: string) => invoke<boolean>("is_setting_locked_cmd", { name });

/** `activity` = the person used the keyboard or mouse since the last call; it keeps the idle clock running. */
export const adminModeStatus = (activity = false) => invoke<AdminModeStatus>("admin_mode_status", { activity });
/** Opens Windows' own administrator prompt, then a separate window that runs as that administrator. */
export const adminModeUnlock = () => invoke<AdminModeStatus>("admin_mode_unlock");
/** `locked` = the calculator lock engaged; anything else is "Lock again". */
export const adminModeLock = (reason: Extract<AdminModeEnd, "locked" | "manual"> = "manual") =>
  invoke<AdminModeStatus>("admin_mode_lock", { reason });

/** Tauri event the backend emits when the session starts or ends. */
export const ADMIN_MODE_EVENT = "admin-mode-changed";
