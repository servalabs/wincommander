// flow_manual.rs — "Run now" for one Flow, through the same engine path as a
// real trigger.
//
// Free never decides whether a rule fires. A manual run therefore builds the
// event the rule's own trigger would produce, sends it to the Pro engine with
// ONLY that rule enabled, and executes whatever the engine admits through the
// same executor as an automatic run. The engine still applies the rule's
// conditions against the live world, the debounce and re-entrancy guard, and
// the action safety classifier; if any of them refuses, nothing runs and the
// caller gets the reason instead of a success.
//
// The Pro round trip and the executor sit behind `ManualRunPorts` so tests
// drive this module with stubs and never reach a real action.

use serde_json::{json, Value};

use crate::flow_world::WorldView;

/// Side effects a manual run needs. Implemented against the live Pro engine
/// and app by the bridge, and by recording stubs in tests.
pub(crate) trait ManualRunPorts: Sync {
    fn ingest(
        &self,
        args: Value,
    ) -> impl std::future::Future<Output = Result<Value, String>> + Send;
    fn publish_log(&self, log: &[Value]);
    /// Begin executing the admitted dispatches; must return without waiting
    /// for the actions to finish.
    fn start(&self, dispatches: Vec<Value>);
}

#[derive(Debug, PartialEq)]
pub struct ManualRun {
    pub rule_name: String,
    pub action_count: usize,
}

fn text(trigger: &Value, key: &str) -> Option<String> {
    trigger.get(key).and_then(Value::as_str).map(str::to_string)
}

fn event_for_trigger(trigger: &Value) -> Option<Value> {
    let kind = trigger.get("type").and_then(Value::as_str)?;
    Some(match kind {
        "SettingChangedTrigger" => json!({
            "type": "SettingChanged",
            "path": text(trigger, "path")?,
            "from": Value::Null,
            "to": trigger.get("to").cloned().unwrap_or(Value::Null),
        }),
        "GazeTrigger" => json!({
            "type": "Gaze",
            "kind": text(trigger, "kind").unwrap_or_else(|| "look_away".into()),
        }),
        "USBTrigger" => json!({
            "type": "Usb",
            "mode": text(trigger, "mode")?,
            "deviceInstanceId": text(trigger, "deviceInstanceId"),
            "deviceName": text(trigger, "deviceName"),
        }),
        "RansomwareMonitorTrigger" => json!({ "type": "RansomwareMonitor" }),
        "PasteMonitorTrigger" => json!({
            "type": "PasteMonitor",
            "pattern": text(trigger, "pattern_contains").unwrap_or_default(),
            "severity": text(trigger, "severity").unwrap_or_default(),
        }),
        "DecoyMonitorTrigger" => json!({
            "type": "DecoyMonitor",
            "path": text(trigger, "path_contains").unwrap_or_default(),
        }),
        "WifiGuardTrigger" => {
            json!({ "type": "WifiGuard", "ssid": text(trigger, "ssid_contains") })
        }
        _ => return None,
    })
}

/// The engine event that this rule's first runnable trigger would produce.
pub fn manual_event(rule: &Value) -> Result<Value, String> {
    rule.get("triggers")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .find_map(event_for_trigger)
        .ok_or_else(|| "This flow has no trigger that can be run manually.".to_string())
}

/// The rule set for a manual run: just this rule, switched on so a paused
/// flow can still be tried.
pub fn manual_rules(rule: &Value) -> Vec<Value> {
    let mut only = rule.clone();
    if let Some(object) = only.as_object_mut() {
        object.insert("enabled".into(), Value::Bool(true));
    }
    vec![only]
}

/// On a managed device Run now must not start a flow the administrator has
/// paused: enabling it is refused elsewhere (`flow_set_enabled`), and a manual
/// run switches the rule on for that run.
pub fn manual_run_permitted(rule: &Value, policy_locked: bool) -> Result<(), String> {
    let managed = policy_locked || rule.get("locked").and_then(Value::as_bool) == Some(true);
    let paused = rule.get("enabled").and_then(Value::as_bool) != Some(true);
    if managed && paused {
        Err("This flow is paused by fleet policy and cannot be run from here.".into())
    } else {
        Ok(())
    }
}

fn rule_id(rule: &Value) -> &str {
    rule.get("id").and_then(Value::as_str).unwrap_or("")
}

fn parse_response(resp: &Value) -> (Vec<Value>, Vec<Value>) {
    let list = |key: &str| {
        resp.get(key)
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default()
    };
    (list("dispatches"), list("log"))
}

fn refusal_message(rule_name: &str, rule_id: &str, log: &[Value]) -> String {
    let reason = log
        .iter()
        .filter(|line| line.get("ruleId").and_then(Value::as_str) == Some(rule_id))
        .find_map(|line| line.get("message").and_then(Value::as_str));
    match reason {
        Some(message) => format!("Nothing was run. {message}"),
        None => format!("Nothing was run: the engine did not admit '{rule_name}' (its conditions are not met right now, or the engine has the flow switched off)."),
    }
}

/// Run one rule now. `view` was built from `manual_rules(rule)`.
pub(crate) async fn run_rule_now<P: ManualRunPorts>(
    ports: &P,
    rule: &Value,
    view: WorldView,
    catalog: Value,
) -> Result<ManualRun, String> {
    let id = rule_id(rule);
    let name = rule
        .get("name")
        .and_then(Value::as_str)
        .unwrap_or(id)
        .to_string();
    let event = manual_event(rule)?;
    let runnable = view
        .rules
        .iter()
        .any(|r| rule_id(r) == id && r.get("enabled").and_then(Value::as_bool) == Some(true));
    if !runnable {
        return Err(format!(
            "Nothing was run: '{name}' depends on machine state that could not be read right now."
        ));
    }
    let args =
        json!({ "event": event, "world": view.world, "rules": view.rules, "catalog": catalog });
    let resp = ports
        .ingest(args)
        .await
        .map_err(|e| format!("The automation engine could not run this flow: {e}"))?;
    let (dispatches, log) = parse_response(&resp);
    ports.publish_log(&log);
    let mine: Vec<Value> = dispatches
        .into_iter()
        .filter(|d| d.get("ruleId").and_then(Value::as_str) == Some(id))
        .collect();
    let Some(dispatch) = mine.first() else {
        return Err(refusal_message(&name, id, &log));
    };
    let action_count = dispatch
        .get("actions")
        .and_then(Value::as_array)
        .map_or(0, Vec::len);
    ports.start(mine);
    Ok(ManualRun {
        rule_name: name,
        action_count,
    })
}

#[cfg(test)]
mod tests;
