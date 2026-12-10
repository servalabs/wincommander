// SPDX-License-Identifier: AGPL-3.0-or-later
// Everything the provisioning pass touches goes through `Env`, so the whole pass is unit-testable
// with fakes (no network, no registry, no real files, no sleeping).

use crate::rollout_update::ShareOps;
use wincmd_rollout::{StepResult, StepStatus, EXIT_OK, EXIT_RETRY_LATER};

/// What reading the licence key file produced. The key itself is never logged or stored in a result.
pub enum KeyFile {
    Missing,
    Unusable,
    /// The default key file is a link, wrongly owned or writable by other accounts.
    Untrusted,
    Key(zeroize::Zeroizing<String>),
}

/// A rollout file as read from disk. `Untrusted` = present but a link, hard link, wrongly owned,
/// writable (or for a secret, readable) by other accounts, or too large: never act on it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FileRead {
    Missing,
    Untrusted,
    Data(Vec<u8>),
}

impl FileRead {
    /// The content of a trusted file, else nothing.
    pub fn data(self) -> Option<Vec<u8>> {
        match self {
            Self::Data(bytes) => Some(bytes),
            _ => None,
        }
    }
    pub fn is_untrusted(&self) -> bool {
        *self == Self::Untrusted
    }
}

/// The raw answer of one activation call.
#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(feature = "experimental-pq-licence", allow(dead_code))] // the hybrid build only sees success or failure
pub enum ActivateReply {
    /// The worker accepted the key and the signed token is verified and saved.
    Activated,
    /// The worker answered `{"ok":false}`.
    Refused { status: u16, code: Option<String>, reason: Option<String>, retry_after_secs: Option<u32> },
    /// No answer at all (offline, DNS, TLS, proxy).
    Unreachable,
    /// The worker said yes but the token could not be verified or saved locally.
    LocalFailure,
}

pub trait Env: ShareOps {
    fn now(&self) -> i64;
    /// Uniform random number in [0, 1).
    fn jitter(&mut self) -> f64;
    fn sleep(&mut self, secs: u32);
    fn is_admin(&self) -> bool;
    fn app_version(&self) -> String;

    /// Files in the rollout folder, by fixed name.
    fn read_file(&self, name: &str) -> FileRead;
    fn write_file(&mut self, name: &str, bytes: &[u8]) -> Result<(), String>;
    fn remove_file(&mut self, name: &str) -> Result<(), String>;
    /// A file named on the command line (the enrolment token), held to the same secret-file rules.
    fn read_external(&self, path: &str) -> FileRead;
    /// Starts the staged Free installer without waiting for it.
    fn launch_installer(&mut self, staged: &std::path::Path) -> Result<(), String>;
    /// `provision-result.json`, or the `--result-file` override.
    fn write_result(&mut self, override_path: Option<&str>, bytes: &[u8]) -> Result<(), String>;

    /// `path` is `--licence-key-file`; `None` means the default file in the protected provision folder.
    fn read_key(&self, path: Option<&str>) -> KeyFile;
    /// A valid, device-bound PAID licence is cached. An active trial does not count.
    fn holds_paid_licence(&self) -> bool;
    fn activate(&mut self, key: &str) -> ActivateReply;

    fn pro_present(&self) -> bool;
    /// What this PC's own files say about a Fleet enrolment. `enrol-result.json` is not consulted.
    fn local_enrolment(&self) -> super::local_enrolment::LocalEnrolment;
    /// Group Policy `EnableMachineMode` = 1: provisioning is asked to turn machine mode on even
    /// without `--machine-mode` (INTERFACES.md decision 4). Absent or 0 means not asked.
    fn policy_machine_mode(&self) -> bool;
    /// Runs `wincommander-pro.exe <subcommand> <args...>`. `None` = it could not be started or timed out.
    fn run_pro(&mut self, subcommand: &str, args: &[&str]) -> Option<i32>;
}

/// One step's result plus the exit code it asks for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StepOutcome {
    pub result: StepResult,
    pub exit: i32,
    /// Seconds before the next run when the step asked to retry later.
    pub retry_after_secs: Option<u32>,
}

impl StepOutcome {
    fn make(status: StepStatus, code: &str, detail: &str, exit: i32) -> Self {
        let mut result = StepResult::new(status);
        result.code = Some(code.to_string());
        result.detail = detail.to_string();
        Self { result, exit, retry_after_secs: None }
    }
    pub fn ok(code: &str, detail: &str) -> Self {
        Self::make(StepStatus::Ok, code, detail, EXIT_OK)
    }
    pub fn skipped(code: &str, detail: &str) -> Self {
        Self::make(StepStatus::Skipped, code, detail, EXIT_OK)
    }
    pub fn retry(code: &str, detail: &str, retry_after_secs: Option<u32>) -> Self {
        Self { retry_after_secs, ..Self::make(StepStatus::RetryLater, code, detail, EXIT_RETRY_LATER) }
    }
    pub fn failed(code: &str, detail: &str, exit: i32) -> Self {
        Self::make(StepStatus::Failed, code, detail, exit)
    }
    pub fn with_http(mut self, status: u16) -> Self {
        self.result.http_status = (status != 0).then_some(status);
        self
    }
    pub fn status(&self) -> StepStatus {
        self.result.status
    }
}
