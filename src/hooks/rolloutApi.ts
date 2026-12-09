// Typed wrappers for the 3.7.0 rollout commands (policy lock view, administrator mode).
import { invoke } from "@tauri-apps/api/core";
import type { AdminModeStatus, EffectivePolicy } from "../types/rollout";

export const getEffectivePolicy = () => invoke<EffectivePolicy>("get_effective_policy");
export const isSettingLocked = (name: string) => invoke<boolean>("is_setting_locked_cmd", { name });
export const adminModeStatus = () => invoke<AdminModeStatus>("admin_mode_status");
export const adminModeUnlock = () => invoke<AdminModeStatus>("admin_mode_unlock");
export const adminModeLock = () => invoke<AdminModeStatus>("admin_mode_lock");
