// SPDX-License-Identifier: AGPL-3.0-or-later
// Only harmless scripts and read-only Windows subscriptions run here.
use super::*;
use std::time::Duration;
use tokio::io::{AsyncBufReadExt, BufReader};

#[tokio::test]
async fn shell_action_runs_a_multiline_script_with_no_blank_line_after_it() {
    let folder = tempfile::tempdir().expect("fixture folder");
    let marker = folder.path().join("marker.txt");
    let script = format!(
        "if ($true) {{\n    foreach ($n in 1) {{\n        [IO.File]::WriteAllText('{}', 'ran')\n    }}\n}}",
        marker.display().to_string().replace('\'', "''")
    );
    run_shell_script(&script).await.expect("shell action");
    assert_eq!(
        std::fs::read_to_string(marker).expect("marker written"),
        "ran"
    );
}

#[tokio::test]
async fn shell_action_reports_failure_instead_of_success() {
    for script in [
        "if ($true) {\n    'unclosed'",
        "throw 'boom'\n'after'",
        "Get-Item -LiteralPath 'C:\\no-such-item-wc-fixture'",
        "exit 3",
    ] {
        assert!(run_shell_script(script).await.is_err(), "{script}");
    }
}

/// Output lines seen within a few seconds, and whether the host was still running.
async fn observe(watcher: Watcher) -> (Vec<String>, bool) {
    let mut child = watcher.spawn().await.expect("start watcher");
    let mut lines = BufReader::new(child.stdout.take().expect("stdout")).lines();
    let mut seen = Vec::new();
    let deadline = tokio::time::Instant::now() + Duration::from_secs(8);
    let running = loop {
        match tokio::time::timeout_at(deadline, lines.next_line()).await {
            Ok(Ok(Some(line))) => seen.push(line),
            Ok(_) => break false,
            Err(_) => break true,
        }
    };
    let _ = child.kill().await;
    (seen, running)
}

#[tokio::test]
async fn usb_watchers_stay_running_with_and_without_a_device() {
    for (delay, device) in [(0, Some(r"USB\VID_0000&PID_0000")), (5, None)] {
        let watcher = usb_watcher("remove", delay, device, Some("o'$(x)"));
        let (seen, running) = observe(watcher).await;
        assert!(running, "delay {delay}: watcher exited: {seen:?}");
        assert!(
            !seen.iter().any(|line| line.starts_with("FLOW_ERROR|")),
            "delay {delay}: {seen:?}"
        );
    }
}

#[tokio::test]
async fn process_watcher_stays_running_or_says_why_it_cannot() {
    let (seen, running) = observe(process_watcher("no-such'name.exe", "started")).await;
    let refused = seen.iter().any(|line| line.starts_with("FLOW_ERROR|"));
    assert!(running != refused, "running={running} {seen:?}");
}

#[test]
fn watcher_queries_escape_wql_and_keep_flow_text_out_of_the_script() {
    let usb = usb_watcher("insert", 0, Some(r"USB\A'B"), Some("$(name)"));
    assert_eq!(
        usb.query,
        r"SELECT * FROM __InstanceCreationEvent WITHIN 2 WHERE TargetInstance ISA 'Win32_PnPEntity' AND TargetInstance.DeviceID LIKE '%USB\\A\'B%'"
    );
    assert!(!usb.script.contains("$(name)"));
    let any = usb_watcher("remove", 0, None, None).query;
    assert!(any.contains("__InstanceDeletionEvent"));
    assert!(
        any.contains(r"TargetInstance.DeviceID LIKE 'USB\\%'"),
        "{any}"
    );
    assert!(
        any.contains("NOT TargetInstance.DeviceID LIKE '%&MI[_]%'"),
        "{any}"
    );
    assert_eq!(usb_watcher("remove", 0, Some(" "), Some("")).query, any);
    let named = usb_watcher("remove", 0, None, Some("Kingston")).query;
    assert!(!named.contains("DeviceID"), "{named}");
    assert!(usb_watcher("remove", 9, None, None)
        .query
        .contains("__InstanceOperationEvent"));
    assert_eq!(
        process_watcher("a'b.exe", "stopped").query,
        r"SELECT * FROM Win32_ProcessStopTrace WHERE ProcessName = 'a\'b.exe'"
    );
}

#[test]
fn lid_trigger_fires_only_when_an_open_lid_closes() {
    let mut state = None;
    let fired: Vec<bool> = [false, false, true, true, false, false, true, false]
        .into_iter()
        .map(|open| lid_just_closed(&mut state, open))
        .collect();
    assert_eq!(
        fired,
        [false, false, false, false, true, false, false, true]
    );
}

#[test]
fn lid_callback_reads_the_state_and_ignores_other_events() {
    let (sender, mut receiver) = mpsc::unbounded_channel::<bool>();
    let context = std::ptr::from_ref(&sender).cast();
    let setting = LidSetting {
        setting: GUID_LIDSWITCH_STATE_CHANGE,
        data_length: 4,
        lid_open: 0,
    };
    let data = std::ptr::from_ref(&setting).cast();
    // SAFETY: both pointers reference live values of the documented layout.
    unsafe {
        on_lid_setting(context, 0, data);
        on_lid_setting(context, PBT_POWERSETTINGCHANGE, data);
        on_lid_setting(context, PBT_POWERSETTINGCHANGE, std::ptr::null());
    }
    assert_eq!(receiver.try_recv(), Ok(false));
    assert!(receiver.try_recv().is_err());
}

#[test]
fn lid_notification_registers_and_unregisters() {
    let (sender, _receiver) = mpsc::unbounded_channel();
    drop(LidWatch::register(sender).expect("lid notification"));
}
