// SPDX-License-Identifier: AGPL-3.0-or-later
// src-tauri/commander-free/src/rollout_provision/tests/retry.rs
//
// Licence refusals that are not about the key, HTTP 429, proxy answers, server errors and dropped connections.
// Moved out of tests.rs unchanged; the shared fakes and helpers stay in the parent.

use super::*;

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
