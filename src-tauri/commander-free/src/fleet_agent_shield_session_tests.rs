// SPDX-License-Identifier: AGPL-3.0-or-later
// Request-free camera observations and terminal answers for Shield requests a
// Windows session cannot run.
use super::*;
use serde_json::json;
use std::sync::Mutex as StdMutex;
use std::time::{Duration, Instant};

async fn tick(
    tracker: &mut CameraObservationTracker,
    now: Instant,
    linked: bool,
    status: serde_json::Value,
    send_result: Result<(), String>,
) -> Vec<&'static str> {
    let sent = StdMutex::new(Vec::new());
    camera_observation_tick_with(
        tracker,
        now,
        || async move { linked },
        || async move { Ok(status) },
        |observation| {
            sent.lock().unwrap().push(observation);
            async move { send_result }
        },
    )
    .await;
    sent.into_inner().unwrap()
}

fn no_camera() -> serde_json::Value {
    json!({"running": false, "detectorProcessRunning": false, "cameraAvailable": false,
           "cameraStatus": "hardware_unavailable", "isWindowsServer": true})
}

#[test]
fn camera_status_maps_to_a_closed_request_free_vocabulary() {
    assert_eq!(camera_observation_status(&no_camera()), Some("camera_observed_hardware_unavailable"));
    for (status, expected) in [
        ("windows_camera_policy_denied", "camera_observed_windows_camera_policy_denied"),
        ("app_camera_permission_denied", "camera_observed_app_camera_permission_denied"),
        ("unknown", "camera_observed_status_unknown"),
    ] {
        let read = json!({"running": false, "cameraAvailable": false, "cameraStatus": status});
        assert_eq!(camera_observation_status(&read), Some(expected), "{status}");
    }
    let available = json!({"running": false, "cameraAvailable": true, "cameraStatus": "available"});
    assert_eq!(camera_observation_status(&available), Some("camera_observed_available"));
    assert_eq!(camera_observation_status(&json!({"running": true})), Some("camera_observed_available"));
    // A failed read or a starting detector (camera not probed) is not evidence.
    assert_eq!(camera_observation_status(&json!({"error": true, "cameraStatus": "unknown"})), None);
    let starting = json!({"running": false, "detectorProcessRunning": true, "cameraStatus": "unknown"});
    assert_eq!(camera_observation_status(&starting), None);
}

#[tokio::test]
async fn camera_observation_is_sent_without_a_request_or_session_check_and_only_on_change() {
    let mut tracker = CameraObservationTracker::default();
    let start = Instant::now();
    // The tick has no session guard and no command id: a multi-session
    // device with no camera still reports it on the first tick.
    assert_eq!(
        tick(&mut tracker, start, true, no_camera(), Ok(())).await,
        ["camera_observed_hardware_unavailable"]
    );
    // Not due again before the probe interval.
    assert!(tick(&mut tracker, start + Duration::from_secs(5), true, json!({"cameraAvailable": true}), Ok(())).await.is_empty());
    // Due, unchanged: nothing sent.
    let later = start + CAMERA_PROBE_INTERVAL;
    assert!(tick(&mut tracker, later, true, no_camera(), Ok(())).await.is_empty());
    // Changed: sent.
    let changed = json!({"running": false, "cameraAvailable": true, "cameraStatus": "available"});
    assert_eq!(
        tick(&mut tracker, later + CAMERA_PROBE_INTERVAL, true, changed, Ok(())).await,
        ["camera_observed_available"]
    );
    // An agent restart forgets what was sent: the next tick resends it.
    tracker.reset();
    assert_eq!(
        tick(&mut tracker, later + CAMERA_PROBE_INTERVAL, true, no_camera(), Ok(())).await,
        ["camera_observed_hardware_unavailable"]
    );
}

#[tokio::test]
async fn camera_observation_waits_for_a_link_and_retries_a_failed_delivery() {
    let mut tracker = CameraObservationTracker::default();
    let start = Instant::now();
    assert!(tick(&mut tracker, start, false, no_camera(), Ok(())).await.is_empty());
    let linked_at = start + CAMERA_LINK_RECHECK;
    assert_eq!(
        tick(&mut tracker, linked_at, true, no_camera(), Err("pipe closed".into())).await,
        ["camera_observed_hardware_unavailable"]
    );
    let retry_at = linked_at + CAMERA_PROBE_INTERVAL;
    assert_eq!(
        tick(&mut tracker, retry_at, true, no_camera(), Ok(())).await,
        ["camera_observed_hardware_unavailable"]
    );
    // An older Pro that rejects the status is not retried until it restarts.
    let mut old_pro = CameraObservationTracker::default();
    let rejected = Err("unknown privacy-shield status".to_string());
    assert_eq!(tick(&mut old_pro, start, true, no_camera(), rejected).await.len(), 1);
    assert!(tick(&mut old_pro, start + CAMERA_PROBE_INTERVAL, true, no_camera(), Ok(())).await.is_empty());
}

#[test]
fn only_session_and_console_rejections_block_a_shield_request() {
    let forbidden = shield_service_error("service rejected request: forbidden ");
    assert!(shield_blocked_by_session(SHIELD_SESSION_UNCONFIRMED, "n/a"));
    assert!(shield_blocked_by_session(forbidden, "peer_wrong_session"));
    for reason in ["peer_path_not_allowed", "peer_identity_unavailable", "peer_rate_limited", "n/a"] {
        assert!(!shield_blocked_by_session(forbidden, reason), "{reason}");
    }
    for error in [SHIELD_HANDOFF_MISMATCH, SHIELD_EPOCH_NOT_ADOPTED, SHIELD_YIELDED, "other"] {
        assert!(!shield_blocked_by_session(error, "peer_wrong_session"), "{error}");
    }
}

#[test]
fn stop_with_no_detector_succeeds_and_everything_else_is_session_unavailable() {
    assert_eq!(session_blocked_request_status(false, true), "stopped");
    assert_eq!(session_blocked_request_status(false, false), "session_unavailable");
    assert_eq!(session_blocked_request_status(true, true), "session_unavailable");
    assert_eq!(session_blocked_request_status(true, false), "session_unavailable");
}

#[test]
fn an_older_pro_gets_start_failed_only_for_a_blocked_start() {
    assert_eq!(legacy_shield_status_fallback("session_unavailable", Some(true)), Some("start_failed"));
    // A STOP must not tell old Pro that Shield stopped or failed to start.
    assert_eq!(legacy_shield_status_fallback("session_unavailable", Some(false)), None);
    assert_eq!(legacy_shield_status_fallback("session_unavailable", None), None);
    // The generic reporter never knows the direction.
    for status in ["runtime_dependency_missing", "model_download_failed", "model_invalid"] {
        assert_eq!(legacy_shield_status_fallback(status, None), Some("start_failed"), "{status}");
    }
    for status in ["stopped", "running_fleet_session", "received", "camera_observed_available"] {
        assert_eq!(legacy_shield_status_fallback(status, Some(true)), None, "{status}");
    }
}

#[tokio::test]
async fn the_rejection_reason_belongs_to_the_scoped_apply_only() {
    let (result, reason) = with_shield_service_rejection(async {
        SHIELD_SERVICE_REJECTION.with(|last| last.set("peer_wrong_session"));
        Err("blocked".to_string())
    })
    .await;
    assert_eq!((result, reason), (Err("blocked".to_string()), "peer_wrong_session"));
    let (_, untouched) = with_shield_service_rejection(async { Ok(()) }).await;
    assert_eq!(untouched, "n/a");
    // Outside a scope nothing is recorded (and nothing panics).
    assert!(SHIELD_SERVICE_REJECTION.try_with(|_| ()).is_err());
}

#[test]
fn a_terminal_answer_is_sent_once_per_request_and_progress_does_not_suppress_it() {
    let id = "00000000-0000-4000-8000-000000000a01";
    let reported = Arc::new(Mutex::new(std::collections::BTreeSet::new()));
    reported.lock().unwrap().insert(fleet_shield_report_key(Some(id), "received"));
    reported.lock().unwrap().insert(fleet_shield_report_key(None, "stopped"));
    assert!(!session_blocked_request_reported(&reported, id));
    for status in ["session_unavailable", "stopped"] {
        let reported = Arc::new(Mutex::new(std::collections::BTreeSet::new()));
        reported.lock().unwrap().insert(fleet_shield_report_key(Some(id), status));
        assert!(session_blocked_request_reported(&reported, id), "{status}");
        assert!(!session_blocked_request_reported(&reported, "00000000-0000-4000-8000-000000000a02"));
    }
}

#[test]
fn local_observation_keys_do_not_include_camera_observations() {
    // Camera observations have their own tracker; forgetting local keys on an
    // agent restart must not depend on them.
    let mut reported = std::collections::BTreeSet::new();
    reported.insert(fleet_shield_report_key(None, "stopped"));
    reported.insert(fleet_shield_report_key(Some("00000000-0000-4000-8000-000000000a03"), "session_unavailable"));
    forget_local_observations(&mut reported);
    assert_eq!(reported.len(), 1, "request-scoped terminal keys survive");
}
