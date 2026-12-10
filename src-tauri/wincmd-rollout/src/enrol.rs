// SPDX-License-Identifier: AGPL-3.0-or-later
//! Bulk enrolment token and the enrolment request.
//!
//! The token proves the PC belongs to the imported AD computer list. The SERVER
//! enforces: the computer is on the list, the token is unexpired, one enrolment
//! per computer, and unknown computers are refused. The token on disk is only a
//! secret to present; it never grants anything by itself.

use serde::{Deserialize, Serialize};

/// Under `%ProgramData%\WinCommander\rollout\`. ACL: SYSTEM and Administrators only.
/// Deleted by the enrolling agent after a successful (or definitively refused) enrolment.
pub const ENROL_TOKEN_FILE: &str = "enrol-token.json";
/// Where the enrolment outcome is written. No secrets in it, but like every file in the rollout folder it
/// is readable only by SYSTEM and Administrators (the folder is locked down because the token lives there).
pub const ENROL_RESULT_FILE: &str = "enrol-result.json";
pub const ENROL_TOKEN_KIND: &str = "bulk-ad";
/// Admin console issues tokens valid for at most this long.
pub const ENROL_TOKEN_MAX_LIFETIME_SECS: i64 = 14 * 24 * 3600;
/// Fleet server route (Lane 6). POST, JSON body `EnrolRequest`, answer `EnrolResponse`.
pub const ENROL_ROUTE: &str = "/v1/rollout/enrol";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EnrolToken {
    pub schema_version: u32,
    /// Always `bulk-ad`.
    pub kind: String,
    pub server_url: String,
    pub org_id: String,
    /// Opaque secret. Never logged, never copied into any result or heartbeat.
    pub token: String,
    /// Unix seconds.
    pub issued_at: i64,
    pub expires_at: i64,
}

impl EnrolToken {
    pub fn is_valid_at(&self, now: i64) -> bool {
        self.schema_version == 1
            && self.kind == ENROL_TOKEN_KIND
            && !self.token.is_empty()
            && self.expires_at > now
            && self.expires_at - self.issued_at <= ENROL_TOKEN_MAX_LIFETIME_SECS
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EnrolRequest {
    pub token: String,
    /// NetBIOS computer name as AD lists it (compared case-insensitively).
    pub computer_name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dns_host_name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub domain: Option<String>,
    /// The device hash the licence server also uses.
    pub device_hash: String,
}

/// Free's own enrolment code (never a server answer): this PC still holds the old Fleet enrolment's local
/// state but not the keys that go with it, so the agent refuses to enrol again until an administrator
/// has cleared that state. Terminal until then; retrying cannot help. Free reports it as step code
/// `fleet_recovery_required` with exit 40 (INTERFACES.md section 6) and does not run Pro.
pub const ENROL_RECOVERY_REQUIRED_CODE: &str = "fleet_recovery_required";

/// Pro's own enrolment code (never a server answer): machine mode is installed on this PC (its configuration
/// file or its enrolment record is there), so the app's own Fleet agent must stand down and the enrolment
/// cannot complete here. Nothing is sent to the server. It can never clear by itself: an administrator has to
/// remove machine mode (or finish the clean-up of the PC) first. Pro writes it to `enrol-result.json`
/// (state `failed`, token kept) and exits 40; Free then reports it as the `enrolment` step code. The AD kit
/// shows it as `FleetMachineModeOwns` and does not retry it.
pub const ENROL_MACHINE_MODE_OWNS_FLEET_CODE: &str = "machine_mode_owns_fleet";

/// Refusal codes the server may answer (`{"ok":false,"code":...}`).
/// `unknown_computer`, `token_invalid`, `token_expired` and `already_enrolled` are definitive:
/// do not retry. `rate_limited` and `unavailable` mean retry later.
pub const ENROL_CODES: &[&str] = &["unknown_computer", "token_invalid", "token_expired", "already_enrolled", "rate_limited", "unavailable"];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_recovery_code_is_free_s_own_word_and_never_one_the_server_may_send() {
        assert_eq!(ENROL_RECOVERY_REQUIRED_CODE, "fleet_recovery_required");
        assert!(!ENROL_CODES.contains(&ENROL_RECOVERY_REQUIRED_CODE));
        assert!(ENROL_RECOVERY_REQUIRED_CODE.chars().all(|c| c.is_ascii_lowercase() || c == '_'), "the kit reads it as a short ASCII word");
    }

    #[test]
    fn the_machine_mode_code_is_pros_own_word_and_never_one_the_server_may_send() {
        assert_eq!(ENROL_MACHINE_MODE_OWNS_FLEET_CODE, "machine_mode_owns_fleet");
        assert!(!ENROL_CODES.contains(&ENROL_MACHINE_MODE_OWNS_FLEET_CODE));
        assert_ne!(ENROL_MACHINE_MODE_OWNS_FLEET_CODE, ENROL_RECOVERY_REQUIRED_CODE);
        assert!(ENROL_MACHINE_MODE_OWNS_FLEET_CODE.chars().all(|c| c.is_ascii_lowercase() || c == '_'), "the kit reads it as a short ASCII word");
    }

    #[test]
    fn token_expiry() {
        let t = EnrolToken { schema_version: 1, kind: "bulk-ad".into(), server_url: "https://f".into(), org_id: "o".into(), token: "x".into(), issued_at: 100, expires_at: 200 };
        assert!(t.is_valid_at(150));
        assert!(!t.is_valid_at(200));
        let long = EnrolToken { expires_at: 100 + ENROL_TOKEN_MAX_LIFETIME_SECS + 1, ..t };
        assert!(!long.is_valid_at(150));
    }
}
