// SPDX-License-Identifier: AGPL-3.0-or-later
// src-tauri/commander-free/src/rollout_admin.rs
//
// LANE 4 owns this file (administrator mode: "Unlock as administrator"). In memory only; ends on
// window close, lock or idle. Does not unlock Group Policy / Fleet values. Skeleton only.

use wincmd_rollout::AdminModeStatus;

/// LANE 4 STUB: inactive and unavailable.
#[tauri::command]
pub fn admin_mode_status() -> AdminModeStatus {
    AdminModeStatus::default()
}

/// Prove the caller is a local administrator (UAC consent), then start a session. LANE 4 STUB.
#[tauri::command]
pub fn admin_mode_unlock() -> Result<AdminModeStatus, String> {
    Err("not implemented".into())
}

/// End the session now. LANE 4 STUB.
#[tauri::command]
pub fn admin_mode_lock() -> Result<AdminModeStatus, String> {
    Err("not implemented".into())
}
