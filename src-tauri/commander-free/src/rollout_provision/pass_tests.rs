// SPDX-License-Identifier: AGPL-3.0-or-later
// Ordering, exit-code precedence, the update hand-off and the Pro hand-offs, through `run_pass`.

use super::fake::{args, FakeEnv, StageMode};
use super::local_enrolment::LocalEnrolment;
use super::markers::{ProvisionState, REMOVED_MARKER_FILE, STATE_FILE};
use super::ports::ActivateReply;
use wincmd_rollout::{
    EnrolToken, StepStatus, REJECTED_MARKER_FILE, ENROL_RESULT_FILE, ENROL_TOKEN_FILE, EXIT_ENROL_FAILED, EXIT_HASH_MISMATCH, EXIT_OK, EXIT_PRO_INSTALL_FAILED, EXIT_REJECTED,
    EXIT_RETRY_LATER, EXIT_UPDATE_FAILED,
};

const SHA: &str = "cccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccc";

fn with_manifest(env: &mut FakeEnv, version: &str) {
    let value = serde_json::json!({"schemaVersion": 1, "version": version, "free": {"file": "setup.exe", "sha256": SHA}, "pro": {"file": "pro.exe", "sha256": SHA}});
    env.manifest = Ok(serde_json::to_vec(&value).unwrap());
}

fn token(env: &FakeEnv, lifetime: i64) -> Vec<u8> {
    serde_json::to_vec(&EnrolToken {
        schema_version: 1,
        kind: "bulk-ad".into(),
        server_url: "https://fleet.example".into(),
        org_id: "o".into(),
        token: "secret-token".into(),
        issued_at: env.now - 10,
        expires_at: env.now + lifetime,
    })
    .unwrap()
}

#[test]
fn a_newer_free_installer_is_started_only_after_the_result_is_written_and_the_rest_waits() {
    let mut env = FakeEnv::new();
    with_manifest(&mut env, "3.7.0");
    assert_eq!(env.run(&args(&["--update", "--source", "S"])), EXIT_RETRY_LATER);
    assert_eq!(env.events, ["launch after 1 results"], "the installer replaces this process, so the result comes first");
    let result = env.last_result();
    assert_eq!(result.overall, StepStatus::RetryLater);
    assert_eq!(result.licence.code.as_deref(), Some("update_pending"));
    assert!(env.activate_calls.is_empty());
    assert!(env.has(STATE_FILE), "the attempt counter survives the restart");
}

#[test]
fn an_installer_that_cannot_be_started_is_reported_failed_31() {
    let mut env = FakeEnv::new();
    with_manifest(&mut env, "3.7.0");
    env.launch_fails = true;
    assert_eq!(env.run(&args(&["--update", "--source", "S"])), EXIT_UPDATE_FAILED);
    assert_eq!(env.last_result().update.code.as_deref(), Some("installer_failed"));
}

#[test]
fn a_failed_update_or_pro_install_never_blocks_the_licence() {
    let mut env = FakeEnv::new().reply(ActivateReply::Activated);
    with_manifest(&mut env, "3.7.0");
    env.stage_mode = StageMode::Mismatch;
    assert_eq!(env.run(&args(&["--update", "--install-pro", "--source", "S"])), EXIT_HASH_MISMATCH);
    assert_eq!(env.activate_calls.len(), 1, "the PC is still licensed");
    let result = env.last_result();
    assert_eq!((result.overall, result.licence.status), (StepStatus::Failed, StepStatus::Ok));
}

#[test]
fn the_licence_exit_code_wins_over_a_pro_failure_and_a_pro_failure_wins_over_retry_later() {
    let mut env = FakeEnv::new().reply(FakeEnv::refused(401, Some("rejected"), None, None));
    with_manifest(&mut env, "3.6.9");
    env.install_ok = false;
    assert_eq!(env.run(&args(&["--install-pro", "--source", "S"])), EXIT_REJECTED);
    assert_eq!(env.last_result().pro.code.as_deref(), Some("install_failed"));

    let mut env = FakeEnv::new().reply(ActivateReply::Unreachable);
    with_manifest(&mut env, "3.6.9");
    env.install_ok = false;
    assert_eq!(env.run(&args(&["--install-pro", "--source", "S"])), EXIT_PRO_INSTALL_FAILED);
}

#[test]
fn a_retry_later_pass_reports_how_long_to_wait() {
    let mut env = FakeEnv::new().reply(FakeEnv::refused(429, Some("rate_limited"), None, Some(120)));
    assert_eq!(env.run(&args(&[])), EXIT_RETRY_LATER);
    let result = env.last_result();
    assert_eq!((result.overall, result.exit_code), (StepStatus::RetryLater, EXIT_RETRY_LATER));
    assert!(result.retry_after_secs.unwrap() >= 120);
    let mut ok = FakeEnv::new().reply(ActivateReply::Activated);
    ok.run(&args(&[]));
    assert_eq!(ok.last_result().retry_after_secs, None);
}

#[test]
fn enrolment_waits_for_the_licence_and_pro_then_hands_the_token_to_pro() {
    let mut env = FakeEnv::new().reply(ActivateReply::Activated);
    env.external.insert("C:\\t\\token.json".into(), token(&env, 3600));
    assert_eq!(env.run(&args(&["--enrol-token-file", "C:\\t\\token.json"])), EXIT_OK);
    assert_eq!(env.pro_runs, ["rollout-enrol"]);
    assert!(env.has(ENROL_TOKEN_FILE));
    assert_eq!(env.last_result().enrolment.status, StepStatus::Ok);
    assert!(!env.last_result_text().contains("secret-token"));
}

#[test]
fn enrolment_is_skipped_when_the_licence_is_not_done_or_pro_is_missing_or_there_is_no_token() {
    let mut env = FakeEnv::new().reply(FakeEnv::refused(503, None, None, None));
    env.external.insert("T".into(), token(&env, 3600));
    env.run(&args(&["--enrol-token-file", "T"]));
    assert!(env.pro_runs.is_empty());
    assert_eq!(env.last_result().enrolment.code.as_deref(), Some("earlier_step_not_done"));

    let mut env = FakeEnv::new().reply(ActivateReply::Activated);
    env.pro_present = false;
    env.external.insert("T".into(), token(&env, 3600));
    env.run(&args(&["--enrol-token-file", "T"]));
    assert!(env.pro_runs.is_empty());

    let mut env = FakeEnv::new().reply(ActivateReply::Activated);
    env.run(&args(&[]));
    assert_eq!(env.last_result().enrolment.code.as_deref(), Some("no_token"));
}

#[test]
fn an_expired_or_garbled_token_fails_enrolment_40_without_running_pro() {
    for (name, bytes) in [("expired", token(&FakeEnv::new(), -5)), ("garbled", b"{nope".to_vec())] {
        let mut env = FakeEnv::new().reply(ActivateReply::Activated);
        env.external.insert("T".into(), bytes);
        assert_eq!(env.run(&args(&["--enrol-token-file", "T"])), EXIT_ENROL_FAILED, "{name}");
        assert!(env.pro_runs.is_empty() && !env.has(ENROL_TOKEN_FILE));
    }
}

#[test]
fn pro_exit_75_is_retry_later_and_any_other_non_zero_is_an_enrolment_failure() {
    for (pro_exit, expected_exit) in [(Some(75), EXIT_RETRY_LATER), (Some(3), EXIT_ENROL_FAILED), (None, EXIT_ENROL_FAILED)] {
        let mut env = FakeEnv::new().reply(ActivateReply::Activated);
        env.pro_exit = pro_exit;
        env.external.insert("T".into(), token(&env, 3600));
        assert_eq!(env.run(&args(&["--enrol-token-file", "T"])), expected_exit, "{pro_exit:?}");
    }
}

const ENROLLED_RESULT: &[u8] = br#"{"state":"enrolled","code":"","at":1}"#;

fn enrolled_pc() -> FakeEnv {
    let mut env = FakeEnv::new().reply(ActivateReply::Activated);
    env.local_enrolment = LocalEnrolment::Enrolled;
    env
}

#[test]
fn an_already_enrolled_pc_is_not_enrolled_again_and_machine_mode_only_runs_when_asked() {
    let mut env = enrolled_pc();
    env.files.insert(ENROL_RESULT_FILE.into(), ENROLLED_RESULT.to_vec());
    env.external.insert("T".into(), token(&env, 3600));
    assert_eq!(env.run(&args(&["--enrol-token-file", "T"])), EXIT_OK);
    assert!(env.pro_runs.is_empty());
    assert_eq!(env.last_result().machine_mode.code.as_deref(), Some("not_requested"));

    let mut env = enrolled_pc();
    env.files.insert(ENROL_RESULT_FILE.into(), ENROLLED_RESULT.to_vec());
    assert_eq!(env.run(&args(&["--machine-mode"])), EXIT_OK);
    assert_eq!(env.pro_runs, ["rollout-machine-enable"]);
    assert_eq!(env.pro_args, [["--machine-mode"]], "Pro refuses without the flag, so the explicit ask is handed on");
}

#[test]
fn an_enrolled_pc_needs_no_result_file_and_no_token_for_machine_mode() {
    let mut env = enrolled_pc();
    assert_eq!(env.run(&args(&["--machine-mode"])), EXIT_OK);
    assert_eq!(env.last_result().enrolment.code.as_deref(), Some("already_enrolled"));
    assert_eq!(env.pro_runs, ["rollout-machine-enable"]);
}

#[test]
fn a_stale_enrolled_result_without_the_enrolment_record_is_not_proof_and_pro_is_asked() {
    // NEW-5: enrol-result.json outlives a wiped enrolment. Free used to trust it and never call Pro again.
    let mut env = FakeEnv::new().reply(ActivateReply::Activated);
    env.files.insert(ENROL_RESULT_FILE.into(), ENROLLED_RESULT.to_vec());
    env.external.insert("T".into(), token(&env, 3600));
    assert_eq!(env.run(&args(&["--enrol-token-file", "T"])), EXIT_OK);
    assert_eq!(env.pro_runs, ["rollout-enrol"], "the stale file did not stop Pro from being asked");
    assert_eq!(env.last_result().enrolment.code.as_deref(), Some("enrolled"));
}

#[test]
fn a_stale_enrolled_result_without_record_or_token_is_skipped_and_never_turns_machine_mode_on() {
    let mut env = FakeEnv::new().reply(ActivateReply::Activated);
    env.files.insert(ENROL_RESULT_FILE.into(), ENROLLED_RESULT.to_vec());
    env.run(&args(&["--machine-mode"]));
    assert!(env.pro_runs.is_empty());
    assert_eq!(env.last_result().enrolment.code.as_deref(), Some("no_token"));
    assert_eq!(env.last_result().machine_mode.code.as_deref(), Some("earlier_step_not_done"));
}

#[test]
fn recovery_required_is_a_failed_enrolment_with_its_own_code_and_pro_is_never_run() {
    // NEW-4: Pro answers this only as a two-minute wait and "unavailable"; Free recognises it up front.
    let mut env = FakeEnv::new().reply(ActivateReply::Activated);
    env.local_enrolment = LocalEnrolment::RecoveryRequired;
    env.external.insert("T".into(), token(&env, 3600));
    assert_eq!(env.run(&args(&["--enrol-token-file", "T"])), EXIT_ENROL_FAILED);
    assert!(env.pro_runs.is_empty(), "nothing is sent to Pro or the server");
    assert!(!env.has(ENROL_TOKEN_FILE), "the token is not even stored for Pro");
    let result = env.last_result();
    assert_eq!(result.enrolment.status, StepStatus::Failed);
    assert_eq!(result.enrolment.code.as_deref(), Some("fleet_recovery_required"));
    assert!(!env.last_result_text().contains("secret-token"));
}

#[test]
fn recovery_required_is_not_reported_when_no_enrolment_was_asked_for_or_it_is_a_dry_run() {
    let mut env = FakeEnv::new().reply(ActivateReply::Activated);
    env.local_enrolment = LocalEnrolment::RecoveryRequired;
    assert_eq!(env.run(&args(&[])), EXIT_OK, "no token: a PC that is not being enrolled is not failed for old state");
    assert_eq!(env.last_result().enrolment.code.as_deref(), Some("no_token"));

    let mut env = FakeEnv::new().reply(ActivateReply::Activated);
    env.local_enrolment = LocalEnrolment::RecoveryRequired;
    env.external.insert("T".into(), token(&env, 3600));
    env.run(&args(&["--enrol-token-file", "T", "--dry-run"]));
    assert!(env.pro_runs.is_empty());
}

fn owns_fleet_answer(at: i64) -> Vec<u8> {
    format!(r#"{{"schemaVersion":1,"state":"failed","code":"machine_mode_owns_fleet","at":{at}}}"#).into_bytes()
}

#[test]
fn pros_machine_mode_refusal_is_surfaced_as_its_own_failed_code_not_a_retry() {
    // NEW-7: Pro refuses to enrol while machine mode is installed. Free used to report only "pro_command_failed".
    let mut env = FakeEnv::new().reply(ActivateReply::Activated);
    env.external.insert("T".into(), token(&env, 3600));
    env.files.insert(ENROL_RESULT_FILE.into(), owns_fleet_answer(env.now));
    env.pro_exit = Some(EXIT_ENROL_FAILED);
    assert_eq!(env.run(&args(&["--enrol-token-file", "T"])), EXIT_ENROL_FAILED);
    let result = env.last_result();
    assert_eq!(result.enrolment.status, StepStatus::Failed, "failed, never retry_later");
    assert_eq!(result.enrolment.code.as_deref(), Some("machine_mode_owns_fleet"));
    assert_eq!(result.overall, StepStatus::Failed);
    assert_eq!(result.retry_after_secs, None);
}

#[test]
fn an_older_machine_mode_answer_on_the_disk_does_not_describe_this_failure() {
    let mut env = FakeEnv::new().reply(ActivateReply::Activated);
    env.external.insert("T".into(), token(&env, 3600));
    env.files.insert(ENROL_RESULT_FILE.into(), owns_fleet_answer(env.now - 60));
    env.pro_exit = Some(EXIT_ENROL_FAILED);
    env.run(&args(&["--enrol-token-file", "T"]));
    assert_eq!(env.last_result().enrolment.code.as_deref(), Some("pro_command_failed"));
}

#[test]
fn only_a_failed_answer_with_pros_exact_word_changes_the_code() {
    for (name, answer) in [
        ("retry_later state", br#"{"schemaVersion":1,"state":"retry_later","code":"machine_mode_owns_fleet","at":1800000000}"#.as_slice()),
        ("another word", br#"{"schemaVersion":1,"state":"failed","code":"unknown_computer","at":1800000000}"#.as_slice()),
        ("not json", b"{nope".as_slice()),
    ] {
        let mut env = FakeEnv::new().reply(ActivateReply::Activated);
        env.external.insert("T".into(), token(&env, 3600));
        env.files.insert(ENROL_RESULT_FILE.into(), answer.to_vec());
        env.pro_exit = Some(EXIT_ENROL_FAILED);
        env.run(&args(&["--enrol-token-file", "T"]));
        assert_eq!(env.last_result().enrolment.code.as_deref(), Some("pro_command_failed"), "{name}");
    }
    // A success or a retry-later exit is never rewritten, whatever the file says.
    for exit in [0, 75] {
        let mut env = FakeEnv::new().reply(ActivateReply::Activated);
        env.external.insert("T".into(), token(&env, 3600));
        env.files.insert(ENROL_RESULT_FILE.into(), owns_fleet_answer(env.now));
        env.pro_exit = Some(exit);
        env.run(&args(&["--enrol-token-file", "T"]));
        assert_ne!(env.last_result().enrolment.code.as_deref(), Some("machine_mode_owns_fleet"), "exit {exit}");
    }
}

#[test]
fn group_policy_enable_machine_mode_asks_for_it_without_the_flag_and_absence_never_does() {
    let mut env = enrolled_pc();
    env.files.insert(ENROL_RESULT_FILE.into(), ENROLLED_RESULT.to_vec());
    env.policy_machine_mode = true;
    assert_eq!(env.run(&args(&[])), EXIT_OK);
    assert_eq!(env.pro_runs, ["rollout-machine-enable"]);
    assert_eq!(env.pro_args, [Vec::<String>::new()], "a policy-only ask passes no flag: Pro reads the policy itself");

    let mut env = enrolled_pc();
    env.files.insert(ENROL_RESULT_FILE.into(), ENROLLED_RESULT.to_vec());
    assert_eq!(env.run(&args(&[])), EXIT_OK);
    assert!(env.pro_runs.is_empty(), "machine mode is never a default");
    assert_eq!(env.last_result().machine_mode.code.as_deref(), Some("not_requested"));
}

#[test]
fn a_dry_run_never_runs_machine_mode_even_when_policy_asks() {
    let mut env = enrolled_pc();
    env.policy_machine_mode = true;
    env.files.insert(ENROL_RESULT_FILE.into(), ENROLLED_RESULT.to_vec());
    env.run(&args(&["--dry-run"]));
    assert!(env.pro_runs.is_empty());
}

#[test]
fn a_licence_answer_of_update_required_runs_the_update_step_even_without_the_update_flag() {
    let mut env = FakeEnv::new().reply(FakeEnv::refused(410, Some("rejected"), Some("client_update_required"), None));
    with_manifest(&mut env, "3.7.0");
    assert_eq!(env.run(&args(&["--source", "S"])), EXIT_RETRY_LATER);
    assert_eq!(env.events, ["launch after 1 results"]);
    assert_eq!(env.last_result().update.code.as_deref(), Some("installer_started"));
    assert!(!env.has(REJECTED_MARKER_FILE), "an update-required answer is never a rejection");
}

#[test]
fn update_required_without_a_share_stays_a_plain_retry_later() {
    let mut env = FakeEnv::new().reply(FakeEnv::refused(410, Some("rejected"), Some("client_update_required"), None));
    assert_eq!(env.run(&args(&[])), EXIT_RETRY_LATER);
    assert!(env.events.is_empty());
    let result = env.last_result();
    assert_eq!(result.licence.code.as_deref(), Some("client_update_required"));
    assert_eq!(result.update.code.as_deref(), Some("not_requested"));
}

#[test]
fn a_command_line_that_cannot_be_parsed_still_leaves_a_result_file_with_exit_64() {
    let mut env = FakeEnv::new();
    assert_eq!(super::pass::usage_failure(&mut env), wincmd_rollout::EXIT_USAGE);
    let result = env.last_result();
    assert_eq!(result.exit_code, 64);
    assert_eq!(result.overall, StepStatus::Failed);
    assert_eq!(result.licence.code.as_deref(), Some("usage"));
    assert!(env.activate_calls.is_empty() && env.pro_runs.is_empty());
}

#[test]
fn a_dry_run_runs_no_pro_command_and_no_installer() {
    let mut env = FakeEnv::new();
    with_manifest(&mut env, "3.7.0");
    env.external.insert("T".into(), token(&env, 3600));
    env.paid = true;
    let all = ["--dry-run", "--update", "--install-pro", "--machine-mode", "--source", "S", "--enrol-token-file", "T"];
    assert_eq!(env.run(&args(&all)), EXIT_OK);
    assert!(env.pro_runs.is_empty() && env.launched.is_empty() && env.installs.is_empty() && env.staged.is_empty());
    assert_eq!(ProvisionState::parse(env.files.get(STATE_FILE).cloned()), ProvisionState::default());
}

#[test]
fn enrolling_a_pc_does_not_turn_machine_mode_on_by_itself() {
    // Fleet enrolment (a token) and machine mode are separate opt-ins.
    let mut env = FakeEnv::new().reply(ActivateReply::Activated);
    env.external.insert("T".into(), token(&env, 3600));
    assert_eq!(env.run(&args(&["--enrol-token-file", "T"])), EXIT_OK);
    assert_eq!(env.pro_runs, ["rollout-enrol"], "no rollout-machine-enable without --machine-mode or the policy");
    assert_eq!(env.last_result().machine_mode.code.as_deref(), Some("not_requested"));
}

#[test]
fn a_planted_removal_marker_cannot_stop_licensing_and_the_run_reports_it_as_untrusted() {
    let mut env = FakeEnv::new().reply(ActivateReply::Activated);
    env.files.insert(REMOVED_MARKER_FILE.into(), b"{}".to_vec());
    env.untrusted.insert(REMOVED_MARKER_FILE.into());
    assert_eq!(env.run(&args(&[])), EXIT_OK);
    assert_eq!(env.activate_calls.len(), 1, "the untrusted marker was not acted on");
    assert!(env.last_result().licence.detail.contains("untrusted") && env.last_result().licence.detail.contains(REMOVED_MARKER_FILE));
}

#[test]
fn a_planted_rejected_marker_is_ignored_not_obeyed() {
    let mut env = FakeEnv::new().reply(ActivateReply::Activated);
    env.untrusted.insert(REJECTED_MARKER_FILE.into());
    assert_eq!(env.run(&args(&[])), EXIT_OK);
    assert!(env.last_result().licence.detail.contains(REJECTED_MARKER_FILE));
}

#[test]
fn a_planted_provision_state_is_ignored_and_reported() {
    let mut env = FakeEnv::new().reply(ActivateReply::Activated);
    let far = ProvisionState { next_licence_attempt_at: env.now + 3600, ..ProvisionState::default() };
    env.files.insert(STATE_FILE.into(), serde_json::to_vec(&far).unwrap());
    env.untrusted.insert(STATE_FILE.into());
    assert_eq!(env.run(&args(&[])), EXIT_OK, "the planted backoff did not hold the licence back");
    assert!(env.last_result().licence.detail.contains(STATE_FILE));
}

#[test]
fn an_untrusted_enrol_result_or_token_file_runs_nothing_and_says_untrusted() {
    for name in [ENROL_RESULT_FILE, ENROL_TOKEN_FILE] {
        let mut env = FakeEnv::new().reply(ActivateReply::Activated);
        env.files.insert(name.into(), br#"{"state":"enrolled","code":"","at":1}"#.to_vec());
        env.untrusted.insert(name.into());
        env.run(&args(&["--machine-mode"]));
        assert!(env.pro_runs.is_empty(), "{name}: nothing acted on an untrusted file");
        assert_eq!(env.last_result().enrolment.code.as_deref(), Some("untrusted"), "{name}");
    }
}

#[test]
fn an_untrusted_token_file_on_the_command_line_is_refused_before_it_is_stored() {
    let mut env = FakeEnv::new().reply(ActivateReply::Activated);
    env.external.insert("T".into(), token(&env, 3600));
    env.untrusted.insert("T".into());
    assert_eq!(env.run(&args(&["--enrol-token-file", "T"])), EXIT_ENROL_FAILED);
    assert!(env.pro_runs.is_empty() && !env.has(ENROL_TOKEN_FILE));
    assert_eq!(env.last_result().enrolment.code.as_deref(), Some("untrusted"));
}

#[test]
fn an_untrusted_default_key_file_is_never_sent_to_the_server() {
    let mut env = FakeEnv::new();
    env.untrusted.insert("licence-key-file".into());
    assert_eq!(env.run(&args(&[])), wincmd_rollout::EXIT_USAGE);
    assert!(env.activate_calls.is_empty());
    assert_eq!(env.last_result().licence.code.as_deref(), Some("untrusted"));
}

#[test]
fn the_machine_mode_flag_reaches_pro_only_when_asked_for_and_enrolment_never_gets_it() {
    // Asked for with the flag on a PC that still has to enrol: enrolment gets no argument, machine mode gets the flag.
    let mut env = FakeEnv::new().reply(ActivateReply::Activated);
    env.external.insert("T".into(), token(&env, 3600));
    assert_eq!(env.run(&args(&["--machine-mode", "--enrol-token-file", "T"])), EXIT_OK);
    assert_eq!(env.pro_runs, ["rollout-enrol", "rollout-machine-enable"]);
    assert_eq!(env.pro_args, [Vec::<String>::new(), vec!["--machine-mode".to_string()]]);

    // Not asked for: machine mode is not run at all, so Pro never sees the flag.
    let mut env = FakeEnv::new().reply(ActivateReply::Activated);
    env.external.insert("T".into(), token(&env, 3600));
    assert_eq!(env.run(&args(&["--enrol-token-file", "T"])), EXIT_OK);
    assert_eq!(env.pro_runs, ["rollout-enrol"]);
    assert_eq!(env.pro_args, [Vec::<String>::new()]);
}
