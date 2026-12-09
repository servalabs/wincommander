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
/// Where the enrolment outcome is written (readable by users, no secrets).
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

/// Refusal codes the server may answer (`{"ok":false,"code":...}`).
/// `unknown_computer`, `token_invalid`, `token_expired` and `already_enrolled` are definitive:
/// do not retry. `rate_limited` and `unavailable` mean retry later.
pub const ENROL_CODES: &[&str] = &["unknown_computer", "token_invalid", "token_expired", "already_enrolled", "rate_limited", "unavailable"];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn token_expiry() {
        let t = EnrolToken { schema_version: 1, kind: "bulk-ad".into(), server_url: "https://f".into(), org_id: "o".into(), token: "x".into(), issued_at: 100, expires_at: 200 };
        assert!(t.is_valid_at(150));
        assert!(!t.is_valid_at(200));
        let long = EnrolToken { expires_at: 100 + ENROL_TOKEN_MAX_LIFETIME_SECS + 1, ..t };
        assert!(!long.is_valid_at(150));
    }
}
