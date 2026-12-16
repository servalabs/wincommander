// SPDX-License-Identifier: AGPL-3.0-or-later
// src-tauri/commander-free/src/rollout_provision/pass_tests/enrolment.rs
//
// Enrolment already done, recovery, Pro's machine mode answers and the machine-mode request.
// Moved out of pass_tests.rs unchanged; the shared fakes and helpers stay in the parent.

use super::*;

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
