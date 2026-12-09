// SPDX-License-Identifier: AGPL-3.0-or-later
// src-tauri/commander-free/src/rollout_policy.rs
//
// LANE 3 owns this file, gpo_policy.rs and resources/gpo/*.
// Merge rule and registry live in the wincmd-rollout crate (wincmd_rollout::merge_policy);
// this file reads the two registry keys and exposes the result. Skeleton only.

use wincmd_rollout::EffectivePolicy;

/// Group Policy, else Fleet, else the user's own setting. Returns only locked names.
/// LANE 3 STUB: returns "nothing is locked" until the registry reader is wired.
#[tauri::command]
pub fn get_effective_policy() -> EffectivePolicy {
    EffectivePolicy::default()
}

/// Is `name` (a policy registry name) locked by Group Policy or Fleet?
/// Rust callers use this before applying a user change. LANE 3 STUB: false.
pub fn is_setting_locked(_name: &str) -> bool {
    false
}

#[tauri::command]
pub fn is_setting_locked_cmd(name: String) -> bool {
    is_setting_locked(&name)
}
