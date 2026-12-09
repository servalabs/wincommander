// SPDX-License-Identifier: AGPL-3.0-or-later
// src-tauri/commander-free/src/rollout_update.rs
//
// LANE 2 owns this file (silent update of Free and silent Pro install from the rollout share,
// each checked against the SHA-256 in rollout-manifest.json). Skeleton only.

use wincmd_rollout::{ProvisionArgs, StepResult};

/// Update Free from the share when the manifest version is newer. LANE 2 STUB.
pub fn silent_update(_args: &ProvisionArgs) -> StepResult {
    StepResult::not_implemented("silent update")
}

/// Install or update the Pro sidecar from the share. LANE 2 STUB.
pub fn silent_install_pro(_args: &ProvisionArgs) -> StepResult {
    StepResult::not_implemented("silent Pro install")
}
