// No test here runs a real command: steps only reach the recording stub.

use super::rule::{command, default_sequence, default_steps};
use super::*;
use std::sync::Mutex;

const MS: fn(u64) -> Duration = Duration::from_millis;

fn presses(times: &[(&str, u64)]) -> Vec<bool> {
    let start = Instant::now();
    let mut taps = Taps::new(default_sequence());
    times
        .iter()
        .map(|(key, at)| taps.press(key, start + MS(*at)))
        .collect()
}

#[test]
fn three_presses_inside_one_second_fire_on_the_third() {
    assert_eq!(
        presses(&[("F12", 0), ("F12", 400), ("F12", 1000)]),
        [false, false, true]
    );
}

#[test]
fn a_third_press_after_the_window_does_not_fire() {
    assert_eq!(
        presses(&[("F12", 0), ("F12", 400), ("F12", 1001)]),
        [false, false, false]
    );
}

#[test]
fn the_window_slides_and_the_count_restarts_after_firing() {
    assert_eq!(
        presses(&[
            ("F12", 0),
            ("F12", 600),
            ("F12", 1200),
            ("F12", 1300),
            ("F12", 1400),
            ("F12", 1500),
        ]),
        [false, false, false, true, false, false]
    );
}

#[test]
fn key_repeat_counts_and_modifiers_and_other_keys_do_not_reset() {
    // A held key sends repeated key-downs; the old listener counted them.
    assert_eq!(
        presses(&[("F12", 0), ("F12", 500), ("F12", 533)]),
        [false, false, true]
    );
    assert_eq!(
        presses(&[
            ("f12", 0),
            ("Shift", 10),
            ("F12", 20),
            ("F1", 30),
            ("F12", 40)
        ]),
        [false, false, false, false, true]
    );
}

fn rule(patch: Value) -> Vec<Value> {
    let mut rule = json!({
        "id": "contingency", "name": "Contingency", "system": true, "enabled": true,
        "triggers": [{ "type": "KeySequenceTrigger", "key": "F12", "taps": 3, "windowMs": 1000 }],
        "conditions": [],
        "actions": [
            { "type": "SignalAction", "targetRole": "admins", "signalType": "contingency" },
            { "type": "CommandAction", "command": "Disconnect-AllRDPSessions", "params": null },
            { "type": "CommandAction", "command": "Start-ContingencySequence", "params": null }
        ]
    });
    for (key, value) in patch.as_object().expect("patch") {
        rule[key] = value.clone();
    }
    vec![rule]
}

fn shipped() -> Plan {
    Plan::Armed {
        sequences: vec![default_sequence()],
        steps: default_steps(),
    }
}

#[test]
fn shipped_rule_is_armed_whether_or_not_it_was_ever_saved() {
    assert_eq!(resolve(&[]), shipped());
    assert_eq!(resolve(&rule(json!({}))), shipped());
    assert_eq!(
        resolve(&rule(json!({ "triggers": [], "actions": [] }))),
        shipped()
    );
}

#[test]
fn a_saved_change_to_the_rule_is_respected() {
    for patch in [
        json!({ "enabled": false }),
        json!({ "triggers": [{ "type": "HotkeyTrigger", "hotkey": "Ctrl+Alt+K" }] }),
        json!({ "triggers": [{ "type": "KeySequenceTrigger", "key": "F12", "taps": 1, "windowMs": 1000 }] }),
        json!({ "conditions": [{ "type": "TimeCondition", "startHour": 9, "endHour": 17 }] }),
        json!({ "actions": [{ "type": "CommandAction", "command": "" }] }),
        json!({ "actions": [{ "type": "SomethingElse" }] }),
        json!({ "actions": [{ "type": "ShellAction", "script": " " }] }),
        json!({ "actions": [{ "type": "HTTPAction", "method": "POST", "url": "" }] }),
        json!({ "actions": [{ "type": "ParallelGroup", "actions": [] }] }),
    ] {
        assert!(
            matches!(resolve(&rule(patch.clone())), Plan::Off(_)),
            "{patch}"
        );
    }
    let changed = resolve(&rule(json!({
        "triggers": [{ "type": "KeySequenceTrigger", "key": "Pause", "taps": 4, "windowMs": 2000 }],
        "actions": [
            { "type": "CommandAction", "command": "Disconnect-OwnRDP" },
            { "type": "ShellAction", "script": "exit 0" }
        ]
    })));
    assert_eq!(
        changed,
        Plan::Armed {
            sequences: vec![Sequence {
                key: "Pause".to_string(),
                taps: 4,
                window: MS(2000),
            }],
            steps: vec![
                command("Disconnect-AllRDPSessions"),
                Step::Unsupported("shell script")
            ],
        }
    );
}

#[test]
fn no_other_saved_rule_is_armed() {
    let mut stored = rule(json!({ "enabled": false }));
    let mut other = rule(json!({}))[0].clone();
    other["id"] = json!("flow-user-1");
    stored.push(other);
    assert!(matches!(resolve(&stored), Plan::Off(_)));
}

#[tokio::test]
async fn the_sequence_reaches_the_action_once() {
    let (keys, mut received) = tokio::sync::mpsc::unbounded_channel();
    for name in ["F12", "F12", "A", "F12", "F12"] {
        let event = KeyEvent {
            vk: 0,
            key_name: name.to_string(),
            normalized_char: None,
            is_commit: false,
            is_backspace: false,
        };
        keys.send(event).expect("send");
    }
    drop(keys);
    let mut fired = 0;
    listen(&mut received, vec![default_sequence()], || fired += 1).await;
    assert_eq!(fired, 1);
}

async fn run_recorded(steps: &[Step], fail: &str) -> (Vec<String>, Result<(), String>) {
    let calls = Mutex::new(Vec::new());
    let run = |name: String, params: HashMap<String, String>| {
        let mut params: Vec<_> = params
            .into_iter()
            .map(|(k, v)| format!("{k}={v}"))
            .collect();
        params.sort();
        calls
            .lock()
            .unwrap()
            .push(format!("{name} {}", params.join(",")));
        let failed = name == fail;
        async move {
            if failed {
                Err("stub failure".to_string())
            } else {
                Ok(())
            }
        }
    };
    let notify = |_: Value| {};
    let result = run_steps(steps, &run, &notify).await;
    (calls.into_inner().unwrap(), result)
}

#[tokio::test]
async fn shipped_steps_run_in_order() {
    let (calls, result) = run_recorded(&default_steps(), "").await;
    assert_eq!(
        calls,
        [
            "Send-ContingencySignal SignalType=contingency,TargetRole=admins",
            "Disconnect-AllRDPSessions ",
            "Start-ContingencySequence ",
        ]
    );
    assert_eq!(result, Ok(()));
}

#[tokio::test]
async fn a_failed_step_stops_the_rest() {
    let (calls, result) = run_recorded(&default_steps(), "Disconnect-AllRDPSessions").await;
    assert_eq!(calls.len(), 2);
    assert_eq!(result, Err("step 2 failed: stub failure".to_string()));
}

#[tokio::test]
async fn an_unsupported_step_stops_the_run_there() {
    let steps = [
        command("First"),
        Step::Unsupported("shell script"),
        command("Never"),
    ];
    let (calls, result) = run_recorded(&steps, "").await;
    assert_eq!(calls, ["First "]);
    assert!(result.expect_err("stops").starts_with("step 2 failed"));
    assert!(has_unsupported(&[Step::Parallel(steps.to_vec())]));
    assert!(!has_unsupported(&default_steps()));
}

#[tokio::test]
async fn a_parallel_group_runs_every_member_before_stopping() {
    let steps = [
        Step::Parallel(vec![command("Fails"), command("Also")]),
        command("Never"),
    ];
    let (calls, result) = run_recorded(&steps, "Fails").await;
    assert_eq!(calls, ["Fails ", "Also "]);
    assert!(result.is_err());
}

#[test]
fn old_repairs_fill_only_the_positions_the_old_engine_filled() {
    let empty = json!({ "type": "CommandAction", "command": "" });
    let signal =
        json!({ "type": "SignalAction", "targetRole": "admins", "signalType": "contingency" });
    let repaired = resolve(&rule(json!({ "actions": [signal, empty, empty] })));
    assert_eq!(repaired, shipped());
    assert!(matches!(
        resolve(&rule(json!({ "actions": [empty] }))),
        Plan::Off(_)
    ));
}
