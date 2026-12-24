use super::*;
use std::sync::Mutex;

/// Records what a manual run asks for; `start` only stores dispatches, so no
/// test can execute a real action.
struct Stub {
    reply: Result<Value, String>,
    ingested: Mutex<Vec<Value>>,
    started: Mutex<Vec<Value>>,
    published: Mutex<usize>,
}

impl Stub {
    fn replying(reply: Result<Value, String>) -> Self {
        Self {
            reply,
            ingested: Mutex::default(),
            started: Mutex::default(),
            published: Mutex::default(),
        }
    }
}

impl ManualRunPorts for Stub {
    async fn ingest(&self, args: Value) -> Result<Value, String> {
        self.ingested.lock().unwrap().push(args);
        self.reply.clone()
    }
    fn publish_log(&self, log: &[Value]) {
        *self.published.lock().unwrap() += log.len();
    }
    fn start(&self, dispatches: Vec<Value>) {
        self.started.lock().unwrap().extend(dispatches);
    }
}

fn rule(triggers: Value) -> Value {
    json!({
        "id": "r1", "name": "Flow one", "enabled": false,
        "triggers": triggers, "conditions": [],
        "actions": [{ "type": "NotifyAction", "message": "hi", "severity": "info" }],
    })
}

fn view_for(rule: &Value) -> WorldView {
    WorldView {
        world: json!({ "nowMs": 1 }),
        rules: manual_rules(rule),
    }
}

fn admitted() -> Value {
    json!({
        "dispatches": [{ "ruleId": "r1", "ruleName": "Flow one", "actions": [{ "type": "NotifyAction" }, { "type": "DelayAction" }] }],
        "log": [{ "ruleId": "r1", "level": "info", "reason": "admit", "message": "rule 'Flow one' admitted with 2 action(s)" }],
    })
}

#[test]
fn every_editable_trigger_becomes_the_event_it_would_match() {
    let cases = [
        (
            json!({ "type": "SettingChangedTrigger", "path": "a.b", "to": false }),
            json!({ "type": "SettingChanged", "path": "a.b", "from": null, "to": false }),
        ),
        (
            json!({ "type": "SettingChangedTrigger", "path": "a.b" }),
            json!({ "type": "SettingChanged", "path": "a.b", "from": null, "to": null }),
        ),
        (
            json!({ "type": "GazeTrigger", "kind": "no_face" }),
            json!({ "type": "Gaze", "kind": "no_face" }),
        ),
        (
            json!({ "type": "GazeTrigger", "kind": null }),
            json!({ "type": "Gaze", "kind": "look_away" }),
        ),
        (
            json!({ "type": "USBTrigger", "mode": "insert", "deviceInstanceId": "USB\\X", "deviceName": "Key" }),
            json!({ "type": "Usb", "mode": "insert", "deviceInstanceId": "USB\\X", "deviceName": "Key" }),
        ),
        (
            json!({ "type": "USBTrigger", "mode": "remove" }),
            json!({ "type": "Usb", "mode": "remove", "deviceInstanceId": null, "deviceName": null }),
        ),
        (
            json!({ "type": "RansomwareMonitorTrigger" }),
            json!({ "type": "RansomwareMonitor" }),
        ),
        (
            json!({ "type": "PasteMonitorTrigger", "pattern_contains": "Token", "severity": "warning" }),
            json!({ "type": "PasteMonitor", "pattern": "Token", "severity": "warning" }),
        ),
        (
            json!({ "type": "PasteMonitorTrigger" }),
            json!({ "type": "PasteMonitor", "pattern": "", "severity": "" }),
        ),
        (
            json!({ "type": "DecoyMonitorTrigger", "path_contains": "bait" }),
            json!({ "type": "DecoyMonitor", "path": "bait" }),
        ),
        (
            json!({ "type": "WifiGuardTrigger", "ssid_contains": "Cafe" }),
            json!({ "type": "WifiGuard", "ssid": "Cafe" }),
        ),
        (
            json!({ "type": "WifiGuardTrigger" }),
            json!({ "type": "WifiGuard", "ssid": null }),
        ),
    ];
    for (trigger, event) in cases {
        assert_eq!(
            manual_event(&rule(json!([trigger.clone()]))),
            Ok(event),
            "{trigger}"
        );
    }
}

#[test]
fn the_first_runnable_trigger_is_used_and_unknown_ones_are_skipped() {
    let triggers =
        json!([{ "type": "HotkeyTrigger" }, { "type": "GazeTrigger", "kind": "no_face" }]);
    assert_eq!(manual_event(&rule(triggers)).unwrap()["kind"], "no_face");
}

#[test]
fn a_flow_with_no_runnable_trigger_is_refused() {
    for triggers in [
        json!([]),
        json!([{ "type": "HotkeyTrigger" }]),
        json!([{ "type": "SettingChangedTrigger" }]),
        json!(null),
    ] {
        assert!(manual_event(&rule(triggers)).is_err());
    }
}

#[test]
fn the_manual_rule_set_is_just_this_rule_switched_on() {
    let original = rule(json!([{ "type": "GazeTrigger" }]));
    let only = manual_rules(&original);
    assert_eq!(only.len(), 1);
    assert_eq!(only[0]["enabled"], true);
    assert_eq!(original["enabled"], false, "the stored rule is untouched");
}

#[tokio::test]
async fn an_admitted_run_is_handed_to_the_executor_without_waiting() {
    let flow = rule(json!([{ "type": "GazeTrigger", "kind": "look_away" }]));
    let stub = Stub::replying(Ok(admitted()));
    let run = run_rule_now(&stub, &flow, view_for(&flow), json!(["Cmd"])).await;
    assert_eq!(
        run,
        Ok(ManualRun {
            rule_name: "Flow one".into(),
            action_count: 2
        })
    );

    let sent = stub.ingested.lock().unwrap();
    assert_eq!(
        sent[0]["event"],
        json!({ "type": "Gaze", "kind": "look_away" })
    );
    assert_eq!(sent[0]["rules"].as_array().unwrap().len(), 1);
    assert_eq!(sent[0]["rules"][0]["enabled"], true);
    assert_eq!(sent[0]["world"], json!({ "nowMs": 1 }));
    assert_eq!(sent[0]["catalog"], json!(["Cmd"]));
    assert_eq!(stub.started.lock().unwrap().len(), 1);
    assert_eq!(*stub.published.lock().unwrap(), 1);
}

#[tokio::test]
async fn a_run_the_engine_does_not_admit_reports_why_and_runs_nothing() {
    let flow = rule(json!([{ "type": "GazeTrigger" }]));
    let reply = json!({
        "dispatches": [],
        "log": [{ "ruleId": "r1", "level": "info", "reason": "debounced", "message": "rule 'Flow one' not admitted (debounced)" }],
    });
    let stub = Stub::replying(Ok(reply));
    let error = run_rule_now(&stub, &flow, view_for(&flow), json!([]))
        .await
        .unwrap_err();
    assert!(error.contains("not admitted (debounced)"), "{error}");
    assert!(stub.started.lock().unwrap().is_empty());
}

#[tokio::test]
async fn unmet_conditions_are_reported_not_acknowledged() {
    let flow = rule(json!([{ "type": "GazeTrigger" }]));
    let stub = Stub::replying(Ok(json!({ "dispatches": [], "log": [] })));
    let error = run_rule_now(&stub, &flow, view_for(&flow), json!([]))
        .await
        .unwrap_err();
    assert!(error.contains("did not admit 'Flow one'"), "{error}");
    assert!(stub.started.lock().unwrap().is_empty());
}

#[tokio::test]
async fn a_dispatch_for_another_rule_is_never_started() {
    let flow = rule(json!([{ "type": "GazeTrigger" }]));
    let reply =
        json!({ "dispatches": [{ "ruleId": "other", "ruleName": "x", "actions": [] }], "log": [] });
    let stub = Stub::replying(Ok(reply));
    assert!(run_rule_now(&stub, &flow, view_for(&flow), json!([]))
        .await
        .is_err());
    assert!(stub.started.lock().unwrap().is_empty());
}

#[tokio::test]
async fn an_unreachable_engine_is_an_error() {
    let flow = rule(json!([{ "type": "GazeTrigger" }]));
    let stub = Stub::replying(Err("pipe closed".into()));
    let error = run_rule_now(&stub, &flow, view_for(&flow), json!([]))
        .await
        .unwrap_err();
    assert!(
        error.contains("could not run this flow") && error.contains("pipe closed"),
        "{error}"
    );
    assert!(stub.started.lock().unwrap().is_empty());
}

#[tokio::test]
async fn a_flow_held_back_for_an_unreadable_input_never_reaches_the_engine() {
    let flow = rule(json!([{ "type": "GazeTrigger" }]));
    let mut view = view_for(&flow);
    view.rules[0]["enabled"] = Value::Bool(false);
    let stub = Stub::replying(Ok(admitted()));
    let error = run_rule_now(&stub, &flow, view, json!([]))
        .await
        .unwrap_err();
    assert!(error.contains("could not be read"), "{error}");
    assert!(stub.ingested.lock().unwrap().is_empty());
}

#[tokio::test]
async fn a_flow_without_a_runnable_trigger_never_reaches_the_engine() {
    let flow = rule(json!([{ "type": "HotkeyTrigger" }]));
    let stub = Stub::replying(Ok(admitted()));
    assert!(run_rule_now(&stub, &flow, view_for(&flow), json!([]))
        .await
        .is_err());
    assert!(stub.ingested.lock().unwrap().is_empty());
}

#[test]
fn run_now_cannot_start_a_flow_an_administrator_paused() {
    let paused = json!({ "id": "r1", "enabled": false, "locked": true });
    let policy_paused = json!({ "id": "r1", "enabled": false });
    let managed_running = json!({ "id": "r1", "enabled": true, "locked": true });
    let local_paused = json!({ "id": "r1", "enabled": false });
    assert!(manual_run_permitted(&paused, false).is_err());
    assert!(manual_run_permitted(&policy_paused, true).is_err());
    assert!(manual_run_permitted(&managed_running, false).is_ok());
    assert!(manual_run_permitted(&managed_running, true).is_ok());
    assert!(
        manual_run_permitted(&local_paused, false).is_ok(),
        "a person may try their own paused flow"
    );
}
