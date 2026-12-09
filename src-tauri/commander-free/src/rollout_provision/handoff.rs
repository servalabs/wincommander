// SPDX-License-Identifier: AGPL-3.0-or-later
// Enrolment and machine-mode hand-offs: Free only checks the preconditions and runs the two Pro
// commands from INTERFACES.md section 6 (exit 0 ok, 75 retry later, anything else failed).

use super::ports::{Env, StepOutcome};
use wincmd_rollout::{EnrolToken, ProvisionArgs, StepStatus, ENROL_RESULT_FILE, ENROL_TOKEN_FILE, EXIT_ENROL_FAILED, EXIT_RETRY_LATER};

const NOT_READY: &str = "An earlier step (licence or Pro) is not done.";

fn run_pro(env: &mut dyn Env, subcommand: &str, ok_code: &str) -> StepOutcome {
    match env.run_pro(subcommand) {
        Some(0) => StepOutcome::ok(ok_code, "Done."),
        Some(EXIT_RETRY_LATER) => StepOutcome::retry("unavailable", "Pro asked to retry later.", None),
        Some(_) => StepOutcome::failed("pro_command_failed", "The Pro command failed. See enrol-result.json.", EXIT_ENROL_FAILED),
        None => StepOutcome::failed("pro_not_started", "Pro could not be started.", EXIT_ENROL_FAILED),
    }
}

fn already_enrolled(env: &dyn Env) -> bool {
    env.read_file(ENROL_RESULT_FILE)
        .and_then(|bytes| serde_json::from_slice::<serde_json::Value>(&bytes).ok())
        .is_some_and(|v| v.get("state").and_then(|s| s.as_str()) == Some("enrolled"))
}

/// Puts the token where the Pro command reads it, after checking it is still usable.
fn place_token(env: &mut dyn Env, path: &str) -> Result<(), StepOutcome> {
    let bad = |code: &str, detail: &str| StepOutcome::failed(code, detail, EXIT_ENROL_FAILED);
    let bytes = env.read_external(path).ok_or_else(|| bad("token_unreadable", "The enrolment token file could not be read."))?;
    let token: EnrolToken = serde_json::from_slice(&bytes).map_err(|_| bad("token_invalid", "The enrolment token file is not valid."))?;
    if !token.is_valid_at(env.now()) {
        return Err(bad("token_expired", "The enrolment token has expired or its lifetime is not allowed."));
    }
    env.write_file(ENROL_TOKEN_FILE, &bytes).map_err(|_| bad("token_not_stored", "The enrolment token could not be stored for Pro."))
}

pub fn enrolment(env: &mut dyn Env, args: &ProvisionArgs, licence: &StepOutcome) -> StepOutcome {
    if already_enrolled(env) {
        return StepOutcome::ok("already_enrolled", "This PC is already enrolled.");
    }
    if args.enrol_token_file.is_none() && env.read_file(ENROL_TOKEN_FILE).is_none() {
        return StepOutcome::skipped("no_token", "No enrolment token was given.");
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
    run_pro(env, "rollout-enrol", "enrolled")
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
    run_pro(env, "rollout-machine-enable", "enabled")
}
