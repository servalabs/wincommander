// SPDX-License-Identifier: AGPL-3.0-or-later
// Lane-2 files that the contract does not define (state, removal marker) plus the shared file names.
// None of these files ever holds a licence key, token or password.

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use wincmd_rollout::{LicenceCode, StepResult, ROLLOUT_DIR};

/// Retry/backoff bookkeeping so a PC that was offline is licensed once it is online again.
pub const STATE_FILE: &str = "provision-state.json";
/// Written when an administrator removes a paid licence on purpose. While it exists `--provision`
/// leaves the PC unlicensed. Cleared by a successful manual activation or `--retry-rejected`.
pub const REMOVED_MARKER_FILE: &str = "licence-removed.json";
/// Default key file when `--licence-key-file` is not given. The AD kit locks this folder to SYSTEM and administrators.
pub const DEFAULT_KEY_RELATIVE: &str = "WinCommander\\provision\\license.key";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemovedMarker {
    pub schema_version: u32,
    pub removed_at: i64,
}

/// What the previous run reported, replayed while a backoff is running.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LastLicence {
    pub result: StepResult,
    pub exit: i32,
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct ProvisionState {
    pub schema_version: u32,
    /// Failed network attempts in a row (drives the backoff growth).
    pub licence_attempts: u32,
    pub licence_unclassified: u32,
    /// Unix seconds. No network call before this time.
    pub next_licence_attempt_at: i64,
    pub last_licence: Option<LastLicence>,
    /// The start delay was already served; repeated runs do not stagger again.
    pub staggered: bool,
    pub update_attempts: u32,
    pub update_target: String,
}

impl ProvisionState {
    pub fn parse(bytes: Option<Vec<u8>>) -> Self {
        bytes.and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default()
    }
}

/// First 12 hex characters of SHA-256 of the trimmed key (contract: `RejectedMarker.keyFingerprint`).
pub fn key_fingerprint(trimmed_key: &str) -> String {
    hex::encode(Sha256::digest(trimmed_key.as_bytes()))[..12].to_string()
}

/// Worker `rejected` is a marker only for a key problem. Lane 1 labels every leftover 4xx `rejected`
/// (400 bad request, 409 conflict, 410 update required, 426 device flow), and a marker is permanent
/// until an administrator clears it, so those must not write one.
pub fn refine_licence_code(status: u16, code: Option<&str>, reason: Option<&str>) -> LicenceCode {
    let base = LicenceCode::classify(status, code);
    if base != LicenceCode::Rejected {
        return base;
    }
    match reason {
        None | Some("invalid_key" | "revoked" | "inactive" | "expired") => LicenceCode::Rejected,
        Some("client_update_required" | "secure_device_required") => LicenceCode::ClientUpdateRequired,
        Some(_) => LicenceCode::Unclassified,
    }
}

/// Worker answer `{code: "rejected", reason: "disputed"}`: the payment is under dispute. Not a bad
/// key (so no rejected marker) and not something a retry loop can fix: it needs an administrator.
pub fn is_disputed(status: u16, code: Option<&str>, reason: Option<&str>) -> bool {
    LicenceCode::classify(status, code) == LicenceCode::Rejected && reason == Some("disputed")
}

pub fn rollout_dir() -> Result<std::path::PathBuf, String> {
    Ok(crate::paths::program_data_dir()?.join(ROLLOUT_DIR))
}

pub fn default_key_path() -> Result<std::path::PathBuf, String> {
    Ok(crate::paths::program_data_dir()?.join(DEFAULT_KEY_RELATIVE))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_bad_key_reason_is_a_marker_reason() {
        for reason in [None, Some("invalid_key"), Some("revoked"), Some("inactive"), Some("expired")] {
            assert_eq!(refine_licence_code(401, Some("rejected"), reason), LicenceCode::Rejected);
        }
        for reason in ["bad_request", "conflict", "forbidden", "not_found", "refused", "invalid_token"] {
            assert_eq!(refine_licence_code(400, Some("rejected"), Some(reason)), LicenceCode::Unclassified);
        }
    }

    #[test]
    fn a_disputed_key_is_its_own_state_not_an_unclassified_retry() {
        assert!(is_disputed(403, Some("rejected"), Some("disputed")));
        assert!(!is_disputed(403, Some("rejected"), Some("revoked")));
        assert!(!is_disputed(403, None, Some("disputed")), "only an explicit rejected code counts");
        assert!(!is_disputed(503, Some("server_error"), Some("disputed")));
    }

    #[test]
    fn an_outdated_client_is_never_a_rejected_key() {
        assert_eq!(refine_licence_code(410, Some("rejected"), Some("client_update_required")), LicenceCode::ClientUpdateRequired);
        assert_eq!(refine_licence_code(426, Some("rejected"), Some("secure_device_required")), LicenceCode::ClientUpdateRequired);
    }

    #[test]
    fn other_codes_follow_the_crate() {
        assert_eq!(refine_licence_code(429, None, None), LicenceCode::RateLimited);
        assert_eq!(refine_licence_code(503, Some("server_error"), None), LicenceCode::Unavailable);
        assert_eq!(refine_licence_code(409, Some("seats_full"), None), LicenceCode::SeatsFull);
        assert_eq!(refine_licence_code(401, None, None), LicenceCode::Unclassified);
    }

    #[test]
    fn fingerprint_is_twelve_hex_and_not_the_key() {
        let fp = key_fingerprint("WC-SECRET-KEY");
        assert_eq!(fp.len(), 12);
        assert!(fp.chars().all(|c| c.is_ascii_hexdigit()));
        assert!(!"WC-SECRET-KEY".contains(&fp));
    }
}
