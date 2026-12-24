// SPDX-License-Identifier: AGPL-3.0-or-later
//! Heartbeat fields: rollout status carried in the existing check-in at
//! `health.platform_facts.rollout`. No new wire struct, so no protocol bump and
//! no generated-type drift. No secrets, ever.

use serde::{Deserialize, Serialize};

pub const HEARTBEAT_FACTS_KEY: &str = "rollout";
pub const STATUS_SCHEMA_VERSION: u32 = 1;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LicenceState {
    None,
    Active,
    Trial,
    RetryLater,
    SeatsFull,
    DeviceBlocked,
    Rejected,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EnrolState {
    None,
    Pending,
    Enrolled,
    Failed,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RolloutStatus {
    pub schema_version: u32,
    pub app_version: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pro_version: Option<String>,
    pub licence_state: LicenceState,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub licence_code: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub licence_last_attempt_at: Option<i64>,
    pub enrol_state: EnrolState,
    /// `bulk-ad` or `manual`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub enrol_via: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub enrol_code: Option<String>,
    pub machine_mode: bool,
    /// Names (policy registry) currently locked by Group Policy on this PC.
    #[serde(default)]
    pub locked_by_group: Vec<String>,
    /// Names currently locked by the Fleet policy key on this PC.
    #[serde(default)]
    pub locked_by_fleet: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provision_overall: Option<crate::provision::StepStatus>,
}
