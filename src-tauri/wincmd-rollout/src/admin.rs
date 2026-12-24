// SPDX-License-Identifier: AGPL-3.0-or-later
//! Administrator mode status (Lane 4). Held in memory only; never persisted, never in a heartbeat.
//!
//! Administrator mode shows panels hidden by `Hide*` policy for the signed-in local administrator.
//! It does NOT unlock a value that Group Policy or Fleet set: locks bind administrators too.

use serde::{Deserialize, Serialize};

pub const ADMIN_MODE_DEFAULT_IDLE_MINUTES: u32 = 10;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AdminModeEnd {
    /// No keyboard or mouse input for `AdminModeIdleMinutes`.
    Idle,
    /// The main window was closed or hidden to tray.
    WindowClosed,
    /// The session locked, the screen locked, or the calculator lock engaged.
    Locked,
    /// The person pressed "Lock again".
    Manual,
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AdminModeStatus {
    pub active: bool,
    /// May this person try? False when policy `AdminModeAllowed` is 0 or the account is not an administrator.
    pub available: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub idle_minutes: Option<u32>,
    /// Why the last session ended, until the next unlock.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_end: Option<AdminModeEnd>,
}
