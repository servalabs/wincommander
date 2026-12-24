// SPDX-License-Identifier: AGPL-3.0-or-later
// One provisioning pass: stagger, update, Pro install, licence, enrolment, machine mode, then the
// result file. Pure over `Env`. Each step is safe to repeat.
//
// Exit-code precedence when several steps report something: the licence's own code (20-23) first
// because it needs an administrator, then the first failing code in step order (update, Pro,
// enrolment), then 75 (retry later), then 0.

use super::handoff;
use super::licence_step::{self, Decision};
use super::markers::{ProvisionState, STATE_FILE};
use super::ports::{Env, StepOutcome};
use crate::rollout_update;
use wincmd_rollout::{
    initial_stagger_secs, ProvisionArgs, ProvisionResult, StepStatus, EXIT_NOT_ADMIN, EXIT_OK, EXIT_RETRY_LATER, EXIT_UPDATE_FAILED,
    EXIT_USAGE, RESULT_SCHEMA_VERSION,
};

struct Steps {
    update: StepOutcome,
    pro: StepOutcome,
    licence: StepOutcome,
    enrolment: StepOutcome,
    machine: StepOutcome,
}

fn pending(code: &str, detail: &str) -> StepOutcome {
    StepOutcome::skipped(code, detail)
}

fn is_hard(step: &StepOutcome) -> bool {
    step.exit != EXIT_OK && step.exit != EXIT_RETRY_LATER
}

fn final_exit(steps: &Steps) -> i32 {
    let all = [&steps.update, &steps.pro, &steps.licence, &steps.enrolment, &steps.machine];
    if is_hard(&steps.licence) {
        return steps.licence.exit;
    }
    if let Some(step) = all.into_iter().find(|s| is_hard(s)) {
        return step.exit;
    }
    if all.iter().any(|s| s.exit == EXIT_RETRY_LATER) {
        EXIT_RETRY_LATER
    } else {
        EXIT_OK
    }
}

fn overall(steps: &Steps) -> StepStatus {
    let all = [&steps.update, &steps.pro, &steps.licence, &steps.enrolment, &steps.machine];
    let has = |status| all.iter().any(|s| s.status() == status);
    if has(StepStatus::Rejected) {
        StepStatus::Rejected
    } else if has(StepStatus::Failed) {
        StepStatus::Failed
    } else if has(StepStatus::RetryLater) {
        StepStatus::RetryLater
    } else {
        StepStatus::Ok
    }
}

fn write_outputs(env: &mut dyn Env, args: &ProvisionArgs, started: i64, steps: Steps, state: Option<&ProvisionState>) -> i32 {
    let exit = final_exit(&steps);
    let retry_after = (exit == EXIT_RETRY_LATER)
        .then(|| {
            [&steps.update, &steps.pro, &steps.licence, &steps.enrolment, &steps.machine]
                .iter()
                .filter(|s| s.exit == EXIT_RETRY_LATER)
                .filter_map(|s| s.retry_after_secs)
                .min()
        })
        .flatten();
    let result = ProvisionResult {
        schema_version: RESULT_SCHEMA_VERSION,
        app_version: env.app_version(),
        started_at: started,
        finished_at: env.now(),
        overall: overall(&steps),
        exit_code: exit,
        retry_after_secs: retry_after,
        update: steps.update.result,
        pro: steps.pro.result,
        licence: steps.licence.result,
        enrolment: steps.enrolment.result,
        machine_mode: steps.machine.result,
    };
    if let Ok(bytes) = serde_json::to_vec_pretty(&result) {
        let _ = env.write_result(args.result_file.as_deref(), &bytes);
    }
    if let (false, Some(state)) = (args.dry_run, state) {
        if let Ok(bytes) = serde_json::to_vec_pretty(state) {
            let _ = env.write_file(STATE_FILE, &bytes);
        }
    }
    exit
}

fn not_admin(env: &mut dyn Env, args: &ProvisionArgs, started: i64) -> i32 {
    let steps = Steps {
        update: pending("not_administrator", "Not run: this needs an administrator."),
        pro: pending("not_administrator", "Not run: this needs an administrator."),
        licence: StepOutcome::failed("not_administrator", "--provision must run as SYSTEM or an elevated administrator.", EXIT_NOT_ADMIN),
        enrolment: pending("not_administrator", "Not run: this needs an administrator."),
        machine: pending("not_administrator", "Not run: this needs an administrator."),
    };
    write_outputs(env, args, started, steps, None)
}

/// INTERFACES.md section 5: the result file is written at the end of EVERY run, failed ones
/// included. A command line that cannot be parsed is such a run: the default result file says so
/// (exit 64) instead of leaving the kit to read a stale one. Best effort: an unwritable folder is ignored.
pub fn usage_failure(env: &mut dyn Env) -> i32 {
    let started = env.now();
    let skipped = || pending("usage", "Not run: the command line was not valid.");
    let steps = Steps {
        update: skipped(),
        pro: skipped(),
        licence: StepOutcome::failed("usage", "The --provision command line was not valid. See the exit code 64 message on stderr.", EXIT_USAGE),
        enrolment: skipped(),
        machine: skipped(),
    };
    write_outputs(env, &ProvisionArgs::default(), started, steps, None)
}

pub fn run_pass(env: &mut dyn Env, args: &ProvisionArgs) -> i32 {
    let started = env.now();
    if !env.is_admin() {
        return not_admin(env, args, started);
    }
    let mut notes = Vec::new();
    let state_file = env.read_file(STATE_FILE);
    if state_file.is_untrusted() {
        notes.push(STATE_FILE.to_string());
    }
    let mut state = ProvisionState::parse(state_file.data());
    state.schema_version = 1;
    let decision = licence_step::decide(env, args, &mut state, &mut notes);

    // Only a pass that will really contact the licence server waits, and only once per PC: 80 PCs
    // at 5 activations a minute per office IP need the spread (INTERFACES.md section 4).
    if matches!(decision, Decision::Activate(_)) && !state.staggered && args.stagger_max_secs > 0 {
        state.staggered = true;
        if let Ok(bytes) = serde_json::to_vec_pretty(&state) {
            let _ = env.write_file(STATE_FILE, &bytes);
        }
        let delay = initial_stagger_secs(env.jitter(), args.stagger_max_secs);
        env.sleep(delay);
    }

    let version = env.app_version();
    let update = rollout_update::silent_update(env, args, &mut state, &version);
    if let Some(installer) = update.launch {
        return start_update(env, args, started, &state, update.step, &installer);
    }
    let pro = rollout_update::silent_install_pro(env, args);
    let licence = match decision {
        Decision::Done(outcome) => outcome,
        Decision::Activate(key) => licence_step::execute(env, &mut state, &key),
    };
    // INTERFACES.md section 4: `client_update_required` means "run the update step, then retry".
    // `--update` already ran it above; without that flag run it now if a share is known. Anything
    // the update cannot do (no share, already current) leaves the licence's own retry-later.
    if licence.result.code.as_deref() == Some("client_update_required") && !args.update && !args.dry_run {
        let forced = ProvisionArgs { update: true, ..args.clone() };
        let forced_update = rollout_update::silent_update(env, &forced, &mut state, &version);
        if let Some(installer) = forced_update.launch {
            return start_update(env, args, started, &state, forced_update.step, &installer);
        }
    }
    let mut licence = licence;
    report_untrusted(&mut licence, &notes);
    let enrolment = handoff::enrolment(env, args, &licence);
    let machine = handoff::machine_mode(env, args, &enrolment);
    write_outputs(env, args, started, Steps { update: update.step, pro, licence, enrolment, machine }, Some(&state))
}

/// Files that failed the owner/permission check were ignored; the licence step says which ones.
fn report_untrusted(licence: &mut StepOutcome, notes: &[String]) {
    if notes.is_empty() {
        return;
    }
    licence.result.detail = format!("{} Ignored as untrusted (link, wrong owner or writable by others): {}.", licence.result.detail, notes.join(", "));
}

/// A Free installer replaces this process, so the result is written first and the installer is
/// started last. The new version runs the remaining steps on the next scheduled pass.
fn start_update(env: &mut dyn Env, args: &ProvisionArgs, started: i64, state: &ProvisionState, step: StepOutcome, installer: &std::path::Path) -> i32 {
    let waiting = || pending("update_pending", "Waiting for the Free update to finish.");
    let steps = |update| Steps { update, pro: waiting(), licence: waiting(), enrolment: waiting(), machine: waiting() };
    write_outputs(env, args, started, steps(step), Some(state));
    match env.launch_installer(installer) {
        Ok(()) => EXIT_RETRY_LATER,
        Err(_) => {
            let failed = StepOutcome::failed("installer_failed", "The Free installer could not be started.", EXIT_UPDATE_FAILED);
            write_outputs(env, args, started, steps(failed), Some(state))
        }
    }
}
