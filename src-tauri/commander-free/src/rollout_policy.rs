// SPDX-License-Identifier: AGPL-3.0-or-later
// src-tauri/commander-free/src/rollout_policy.rs
//
// LANE 3 owns this file, gpo_policy.rs and resources/gpo/*.
// Contract-facing policy view (names from wincmd_rollout::POLICY_REGISTRY). The registry
// reader, cache and merge live in gpo_policy; this file adapts them to the commands the
// skeleton registered. Group Policy, else Fleet, else the user's own setting.

use wincmd_rollout::EffectivePolicy;

/// Group Policy, else Fleet, else the user's own setting. Returns only locked names.
#[tauri::command]
pub fn get_effective_policy() -> EffectivePolicy {
    crate::gpo_policy::effective_policy()
}

/// Is `name` (a policy registry name) locked by Group Policy or Fleet?
/// Rust callers use this before applying a user change.
pub fn is_setting_locked(name: &str) -> bool {
    crate::gpo_policy::is_policy_locked(name)
}

#[tauri::command]
pub fn is_setting_locked_cmd(name: String) -> bool {
    is_setting_locked(&name)
}
