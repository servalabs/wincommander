// SPDX-License-Identifier: AGPL-3.0-or-later
// src-tauri/commander-free/src/rollout_provision/pass_tests/untrusted.rs
//
// Planted markers and untrusted files: what `run_pass` ignores, refuses and reports.
// Moved out of pass_tests.rs unchanged; the shared fakes and helpers stay in the parent.

use super::*;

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
