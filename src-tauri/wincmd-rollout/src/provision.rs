// SPDX-License-Identifier: AGPL-3.0-or-later
//! `wincommander-free.exe --provision`: flags, exit codes, result file, rejected marker, share manifest.

use crate::licence::{LicenceCode, DEFAULT_STAGGER_SECS};
use serde::{Deserialize, Serialize};

/// Under `%ProgramData%\WinCommander\rollout\`.
pub const RESULT_FILE: &str = "provision-result.json";
/// Present = a licence key was rejected on this PC. See `REJECTED_MARKER` rules in INTERFACES.md.
pub const REJECTED_MARKER_FILE: &str = "licence-rejected.json";
/// Optional file on the rollout share: SHA-256 of each installer (installers are unsigned).
pub const MANIFEST_FILE: &str = "rollout-manifest.json";

pub const EXIT_OK: i32 = 0;
pub const EXIT_NOT_ADMIN: i32 = 5;
pub const EXIT_SEATS_FULL: i32 = 20;
pub const EXIT_DEVICE_BLOCKED: i32 = 21;
pub const EXIT_REJECTED: i32 = 22;
/// A rejected marker exists and `--retry-rejected` was not given: nothing was sent to the server.
pub const EXIT_REJECTED_MARKER_PRESENT: i32 = 23;
pub const EXIT_PRO_INSTALL_FAILED: i32 = 30;
pub const EXIT_UPDATE_FAILED: i32 = 31;
pub const EXIT_HASH_MISMATCH: i32 = 32;
pub const EXIT_ENROL_FAILED: i32 = 40;
pub const EXIT_USAGE: i32 = 64;
pub const EXIT_NOT_IMPLEMENTED: i32 = 70;
/// Rate limited, offline or server busy: the scheduled task runs again later. Not a failure.
pub const EXIT_RETRY_LATER: i32 = 75;

pub const fn exit_code_for_licence(code: LicenceCode) -> i32 {
    match code {
        LicenceCode::SeatsFull => EXIT_SEATS_FULL,
        LicenceCode::DeviceBlocked => EXIT_DEVICE_BLOCKED,
        LicenceCode::Rejected => EXIT_REJECTED,
        LicenceCode::RateLimited | LicenceCode::Unavailable | LicenceCode::ClientUpdateRequired | LicenceCode::Unclassified => {
            EXIT_RETRY_LATER
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ProvisionArgs {
    /// Rollout share (folder or UNC) holding installers and `rollout-manifest.json`.
    pub source: Option<String>,
    /// File holding the licence key. Its contents are never logged or written to the result.
    pub licence_key_file: Option<String>,
    /// Bulk enrolment token file (see `enrol::EnrolToken`).
    pub enrol_token_file: Option<String>,
    pub fleet_url: Option<String>,
    /// Ask for machine mode. Opt-in: absent means machine mode is not touched.
    pub machine_mode: bool,
    /// Install or update the Pro sidecar from the share.
    pub install_pro: bool,
    /// Update Free itself from the share when the manifest is newer.
    pub update: bool,
    pub stagger_max_secs: u32,
    pub result_file: Option<String>,
    /// Administrator-run only: clear the rejected marker and try the key once more.
    pub retry_rejected: bool,
    /// Decide and write the result, change nothing.
    pub dry_run: bool,
}

/// `Ok(None)` when `--provision` is not present (not a provisioning run).
pub fn parse_provision_args(args: &[String]) -> Result<Option<ProvisionArgs>, String> {
    if !args.iter().any(|a| a == "--provision") {
        return Ok(None);
    }
    let mut out = ProvisionArgs { stagger_max_secs: DEFAULT_STAGGER_SECS, ..ProvisionArgs::default() };
    let mut it = args.iter();
    while let Some(arg) = it.next() {
        let mut value = |flag: &str| -> Result<String, String> {
            it.next().filter(|v| !v.starts_with("--")).cloned().ok_or_else(|| format!("{flag} needs a value"))
        };
        match arg.as_str() {
            "--provision" | "--silent" | "--quiet" => {}
            "--source" => out.source = Some(value("--source")?),
            "--licence-key-file" => out.licence_key_file = Some(value("--licence-key-file")?),
            "--enrol-token-file" => out.enrol_token_file = Some(value("--enrol-token-file")?),
            "--fleet-url" => out.fleet_url = Some(value("--fleet-url")?),
            "--result-file" => out.result_file = Some(value("--result-file")?),
            "--stagger-max-seconds" => {
                out.stagger_max_secs = value("--stagger-max-seconds")?
                    .parse::<u32>()
                    .ok()
                    .filter(|n| *n <= 7200)
                    .ok_or("--stagger-max-seconds must be 0 to 7200")?;
            }
            "--machine-mode" => out.machine_mode = true,
            "--install-pro" => out.install_pro = true,
            "--update" => out.update = true,
            "--retry-rejected" => out.retry_rejected = true,
            "--dry-run" => out.dry_run = true,
            other => return Err(format!("unknown flag {other}")),
        }
    }
    Ok(Some(out))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StepStatus {
    Ok,
    Skipped,
    RetryLater,
    Failed,
    /// Licence step only: the key was rejected and the marker written.
    Rejected,
    /// Skeleton placeholder. No finished build reports this.
    NotImplemented,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StepResult {
    pub status: StepStatus,
    /// `LicenceCode::as_str()` for the licence step; a short machine token for the others.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub code: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub http_status: Option<u16>,
    /// One plain sentence for a person. Never contains a key, token or password.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub detail: String,
}

impl StepResult {
    pub fn new(status: StepStatus) -> Self {
        Self { status, code: None, http_status: None, detail: String::new() }
    }
    pub fn not_implemented(what: &str) -> Self {
        Self { status: StepStatus::NotImplemented, code: Some("not_implemented".into()), http_status: None, detail: format!("{what}: not implemented") }
    }
}

/// `provision-result.json`. Written atomically (temp + rename) at the end of every run,
/// including failed ones. The AD kit's readiness check reads it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProvisionResult {
    pub schema_version: u32,
    pub app_version: String,
    /// Unix seconds.
    pub started_at: i64,
    pub finished_at: i64,
    pub overall: StepStatus,
    pub exit_code: i32,
    /// Seconds until the task should run again when `overall` is `retry_later`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub retry_after_secs: Option<u32>,
    pub update: StepResult,
    pub pro: StepResult,
    pub licence: StepResult,
    pub enrolment: StepResult,
    pub machine_mode: StepResult,
}

pub const RESULT_SCHEMA_VERSION: u32 = 1;

/// `licence-rejected.json`. Written only when the worker answered `code: "rejected"`.
/// A new key file does NOT clear it; only `--provision --retry-rejected` run by an
/// administrator does. Holds no key material, only a fingerprint to show which key was refused.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RejectedMarker {
    pub schema_version: u32,
    pub rejected_at: i64,
    /// First 12 hex characters of SHA-256 of the trimmed key. Not reversible to the key.
    pub key_fingerprint: String,
    pub detail: String,
}

/// `rollout-manifest.json` on the share. Installers are unsigned, so the hash here is the
/// check. A missing or mismatching hash means the file is not run.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RolloutManifest {
    pub schema_version: u32,
    pub version: String,
    pub free: ManifestFile,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pro: Option<ManifestFile>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ManifestFile {
    /// File name relative to the share (no path separators).
    pub file: String,
    /// Lower-case hex SHA-256.
    pub sha256: String,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn a(s: &[&str]) -> Vec<String> {
        s.iter().map(|x| x.to_string()).collect()
    }

    #[test]
    fn not_a_provision_run() {
        assert_eq!(parse_provision_args(&a(&["--settings"])), Ok(None));
    }

    #[test]
    fn parses_flags() {
        let p = parse_provision_args(&a(&["--provision", "--source", "\\\\srv\\wc$", "--install-pro", "--machine-mode", "--stagger-max-seconds", "300", "--silent"]))
            .unwrap()
            .unwrap();
        assert_eq!(p.source.as_deref(), Some("\\\\srv\\wc$"));
        assert!(p.install_pro && p.machine_mode && !p.retry_rejected);
        assert_eq!(p.stagger_max_secs, 300);
    }

    #[test]
    fn defaults_and_rejections() {
        assert_eq!(parse_provision_args(&a(&["--provision"])).unwrap().unwrap().stagger_max_secs, DEFAULT_STAGGER_SECS);
        assert!(parse_provision_args(&a(&["--provision", "--bogus"])).is_err());
        assert!(parse_provision_args(&a(&["--provision", "--source"])).is_err());
        assert!(parse_provision_args(&a(&["--provision", "--source", "--install-pro"])).is_err());
        assert!(parse_provision_args(&a(&["--provision", "--stagger-max-seconds", "99999"])).is_err());
    }

    #[test]
    fn retryable_codes_exit_75_and_only_rejected_exits_22() {
        assert_eq!(exit_code_for_licence(LicenceCode::RateLimited), EXIT_RETRY_LATER);
        assert_eq!(exit_code_for_licence(LicenceCode::Rejected), EXIT_REJECTED);
    }
}
