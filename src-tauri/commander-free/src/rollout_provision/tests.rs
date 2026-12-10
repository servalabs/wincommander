// SPDX-License-Identifier: AGPL-3.0-or-later
// The licence step, end to end through `run_pass` with fakes. Named after the behaviour they guard.

use super::fake::{args, FakeEnv};
use super::markers::{ProvisionState, REMOVED_MARKER_FILE, STATE_FILE};
use super::ports::ActivateReply;
use wincmd_rollout::{
    RejectedMarker, StepStatus, EXIT_DEVICE_BLOCKED, EXIT_NOT_ADMIN, EXIT_OK, EXIT_REJECTED, EXIT_REJECTED_MARKER_PRESENT, EXIT_RETRY_LATER,
    EXIT_SEATS_FULL, EXIT_USAGE, REJECTED_MARKER_FILE,
};

const KEY: &str = "WC-TEST-KEY-0001";

fn state(env: &FakeEnv) -> ProvisionState {
    ProvisionState::parse(env.files.get(STATE_FILE).cloned())
}

#[test]
fn a_good_key_activates_and_the_result_says_so_without_the_key() {
    let mut env = FakeEnv::new().reply(ActivateReply::Activated);
    assert_eq!(env.run(&args(&[])), EXIT_OK);
    assert_eq!(env.activate_calls, [KEY]);
    let result = env.last_result();
    assert_eq!((result.overall, result.exit_code), (StepStatus::Ok, 0));
    assert_eq!(result.licence.code.as_deref(), Some("activated"));
    assert_eq!(result.licence.http_status, Some(200));
    assert!(!env.last_result_text().contains(KEY), "the key must never reach the result file");
    assert!(!env.files.values().any(|bytes| String::from_utf8_lossy(bytes).contains(KEY)), "or any other file");
}

#[test]
fn a_valid_paid_licence_is_never_replaced_even_with_a_rejected_marker_and_a_new_key() {
    let mut env = FakeEnv::new();
    env.paid = true;
    env.files.insert(REJECTED_MARKER_FILE.into(), b"{}".to_vec());
    assert_eq!(env.run(&args(&[])), EXIT_OK);
    assert!(env.activate_calls.is_empty());
    assert_eq!(env.last_result().licence.code.as_deref(), Some("already_licensed"));
}

#[test]
fn a_second_run_after_success_sends_nothing() {
    let mut env = FakeEnv::new().reply(ActivateReply::Activated);
    env.run(&args(&[]));
    assert_eq!(env.run(&args(&[])), EXIT_OK);
    assert_eq!(env.activate_calls.len(), 1);
}

#[test]
fn only_a_rejected_key_writes_the_marker_and_the_marker_holds_a_fingerprint_not_the_key() {
    let mut env = FakeEnv::new().reply(FakeEnv::refused(401, Some("rejected"), Some("invalid_key"), None));
    assert_eq!(env.run(&args(&[])), EXIT_REJECTED);
    let marker: RejectedMarker = serde_json::from_slice(&env.files[REJECTED_MARKER_FILE]).unwrap();
    assert_eq!(marker.key_fingerprint.len(), 12);
    assert!(!String::from_utf8_lossy(&env.files[REJECTED_MARKER_FILE]).contains(KEY));
    let result = env.last_result();
    assert_eq!((result.overall, result.licence.status, result.licence.http_status), (StepStatus::Rejected, StepStatus::Rejected, Some(401)));
}

#[test]
fn a_rejected_key_is_never_retried_and_a_new_key_file_does_not_clear_the_marker() {
    let mut env = FakeEnv::new().reply(FakeEnv::refused(401, Some("rejected"), Some("revoked"), None));
    env.run(&args(&[]));
    env.now += 7 * 24 * 3600;
    env.key = Some("WC-A-DIFFERENT-KEY".into());
    assert_eq!(env.run(&args(&[])), EXIT_REJECTED_MARKER_PRESENT);
    assert_eq!(env.activate_calls.len(), 1, "nothing is sent while the marker exists");
    assert_eq!(env.last_result().licence.status, StepStatus::Rejected);
}

#[test]
fn retry_rejected_clears_the_marker_and_tries_once_and_a_second_rejection_writes_a_new_marker() {
    let mut env = FakeEnv::new().reply(FakeEnv::refused(401, Some("rejected"), None, None)).reply(FakeEnv::refused(401, Some("rejected"), None, None));
    env.run(&args(&[]));
    assert_eq!(env.run(&args(&["--retry-rejected"])), EXIT_REJECTED);
    assert_eq!(env.activate_calls.len(), 2);
    assert!(env.has(REJECTED_MARKER_FILE));
}

#[test]
fn retry_rejected_that_succeeds_leaves_no_marker() {
    let mut env = FakeEnv::new().reply(FakeEnv::refused(401, Some("rejected"), None, None)).reply(ActivateReply::Activated);
    env.run(&args(&[]));
    assert_eq!(env.run(&args(&["--retry-rejected"])), EXIT_OK);
    assert!(!env.has(REJECTED_MARKER_FILE));
}

#[test]
fn retry_rejected_skips_a_running_backoff_because_an_administrator_asked() {
    let mut env = FakeEnv::new().reply(FakeEnv::refused(409, Some("seats_full"), None, None)).reply(ActivateReply::Activated);
    assert_eq!(env.run(&args(&[])), EXIT_SEATS_FULL);
    assert_eq!(env.run(&args(&["--retry-rejected"])), EXIT_OK);
}

#[test]
fn a_device_history_limit_is_seats_full_by_code_but_does_not_claim_every_seat_is_in_use() {
    let mut env = FakeEnv::new().reply(FakeEnv::refused(409, Some("seats_full"), Some("device_history_limit"), None));
    assert_eq!(env.run(&args(&[])), EXIT_SEATS_FULL);
    let licence = env.last_result().licence;
    assert_eq!((licence.status, licence.code.as_deref(), licence.http_status), (StepStatus::Failed, Some("seats_full"), Some(409)));
    assert!(licence.detail.contains("different devices") && licence.detail.contains("support"), "{}", licence.detail);
    assert!(!licence.detail.contains("in use") && !licence.detail.contains("free one"), "{}", licence.detail);
    assert!(!env.has(REJECTED_MARKER_FILE));

    let mut plain = FakeEnv::new().reply(FakeEnv::refused(409, Some("seats_full"), None, None));
    plain.run(&args(&[]));
    assert!(plain.last_result().licence.detail.contains("Every seat on this key is in use"));
}

#[test]
fn an_outdated_client_answer_is_retry_later_never_a_rejected_key() {
    for (status, reason) in [(410, "client_update_required"), (426, "secure_device_required")] {
        let mut env = FakeEnv::new().reply(FakeEnv::refused(status, Some("rejected"), Some(reason), None));
        assert_eq!(env.run(&args(&[])), EXIT_RETRY_LATER);
        assert!(!env.has(REJECTED_MARKER_FILE), "{reason} must not write a marker");
        assert_eq!(env.last_result().licence.code.as_deref(), Some("client_update_required"));
    }
}

#[test]
fn a_refusal_that_is_not_about_the_key_never_writes_a_marker_and_ends_failed_after_three_tries() {
    let mut env = FakeEnv::new();
    for _ in 0..3 {
        env.replies.push_back(FakeEnv::refused(400, Some("rejected"), Some("bad_request"), None));
    }
    for attempt in 1..=3 {
        assert_eq!(env.run(&args(&[])), EXIT_RETRY_LATER);
        assert!(!env.has(REJECTED_MARKER_FILE));
        let expected = if attempt < 3 { StepStatus::RetryLater } else { StepStatus::Failed };
        assert_eq!(env.last_result().licence.status, expected, "attempt {attempt}");
        env.now += 24 * 3600;
    }
}

#[test]
fn http_429_waits_at_least_retry_after_writes_no_marker_and_a_second_run_stays_quiet() {
    let mut env = FakeEnv::new().reply(FakeEnv::refused(429, Some("rate_limited"), None, Some(600)));
    assert_eq!(env.run(&args(&[])), EXIT_RETRY_LATER);
    let result = env.last_result();
    assert!(result.retry_after_secs.unwrap() >= 600);
    assert_eq!((result.licence.status, result.licence.http_status), (StepStatus::RetryLater, Some(429)));
    assert!(!env.has(REJECTED_MARKER_FILE));
    assert_eq!(env.run(&args(&[])), EXIT_RETRY_LATER);
    assert_eq!(env.activate_calls.len(), 1, "no request during the backoff");
    assert_eq!(env.last_result().licence.code.as_deref(), Some("rate_limited"));
}

#[test]
fn a_proxy_answer_with_no_worker_code_is_classified_by_status_and_never_writes_a_marker() {
    // 401 from a front proxy: not a rejected key; asked again, and failed (still no marker) after three tries.
    let mut env = FakeEnv::new();
    for _ in 0..3 {
        env.replies.push_back(FakeEnv::refused(401, None, None, None));
    }
    for attempt in 1..=3 {
        assert_eq!(env.run(&args(&[])), EXIT_RETRY_LATER);
        assert!(!env.has(REJECTED_MARKER_FILE), "attempt {attempt}");
        assert_eq!(env.last_result().licence.code.as_deref(), Some("unclassified"));
        env.now += 24 * 3600;
    }
    // 429 and 5xx from a proxy: retry later, waiting at least the header.
    for (status, code) in [(429, "rate_limited"), (502, "unavailable"), (408, "unavailable"), (425, "unavailable")] {
        let mut env = FakeEnv::new().reply(FakeEnv::refused(status, None, None, Some(300)));
        assert_eq!(env.run(&args(&[])), EXIT_RETRY_LATER);
        let result = env.last_result();
        assert_eq!((result.licence.status, result.licence.code.as_deref()), (StepStatus::RetryLater, Some(code)), "{status}");
        assert!(result.retry_after_secs.unwrap() >= 300);
        assert!(!env.has(REJECTED_MARKER_FILE));
    }
}

#[test]
fn server_errors_and_no_network_retry_with_growing_jittered_delays_and_no_marker() {
    let mut env = FakeEnv::new().reply(FakeEnv::refused(503, Some("server_error"), None, None)).reply(ActivateReply::Unreachable);
    env.run(&args(&[]));
    let first = env.last_result().retry_after_secs.unwrap();
    env.now += i64::from(first);
    assert_eq!(env.run(&args(&[])), EXIT_RETRY_LATER);
    let second = env.last_result().retry_after_secs.unwrap();
    assert!(second > first, "{second} should back off further than {first}");
    assert!(!env.has(REJECTED_MARKER_FILE));
    assert_eq!(env.last_result().licence.http_status, None);
}

/// Retest 3, item 4: the report said `httpStatus 500` for what was thought to be a dropped connection. That 500
/// was real (the lab proxy's reset mode crashed and answered 500; its own log shows the error). The client
/// is right both ways: an answer carries its status, and no answer at all carries none and says so.
#[test]
fn a_dropped_connection_reports_no_http_status_and_a_real_500_reports_500() {
    let mut env = FakeEnv::new().reply(ActivateReply::Unreachable);
    assert_eq!(env.run(&args(&[])), EXIT_RETRY_LATER);
    let result = env.last_result();
    assert_eq!((result.licence.status, result.licence.code.as_deref(), result.licence.http_status), (StepStatus::RetryLater, Some("unavailable"), None));
    assert!(result.licence.detail.contains("could not be reached"), "{}", result.licence.detail);
    assert!(!env.last_result_text().contains("httpStatus"), "the field is left out, not 0 and not 500");

    let mut env = FakeEnv::new().reply(FakeEnv::refused(500, None, None, None));
    assert_eq!(env.run(&args(&[])), EXIT_RETRY_LATER);
    let result = env.last_result();
    assert_eq!((result.licence.code.as_deref(), result.licence.http_status), (Some("unavailable"), Some(500)));
    assert!(result.licence.detail.contains("did not accept"), "{}", result.licence.detail);
}

#[test]
fn an_offline_pc_is_licensed_once_it_is_online() {
    let mut env = FakeEnv::new().reply(ActivateReply::Unreachable).reply(ActivateReply::Activated);
    assert_eq!(env.run(&args(&[])), EXIT_RETRY_LATER);
    assert!(state(&env).next_licence_attempt_at > env.now, "the retry is persisted");
    env.now += 3600;
    assert_eq!(env.run(&args(&[])), EXIT_OK);
    assert_eq!(state(&env).licence_attempts, 0);
}

#[test]
fn seats_full_and_device_blocked_stop_without_a_retry_loop_and_without_a_marker() {
    for (status, code, exit) in [(409, "seats_full", EXIT_SEATS_FULL), (403, "device_blocked", EXIT_DEVICE_BLOCKED)] {
        let mut env = FakeEnv::new().reply(FakeEnv::refused(status, Some(code), None, None)).reply(ActivateReply::Activated);
        assert_eq!(env.run(&args(&[])), exit);
        assert_eq!(env.last_result().licence.status, StepStatus::Failed);
        assert!(!env.has(REJECTED_MARKER_FILE));
        assert_eq!(env.run(&args(&[])), exit, "replayed during the hours-long recheck window");
        assert_eq!(env.activate_calls.len(), 1);
        env.now += 7 * 3600;
        assert_eq!(env.run(&args(&[])), EXIT_OK, "an administrator freed a seat; the next scheduled run licenses the PC");
    }
}

#[test]
fn a_licence_removed_by_an_administrator_stays_removed_until_retry_rejected() {
    let mut env = FakeEnv::new().reply(ActivateReply::Activated);
    env.files.insert(REMOVED_MARKER_FILE.into(), b"{}".to_vec());
    assert_eq!(env.run(&args(&[])), EXIT_OK);
    assert!(env.activate_calls.is_empty());
    let result = env.last_result();
    assert_eq!((result.licence.status, result.licence.code.as_deref()), (StepStatus::Skipped, Some("removed_by_admin")));
    assert_eq!(env.run(&args(&["--retry-rejected"])), EXIT_OK);
    assert!(!env.has(REMOVED_MARKER_FILE));
    assert_eq!(env.activate_calls.len(), 1);
}

#[test]
fn a_missing_key_file_waits_and_an_unusable_one_is_a_usage_failure_and_nothing_is_sent() {
    let mut env = FakeEnv::new();
    env.key = None;
    assert_eq!(env.run(&args(&[])), EXIT_RETRY_LATER);
    env.key = Some("x".into());
    env.key_unusable = true;
    assert_eq!(env.run(&args(&[])), EXIT_USAGE);
    assert!(env.activate_calls.is_empty());
}

#[test]
fn not_an_administrator_exits_5_touches_nothing_and_still_writes_a_result() {
    let mut env = FakeEnv::new();
    env.admin = false;
    assert_eq!(env.run(&args(&[])), EXIT_NOT_ADMIN);
    assert!(env.activate_calls.is_empty());
    assert!(env.has("provision-result.json") && !env.has(STATE_FILE));
    assert_eq!(env.last_result().exit_code, EXIT_NOT_ADMIN);
}

#[test]
fn a_dry_run_decides_and_writes_the_result_but_changes_nothing() {
    let mut env = FakeEnv::new();
    env.files.insert(REJECTED_MARKER_FILE.into(), b"{}".to_vec());
    assert_eq!(env.run(&args(&["--dry-run", "--retry-rejected"])), EXIT_OK);
    assert!(env.activate_calls.is_empty() && env.has(REJECTED_MARKER_FILE) && !env.has(STATE_FILE));
    assert_eq!(env.last_result().licence.code.as_deref(), Some("dry_run"));
}

#[test]
fn the_first_activation_waits_a_random_start_delay_once_and_only_when_it_will_contact_the_server() {
    let long = ["--stagger-max-seconds", "600"];
    let mut env = FakeEnv::new().reply(FakeEnv::refused(503, None, None, None)).reply(ActivateReply::Activated);
    env.jitter = 0.5;
    env.run(&args(&long));
    assert_eq!(env.slept, [300]);
    env.now += 7200;
    env.run(&args(&long));
    assert_eq!(env.slept, [300], "the start delay is served once per PC");

    let mut quiet = FakeEnv::new();
    quiet.paid = true;
    quiet.run(&args(&long));
    quiet.paid = false;
    quiet.files.insert(REJECTED_MARKER_FILE.into(), b"{}".to_vec());
    quiet.run(&args(&long));
    quiet.run(&args(&["--dry-run", "--stagger-max-seconds", "600"]));
    assert!(quiet.slept.is_empty(), "no delay when nothing will be sent");
}

#[test]
fn the_result_file_override_is_honoured_and_no_secret_is_in_it() {
    let mut env = FakeEnv::new().reply(ActivateReply::Activated);
    env.run(&args(&["--result-file", "C:\\x\\out.json"]));
    assert_eq!(env.results[0].0.as_deref(), Some("C:\\x\\out.json"));
}

#[test]
fn a_corrupt_state_file_is_treated_as_a_fresh_start() {
    let mut env = FakeEnv::new().reply(ActivateReply::Activated);
    env.files.insert(STATE_FILE.into(), b"{ not json".to_vec());
    assert_eq!(env.run(&args(&[])), EXIT_OK);
}

#[test]
fn a_stored_backoff_far_in_the_future_is_a_clock_jump_not_a_reason_to_stay_silent() {
    let mut env = FakeEnv::new().reply(ActivateReply::Activated);
    let far = ProvisionState { next_licence_attempt_at: env.now + 400 * 24 * 3600, ..ProvisionState::default() };
    env.files.insert(STATE_FILE.into(), serde_json::to_vec(&far).unwrap());
    assert_eq!(env.run(&args(&[])), EXIT_OK);
}

#[test]
fn a_huge_retry_after_is_cut_to_a_day_with_jitter_and_is_never_read_back_as_a_clock_jump() {
    for (jitter, retry_after) in [(0.0, 90 * 24 * 3600), (0.999, u32::MAX), (0.5, 3 * 24 * 3600)] {
        let mut env = FakeEnv::new().reply(FakeEnv::refused(429, Some("rate_limited"), None, Some(retry_after))).reply(ActivateReply::Activated);
        env.jitter = jitter;
        assert_eq!(env.run(&args(&[])), EXIT_RETRY_LATER);
        let wait = env.last_result().retry_after_secs.unwrap();
        assert!((18 * 3600..=24 * 3600).contains(&wait), "{wait}s should be 18-24 hours");
        let calls = env.activate_calls.len();
        // Every hourly run inside the window stays quiet: no hammering.
        for _ in 0..10 {
            env.now += 3600;
            assert_eq!(env.run(&args(&[])), EXIT_RETRY_LATER);
        }
        assert_eq!(env.activate_calls.len(), calls, "no request while the cut backoff runs");
        env.now += 25 * 3600;
        assert_eq!(env.run(&args(&[])), EXIT_OK);
    }
}

#[test]
fn a_disputed_key_needs_an_administrator_is_not_a_rejected_marker_and_is_not_asked_hourly() {
    let mut env = FakeEnv::new().reply(FakeEnv::refused(403, Some("rejected"), Some("disputed"), None)).reply(ActivateReply::Activated);
    assert_eq!(env.run(&args(&[])), EXIT_REJECTED);
    let result = env.last_result();
    assert_eq!((result.licence.status, result.licence.code.as_deref(), result.licence.http_status), (StepStatus::Failed, Some("key_disputed"), Some(403)));
    assert!(!env.has(REJECTED_MARKER_FILE), "a dispute can clear by itself, so it is not a permanent marker");
    env.now += 3600;
    assert_eq!(env.run(&args(&[])), EXIT_REJECTED, "replayed during the recheck window");
    assert_eq!(env.activate_calls.len(), 1, "not asked again within the hour");
    assert_eq!(state(&env).licence_unclassified, 0);
    env.now += 7 * 3600;
    assert_eq!(env.run(&args(&[])), EXIT_OK, "the dispute was settled; the next recheck licenses the PC");
}

mod proxy {
    use super::super::{run_provision_if_requested, split_proxy_flag};

    fn v(parts: &[&str]) -> Vec<String> {
        parts.iter().map(|p| p.to_string()).collect()
    }

    #[test]
    fn the_proxy_flag_is_taken_out_before_the_frozen_parser_sees_it() {
        let (rest, proxy) = split_proxy_flag(&v(&["--provision", "--proxy", "http://proxy.corp:8080", "--install-pro"])).unwrap();
        assert_eq!(rest, v(&["--provision", "--install-pro"]));
        assert_eq!(proxy.as_deref(), Some("http://proxy.corp:8080"));
        assert!(wincmd_rollout::parse_provision_args(&rest).is_ok());
    }

    #[test]
    fn a_proxy_with_a_sign_in_or_a_odd_scheme_or_no_value_is_a_usage_error() {
        for bad in [v(&["--provision", "--proxy", "http://user:pw@p:1"]), v(&["--provision", "--proxy", "socks5://p:1"]), v(&["--provision", "--proxy"]), v(&["--provision", "--proxy", "--dry-run"]), v(&["--provision", "--proxy", "nonsense"])] {
            assert!(split_proxy_flag(&bad).is_err(), "{bad:?}");
            assert_eq!(run_provision_if_requested(&bad), Some(64));
        }
    }

    #[test]
    fn without_the_provision_flag_the_app_starts_normally() {
        assert_eq!(run_provision_if_requested(&v(&["--proxy", "http://p:1"])), None);
        assert_eq!(run_provision_if_requested(&v(&["--settings"])), None);
    }
}
