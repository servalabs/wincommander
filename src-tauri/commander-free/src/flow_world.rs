// flow_world.rs — the machine state a Flow condition reads (battery, Wi-Fi
// network, attached USB devices), gathered for the Pro engine's world snapshot.
//
// The reducer in the Pro engine is pure: it never reads the machine, it only
// evaluates the snapshot Free hands it. Two properties matter here:
//
//   * Probing is on demand. A probe runs only when an enabled rule actually
//     has a condition that reads that input, so ordinary events never spawn a
//     process or wait on the OS.
//   * Unknown must not look like "nothing there". The engine treats an absent
//     Wi-Fi network as "not connected" and an empty USB list as "no devices",
//     so a failed probe would make "not connected" / "absent" conditions pass.
//     `rules_for_world` therefore removes (for that evaluation only) every
//     rule whose condition depends on an input that could not be read.
//
// Everything here except `snapshot_for` is pure and unit-tested with injected
// readings; the OS-facing probes live in `flow_probe`.

use serde_json::{json, Map, Value};

/// Which inputs the enabled rules need. `ssid`/`usb` are set only by
/// conditions that actually inspect them.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct WorldNeeds {
    pub battery: bool,
    pub ssid: bool,
    pub usb: bool,
}

/// One probe result. `Known` can carry "nothing" (`Known(None)` = no battery,
/// no Wi-Fi association); `Unavailable` means the OS could not be read.
#[derive(Debug, Clone, PartialEq)]
pub enum Reading<T> {
    NotNeeded,
    Unavailable,
    Known(T),
}

/// A USB device currently present, in the engine's `UsbRef` wire shape.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UsbPresent {
    pub instance_id: Option<String>,
    pub name: Option<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct WorldInputs {
    pub battery_percent: Reading<Option<u32>>,
    pub ssid: Reading<Option<String>>,
    pub usb: Reading<Vec<UsbPresent>>,
}

impl Default for WorldInputs {
    fn default() -> Self {
        Self {
            battery_percent: Reading::NotNeeded,
            ssid: Reading::NotNeeded,
            usb: Reading::NotNeeded,
        }
    }
}

fn rule_is_enabled(rule: &Value) -> bool {
    rule.get("enabled").and_then(Value::as_bool) == Some(true)
}

fn conditions(rule: &Value) -> impl Iterator<Item = &Value> {
    rule.get("conditions")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
}

fn condition_needs(condition: &Value) -> WorldNeeds {
    let kind = condition.get("type").and_then(Value::as_str);
    let mode = condition.get("mode").and_then(Value::as_str);
    WorldNeeds {
        battery: kind == Some("BatteryCondition"),
        // "any" is always true, so it never looks at the network.
        ssid: kind == Some("NetworkCondition") && mode != Some("any"),
        usb: kind == Some("USBPresenceCondition"),
    }
}

fn rule_needs(rule: &Value) -> WorldNeeds {
    conditions(rule).fold(WorldNeeds::default(), |acc, c| {
        let n = condition_needs(c);
        WorldNeeds {
            battery: acc.battery || n.battery,
            ssid: acc.ssid || n.ssid,
            usb: acc.usb || n.usb,
        }
    })
}

/// The trigger type that an engine event of `event_type` can match.
fn trigger_type_for_event(event_type: &str) -> Option<&'static str> {
    Some(match event_type {
        "SettingChanged" => "SettingChangedTrigger",
        "Gaze" => "GazeTrigger",
        "Usb" => "USBTrigger",
        "RansomwareMonitor" => "RansomwareMonitorTrigger",
        "PasteMonitor" => "PasteMonitorTrigger",
        "DecoyMonitor" => "DecoyMonitorTrigger",
        "WifiGuard" => "WifiGuardTrigger",
        _ => return None,
    })
}

fn listens_to(rule: &Value, trigger_type: &str) -> bool {
    rule.get("triggers")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .any(|t| t.get("type").and_then(Value::as_str) == Some(trigger_type))
}

/// Inputs the enabled rules need, so only those get probed. With an
/// `event_type`, only rules that have a trigger this event can match count: the
/// others cannot fire for it, so reading the machine for them would only delay
/// the event. An unknown event type keeps every rule (the safe direction).
pub fn world_needs(rules: &[Value], event_type: Option<&str>) -> WorldNeeds {
    let trigger = event_type.and_then(trigger_type_for_event);
    rules
        .iter()
        .filter(|r| rule_is_enabled(r))
        .filter(|r| trigger.is_none_or(|t| listens_to(r, t)))
        .fold(WorldNeeds::default(), |acc, rule| {
            let n = rule_needs(rule);
            WorldNeeds {
                battery: acc.battery || n.battery,
                ssid: acc.ssid || n.ssid,
                usb: acc.usb || n.usb,
            }
        })
}

/// Build the `WorldSnapshot` JSON. Unknown or not-needed inputs are omitted,
/// which is the engine's own "unknown" representation (a battery condition
/// then fails closed; the other two are handled by `rules_for_world`).
pub fn build_world(settings: Value, now_ms: i64, local_hour: u32, inputs: &WorldInputs) -> Value {
    let mut world = Map::new();
    world.insert("settings".into(), settings);
    world.insert("nowMs".into(), json!(now_ms));
    world.insert("localHour".into(), json!(local_hour));
    if let Reading::Known(Some(percent)) = inputs.battery_percent {
        world.insert("batteryPercent".into(), json!(percent));
    }
    if let Reading::Known(Some(ssid)) = &inputs.ssid {
        world.insert("currentSsid".into(), json!(ssid));
    }
    if let Reading::Known(devices) = &inputs.usb {
        let present: Vec<Value> = devices
            .iter()
            .map(|d| json!({ "deviceInstanceId": d.instance_id, "deviceName": d.name }))
            .collect();
        world.insert("usbPresent".into(), Value::Array(present));
    }
    Value::Object(world)
}

/// Remove, for this evaluation only, every enabled rule that reads an input
/// which could not be read. Returns the rules to send and the names of those
/// held back so the caller can log why.
pub fn rules_for_world(rules: Vec<Value>, inputs: &WorldInputs) -> (Vec<Value>, Vec<String>) {
    let mut held_back = Vec::new();
    let kept = rules
        .into_iter()
        .map(|mut rule| {
            let needs = rule_needs(&rule);
            let blind = (needs.battery && inputs.battery_percent == Reading::Unavailable)
                || (needs.ssid && inputs.ssid == Reading::Unavailable)
                || (needs.usb && inputs.usb == Reading::Unavailable);
            if blind && rule_is_enabled(&rule) {
                let name = rule
                    .get("name")
                    .and_then(Value::as_str)
                    .unwrap_or("(unnamed)");
                held_back.push(name.to_string());
                if let Some(object) = rule.as_object_mut() {
                    object.insert("enabled".into(), Value::Bool(false));
                }
            }
            rule
        })
        .collect();
    (kept, held_back)
}

/// The world snapshot plus the rule set to evaluate against it.
pub struct WorldView {
    pub world: Value,
    pub rules: Vec<Value>,
}

/// Probe what `rules` need, then build the snapshot and the rule set that is
/// safe to evaluate against it. `fresh` forces a new reading (see `flow_probe`).
pub async fn snapshot_for(rules: Vec<Value>, fresh: bool, event_type: Option<&str>) -> WorldView {
    use chrono::Timelike;

    let inputs = crate::flow_probe::read_world_inputs(world_needs(&rules, event_type), fresh).await;
    let (rules, held_back) = rules_for_world(rules, &inputs);
    if !held_back.is_empty() {
        crate::log_message_src(
            "warn",
            "core",
            &format!(
                "[flows] not evaluated because a machine state they read could not be checked: {}",
                held_back.join(", ")
            ),
        );
    }
    let settings = crate::settings::read_settings()
        .ok()
        .and_then(|s| serde_json::to_value(&s).ok())
        .unwrap_or_else(|| json!({}));
    let now = chrono::Local::now();
    let world = build_world(settings, now.timestamp_millis(), now.hour(), &inputs);
    WorldView { world, rules }
}

#[cfg(test)]
mod tests;
