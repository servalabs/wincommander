// SPDX-License-Identifier: AGPL-3.0-or-later
// src-tauri/commander-free/src/rollout_provision.rs
//
// LANE 2 owns this file (silent licence activation + the `--provision` run).
// Contract: wincommander-pro/docs/rollout/INTERFACES.md sections 3-5.
// Skeleton only: the flags parse, the body does nothing yet.

use wincmd_rollout::{parse_provision_args, ProvisionArgs, EXIT_NOT_IMPLEMENTED, EXIT_USAGE};

/// Runs one provisioning pass: stagger, update, Pro install, licence, enrolment hand-off,
/// machine-mode request, then write `provision-result.json`. Returns the process exit code.
/// LANE 2 STUB.
pub fn run_provision(args: &ProvisionArgs) -> i32 {
    let _steps = (crate::rollout_update::silent_update(args), crate::rollout_update::silent_install_pro(args));
    EXIT_NOT_IMPLEMENTED
}

/// `Some(exit_code)` when `args` is a `--provision` run (handled before any window or CLI starts).
pub fn run_provision_if_requested(args: &[String]) -> Option<i32> {
    match parse_provision_args(args) {
        Ok(None) => None,
        Ok(Some(parsed)) => Some(run_provision(&parsed)),
        Err(message) => {
            eprintln!("wincommander --provision: {message}");
            Some(EXIT_USAGE)
        }
    }
}
