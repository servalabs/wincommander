use super::*;

fn rule(name: &str, enabled: bool, conditions: Value) -> Value {
    json!({ "id": name, "name": name, "enabled": enabled, "conditions": conditions })
}

fn battery_rule(enabled: bool) -> Value {
    rule(
        "battery",
        enabled,
        json!([{ "type": "BatteryCondition", "operator": "<", "percentage": 20 }]),
    )
}

fn usb_rule() -> Value {
    rule(
        "usb",
        true,
        json!([{ "type": "USBPresenceCondition", "deviceName": "Key", "mode": "absent" }]),
    )
}

fn network_rule(mode: &str) -> Value {
    rule(
        "net",
        true,
        json!([{ "type": "NetworkCondition", "mode": mode, "ssidName": "Office" }]),
    )
}

#[test]
fn needs_follow_enabled_rule_conditions_only() {
    let rules = [
        battery_rule(false),
        usb_rule(),
        rule("time", true, json!([{ "type": "TimeCondition" }])),
    ];
    assert_eq!(
        world_needs(&rules, None),
        WorldNeeds {
            battery: false,
            ssid: false,
            usb: true
        }
    );
}

#[test]
fn network_any_mode_needs_no_probe_but_named_modes_do() {
    assert!(!world_needs(&[network_rule("any")], None).ssid);
    assert!(world_needs(&[network_rule("connected-to")], None).ssid);
    assert!(world_needs(&[network_rule("not-connected-to")], None).ssid);
}

#[test]
fn malformed_rules_need_nothing() {
    let rules = [
        Value::Null,
        json!({ "enabled": true }),
        json!({ "enabled": true, "conditions": 3 }),
    ];
    assert_eq!(world_needs(&rules, None), WorldNeeds::default());
}

#[test]
fn world_uses_the_engine_wire_names() {
    let inputs = WorldInputs {
        battery_percent: Reading::Known(Some(17)),
        ssid: Reading::Known(Some("Office".into())),
        usb: Reading::Known(vec![UsbPresent {
            instance_id: Some("USB\\VID_1".into()),
            name: Some("Key".into()),
        }]),
    };
    let world = build_world(json!({ "a": 1 }), 1_000, 9, &inputs);
    assert_eq!(
        world,
        json!({
            "settings": { "a": 1 },
            "nowMs": 1_000,
            "localHour": 9,
            "batteryPercent": 17,
            "currentSsid": "Office",
            "usbPresent": [{ "deviceInstanceId": "USB\\VID_1", "deviceName": "Key" }],
        })
    );
}

#[test]
fn unknown_and_unneeded_inputs_are_left_out_of_the_world() {
    let inputs = WorldInputs {
        battery_percent: Reading::Known(None),
        ssid: Reading::Known(None),
        usb: Reading::Unavailable,
    };
    let world = build_world(json!({}), 5, 0, &inputs);
    let keys: Vec<&str> = world
        .as_object()
        .unwrap()
        .keys()
        .map(String::as_str)
        .collect();
    assert!(!keys.contains(&"batteryPercent"));
    assert!(!keys.contains(&"currentSsid"));
    assert!(!keys.contains(&"usbPresent"));
}

#[test]
fn an_empty_usb_list_is_reported_as_present_but_empty() {
    let inputs = WorldInputs {
        usb: Reading::Known(vec![]),
        ..WorldInputs::default()
    };
    assert_eq!(
        build_world(json!({}), 0, 0, &inputs)["usbPresent"],
        json!([])
    );
}

#[test]
fn rules_blind_to_an_unreadable_input_are_held_back() {
    let inputs = WorldInputs {
        ssid: Reading::Unavailable,
        usb: Reading::Unavailable,
        battery_percent: Reading::Known(Some(50)),
    };
    let rules = vec![
        usb_rule(),
        network_rule("not-connected-to"),
        battery_rule(true),
    ];
    let (kept, held) = rules_for_world(rules, &inputs);
    assert_eq!(held, ["usb", "net"]);
    assert_eq!(kept[0]["enabled"], false);
    assert_eq!(kept[1]["enabled"], false);
    assert_eq!(kept[2]["enabled"], true, "a readable input keeps its rule");
}

#[test]
fn held_back_rules_leave_disabled_rules_and_any_mode_alone() {
    let inputs = WorldInputs {
        ssid: Reading::Unavailable,
        ..WorldInputs::default()
    };
    let disabled = rule(
        "off",
        false,
        json!([{ "type": "NetworkCondition", "mode": "connected-to" }]),
    );
    let (kept, held) = rules_for_world(vec![disabled, network_rule("any")], &inputs);
    assert!(held.is_empty());
    assert_eq!(kept[1]["enabled"], true);
}

#[test]
fn needs_are_scoped_to_rules_that_can_match_the_event() {
    let mut gaze_usb = usb_rule();
    gaze_usb["triggers"] = json!([{ "type": "GazeTrigger" }]);
    let mut usb_usb = usb_rule();
    usb_usb["triggers"] = json!([{ "type": "USBTrigger", "mode": "insert" }]);
    let rules = [gaze_usb, usb_usb];
    assert!(world_needs(&rules, Some("Gaze")).usb);
    assert!(world_needs(&rules[1..], Some("Gaze")) == WorldNeeds::default());
    assert!(world_needs(&rules[1..], Some("Usb")).usb);
    assert!(
        world_needs(&rules[1..], Some("SomethingNew")).usb,
        "unknown events keep every rule"
    );
    assert!(world_needs(&rules[1..], None).usb);
}

#[test]
fn an_unreadable_battery_holds_back_the_rule_that_reads_it() {
    let inputs = WorldInputs {
        battery_percent: Reading::Unavailable,
        ..WorldInputs::default()
    };
    let (kept, held) = rules_for_world(vec![battery_rule(true)], &inputs);
    assert_eq!(held, ["battery"]);
    assert_eq!(kept[0]["enabled"], false);
}
