// SPDX-License-Identifier: AGPL-3.0-or-later
// The licence step of `--provision`: pure decisions over `Env`. Contract: INTERFACES.md section 4.
// It never sleeps: a retry is a persisted `next_licence_attempt_at` plus exit 75, and the scheduled
// task runs again. The key reaches `Env::activate` only; it is never logged or written anywhere.

use super::markers::{is_disputed, key_fingerprint, refine_licence_code, LastLicence, ProvisionState, REMOVED_MARKER_FILE};
use super::ports::{ActivateReply, Env, FileRead, KeyFile, StepOutcome};
use wincmd_rollout::{
    exit_code_for_licence, retry_delay_secs, LicenceCode, ProvisionArgs, RejectedMarker, StepResult, StepStatus,
    EXIT_RETRY_LATER, EXIT_USAGE, REJECTED_MARKER_FILE,
};

/// The worker's `reason` for a `seats_full` answer that is about all devices ever activated, not current seat use.
const DEVICE_HISTORY_LIMIT_REASON: &str = "device_history_limit";
/// Unclassified answers are retried this many times, then reported failed (never as rejected).
const UNCLASSIFIED_BUDGET: u32 = 3;
/// After the budget, keep checking, but no more than hourly.
const UNCLASSIFIED_SLOW_RETRY_SECS: u32 = 3600;
/// A full key or a blocked device needs an administrator; look again in hours, not in a loop.
const ADMIN_ACTION_RECHECK_SECS: u32 = 4 * 3600;
/// A stored `next attempt` further away than this is a clock jump, not a backoff.
const MAX_PLAUSIBLE_BACKOFF_SECS: i64 = 48 * 3600;
/// The longest wait this step ever stores, whatever `Retry-After` asks for. It must stay well under
/// `MAX_PLAUSIBLE_BACKOFF_SECS`: a longer wait would be read back as a clock jump and retried at once.
const MAX_BACKOFF_SECS: u32 = 24 * 3600;

/// Bounds a wait to `MAX_BACKOFF_SECS`. A wait that had to be cut (a huge or hostile `Retry-After`)
/// lands between 75% and 100% of the cap so PCs that all got the same answer do not return together.
fn bounded_backoff(delay: u32, jitter: f64) -> u32 {
    if delay <= MAX_BACKOFF_SECS {
        return delay;
    }
    (f64::from(MAX_BACKOFF_SECS) * (0.75 + 0.25 * jitter.clamp(0.0, 0.999_999))) as u32
}

pub enum Decision {
    Done(StepOutcome),
    Activate(zeroize::Zeroizing<String>),
}

/// An untrusted marker is ignored, never acted on; the run says so in `notes`.
fn marker_present(env: &dyn Env, name: &str, notes: &mut Vec<String>) -> bool {
    match env.read_file(name) {
        FileRead::Data(_) => true,
        FileRead::Untrusted => {
            notes.push(name.to_string());
            false
        }
        FileRead::Missing => false,
    }
}

pub fn decide(env: &mut dyn Env, args: &ProvisionArgs, state: &mut ProvisionState, notes: &mut Vec<String>) -> Decision {
    let now = env.now();
    if env.holds_paid_licence() {
        return Decision::Done(StepOutcome::ok("already_licensed", "A paid licence is already active; it was left as it is."));
    }
    let removed = marker_present(env, REMOVED_MARKER_FILE, notes);
    let rejected = marker_present(env, REJECTED_MARKER_FILE, notes);
    if args.retry_rejected {
        if !args.dry_run {
            let _ = env.remove_file(REMOVED_MARKER_FILE);
            let _ = env.remove_file(REJECTED_MARKER_FILE);
            *state = ProvisionState { staggered: state.staggered, ..ProvisionState::default() };
        }
    } else if removed {
        return Decision::Done(StepOutcome::skipped(
            "removed_by_admin",
            "An administrator removed the licence on purpose; it is not activated again. Run with --retry-rejected to allow it.",
        ));
    } else if rejected {
        let mut out = StepOutcome::failed("rejected_marker", "The licence key was rejected earlier. Nothing was sent. An administrator can retry with --retry-rejected.", wincmd_rollout::EXIT_REJECTED_MARKER_PRESENT);
        out.result.status = StepStatus::Rejected;
        return Decision::Done(out);
    }

    let remaining = state.next_licence_attempt_at - now;
    if !args.retry_rejected && remaining > 0 && remaining <= MAX_PLAUSIBLE_BACKOFF_SECS {
        let wait = remaining as u32;
        return Decision::Done(match &state.last_licence {
            Some(last) => StepOutcome {
                result: last.result.clone(),
                exit: last.exit,
                retry_after_secs: (last.exit == EXIT_RETRY_LATER).then_some(wait),
            },
            None => StepOutcome::retry("backoff", "Waiting before the next licence attempt.", Some(wait)),
        });
    }

    let key = match env.read_key(args.licence_key_file.as_deref()) {
        KeyFile::Missing => return Decision::Done(StepOutcome::retry("no_key_file", "No licence key file is present yet.", None)),
        KeyFile::Untrusted => {
            notes.push("licence key file".to_string());
            return Decision::Done(StepOutcome::failed("untrusted", "The licence key file is a link, is owned by a non-administrator or can be changed by other accounts, so it was ignored. Nothing was sent.", EXIT_USAGE));
        }
        KeyFile::Unusable => return Decision::Done(StepOutcome::failed("bad_key_file", "The licence key file is empty, too long or not a single line.", EXIT_USAGE)),
        KeyFile::Key(key) => key,
    };
    if args.dry_run {
        return Decision::Done(StepOutcome::skipped("dry_run", "Dry run: the key would be sent to the licence server."));
    }
    Decision::Activate(key)
}

pub fn execute(env: &mut dyn Env, state: &mut ProvisionState, key: &str) -> StepOutcome {
    let now = env.now();
    let outcome = match env.activate(key) {
        ActivateReply::Activated => {
            *state = ProvisionState { staggered: state.staggered, ..ProvisionState::default() };
            return StepOutcome::ok("activated", "Licence activated on this PC.").with_http(200);
        }
        ActivateReply::Unreachable => refused(env, state, LicenceCode::Unavailable, 0, None, None, "The licence server could not be reached."),
        ActivateReply::LocalFailure => refused(env, state, LicenceCode::Unclassified, 0, None, None, "The licence server accepted the key but the licence could not be saved on this PC."),
        ActivateReply::Refused { status, code, reason, retry_after_secs } => {
            if is_disputed(status, code.as_deref(), reason.as_deref()) {
                disputed_outcome(env, state, status)
            } else {
                let kind = refine_licence_code(status, code.as_deref(), reason.as_deref());
                if kind == LicenceCode::Rejected {
                    return rejected_outcome(env, state, key, status);
                }
                refused(env, state, kind, status, retry_after_secs, reason.as_deref(), "The licence server did not accept the request.")
            }
        }
    };
    state.last_licence = Some(LastLicence { result: outcome.result.clone(), exit: outcome.exit });
    state.next_licence_attempt_at = now + i64::from(outcome.retry_after_secs.unwrap_or(ADMIN_ACTION_RECHECK_SECS));
    outcome
}

fn rejected_outcome(env: &mut dyn Env, state: &mut ProvisionState, key: &str, status: u16) -> StepOutcome {
    let marker = RejectedMarker {
        schema_version: 1,
        rejected_at: env.now(),
        key_fingerprint: key_fingerprint(key.trim()),
        detail: "The licence server rejected the key.".into(),
    };
    let written = serde_json::to_vec_pretty(&marker).map_err(|e| e.to_string()).and_then(|b| env.write_file(REJECTED_MARKER_FILE, &b));
    *state = ProvisionState { staggered: state.staggered, ..ProvisionState::default() };
    let detail = if written.is_ok() {
        "The licence server rejected the key. It will not be tried again until an administrator runs --retry-rejected."
    } else {
        "The licence server rejected the key, but the rejected marker could not be written, so the next run asks again."
    };
    let mut out = StepOutcome::failed("rejected", detail, exit_code_for_licence(LicenceCode::Rejected)).with_http(status);
    out.result.status = StepStatus::Rejected;
    out
}

/// The payment behind the key is disputed. Only the licence owner can settle that, so it needs an
/// administrator exactly like a full key: reported as failed with its own code, no marker (it
/// clears by itself once the dispute is closed), and the server is asked again only every few hours.
fn disputed_outcome(env: &mut dyn Env, state: &mut ProvisionState, status: u16) -> StepOutcome {
    let mut out = StepOutcome::failed(
        "key_disputed",
        "The payment for this licence key is disputed, so the server will not activate new devices. An administrator must settle it with the licence owner.",
        wincmd_rollout::EXIT_REJECTED,
    )
    .with_http(status);
    out.retry_after_secs = Some(admin_recheck_secs(env));
    state.licence_attempts = 0;
    state.licence_unclassified = 0;
    out
}

/// 2 to 6 hours: an administrator-fix state is rechecked, never looped on.
fn admin_recheck_secs(env: &mut dyn Env) -> u32 {
    (f64::from(ADMIN_ACTION_RECHECK_SECS) * (0.5 + env.jitter())) as u32
}

fn refused(env: &mut dyn Env, state: &mut ProvisionState, kind: LicenceCode, status: u16, retry_after: Option<u32>, reason: Option<&str>, detail: &str) -> StepOutcome {
    let exit = exit_code_for_licence(kind);
    let code = kind.as_str();
    let mut out = match kind {
        // Same code and exit as a full key, but freeing a seat does not help: the worker counts distinct
        // devices over the key's whole life (`device_history_limit`), not the seats in use now.
        LicenceCode::SeatsFull if reason == Some(DEVICE_HISTORY_LIMIT_REASON) => StepOutcome::failed(
            code,
            "This key has reached its limit on the number of different devices it can ever be used on. Freeing a seat does not help; the licence owner must contact support.",
            exit,
        ),
        LicenceCode::SeatsFull => {
            StepOutcome::failed(code, "Every seat on this key is in use. An administrator must raise the seat count or free one.", exit)
        }
        LicenceCode::DeviceBlocked => StepOutcome::failed(code, "This device was blocked for the key. An administrator must release it.", exit),
        _ => {
            state.licence_attempts += 1;
            let mut delay = bounded_backoff(retry_delay_secs(state.licence_attempts - 1, env.jitter(), retry_after), env.jitter());
            let mut out = StepOutcome::retry(code, detail, None);
            if kind == LicenceCode::Unclassified {
                state.licence_unclassified += 1;
                if state.licence_unclassified >= UNCLASSIFIED_BUDGET {
                    out.result.status = StepStatus::Failed;
                    delay = delay.max(UNCLASSIFIED_SLOW_RETRY_SECS);
                }
            }
            out.retry_after_secs = Some(delay);
            out
        }
    };
    if matches!(kind, LicenceCode::SeatsFull | LicenceCode::DeviceBlocked) {
        out.retry_after_secs = Some(admin_recheck_secs(env));
    }
    let result: &mut StepResult = &mut out.result;
    result.http_status = (status != 0).then_some(status);
    out
}
