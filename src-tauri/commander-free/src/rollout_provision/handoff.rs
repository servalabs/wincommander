// SPDX-License-Identifier: AGPL-3.0-or-later
// Enrolment and machine-mode hand-offs: Free only checks the preconditions and runs the two Pro
// commands from INTERFACES.md section 6 (exit 0 ok, 75 retry later, anything else failed).

use super::ports::{Env, FileRead, StepOutcome};
use wincmd_rollout::{EnrolToken, ProvisionArgs, StepStatus, ENROL_RESULT_FILE, ENROL_TOKEN_FILE, EXIT_ENROL_FAILED, EXIT_RETRY_LATER};

/// The argument `rollout-machine-enable` accepts (commander-pro `rollout_machine::FLAG`).
const MACHINE_MODE_FLAG: &str = "--machine-mode";
const NOT_READY: &str = "An earlier step (licence or Pro) is not done.";

fn run_pro(env: &mut dyn Env, subcommand: &str, args: &[&str], ok_code: &str) -> StepOutcome {
    match env.run_pro(subcommand, args) {
        Some(0) => StepOutcome::ok(ok_code, "Done."),
        Some(EXIT_RETRY_LATER) => StepOutcome::retry("unavailable", "Pro asked to retry later.", None),
        Some(_) => StepOutcome::failed("pro_command_failed", "The Pro command failed. See enrol-result.json.", EXIT_ENROL_FAILED),
        None => StepOutcome::failed("pro_not_started", "Pro could not be started.", EXIT_ENROL_FAILED),
    }
}

const UNTRUSTED: &str = "A rollout file is a link, is owned by a non-administrator or can be changed by other accounts, so it was ignored. Nothing was run.";

fn already_enrolled(env: &dyn Env) -> bool {
    env.read_file(ENROL_RESULT_FILE)
        .data()
        .and_then(|bytes| serde_json::from_slice::<serde_json::Value>(&bytes).ok())
        .is_some_and(|v| v.get("state").and_then(|s| s.as_str()) == Some("enrolled"))
}

/// Puts the token where the Pro command reads it, after checking it is still usable.
fn place_token(env: &mut dyn Env, path: &str) -> Result<(), StepOutcome> {
    let bad = |code: &str, detail: &str| StepOutcome::failed(code, detail, EXIT_ENROL_FAILED);
    let bytes = match env.read_external(path) {
        FileRead::Data(bytes) => bytes,
        FileRead::Untrusted => return Err(bad("untrusted", "The enrolment token file is a link, is owned by a non-administrator or is readable by other accounts, so it was ignored.")),
        FileRead::Missing => return Err(bad("token_unreadable", "The enrolment token file could not be read.")),
    };
    let token: EnrolToken = serde_json::from_slice(&bytes).map_err(|_| bad("token_invalid", "The enrolment token file is not valid."))?;
    if !token.is_valid_at(env.now()) {
        return Err(bad("token_expired", "The enrolment token has expired or its lifetime is not allowed."));
    }
    env.write_file(ENROL_TOKEN_FILE, &bytes).map_err(|_| bad("token_not_stored", "The enrolment token could not be stored for Pro."))
}

pub fn enrolment(env: &mut dyn Env, args: &ProvisionArgs, licence: &StepOutcome) -> StepOutcome {
    if env.read_file(ENROL_RESULT_FILE).is_untrusted() {
        return StepOutcome::skipped("untrusted", UNTRUSTED);
    }
    if already_enrolled(env) {
        return StepOutcome::ok("already_enrolled", "This PC is already enrolled.");
    }
    if args.enrol_token_file.is_none() {
        match env.read_file(ENROL_TOKEN_FILE) {
            FileRead::Missing => return StepOutcome::skipped("no_token", "No enrolment token was given."),
            FileRead::Untrusted => return StepOutcome::skipped("untrusted", UNTRUSTED),
            FileRead::Data(_) => {}
        }
    }
    if licence.status() != StepStatus::Ok || !env.pro_present() {
        return StepOutcome::skipped("earlier_step_not_done", NOT_READY);
    }
    if args.dry_run {
        return StepOutcome::skipped("dry_run", "Dry run: Pro would enrol this PC.");
    }
    if let Some(path) = args.enrol_token_file.as_deref() {
        if let Err(outcome) = place_token(env, path) {
            return outcome;
        }
    }
    run_pro(env, "rollout-enrol", &[], "enrolled")
}

pub fn machine_mode(env: &mut dyn Env, args: &ProvisionArgs, enrol: &StepOutcome) -> StepOutcome {
    // Opt-in only: the flag, or Group Policy `EnableMachineMode` = 1. Never a default.
    if !args.machine_mode && !env.policy_machine_mode() {
        return StepOutcome::skipped("not_requested", "Neither --machine-mode nor the EnableMachineMode policy asked for it.");
    }
    if enrol.status() != StepStatus::Ok || !env.pro_present() {
        return StepOutcome::skipped("earlier_step_not_done", NOT_READY);
    }
    if args.dry_run {
        return StepOutcome::skipped("dry_run", "Dry run: machine mode would be enabled.");
    }
    // Pro refuses to act unless machine mode was asked for (the flag, or its own read of the policy),
    // so the flag is handed on exactly when this run was given it. A policy-only ask passes nothing:
    // Pro reads `EnableMachineMode` itself, and the default stays off.
    let pro_args: &[&str] = if args.machine_mode { &[MACHINE_MODE_FLAG] } else { &[] };
    run_pro(env, "rollout-machine-enable", pro_args, "enabled")
}
