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
        world_needs(&rules),
        WorldNeeds {
            battery: false,
            ssid: false,
            usb: true
        }
    );
}

#[test]
fn network_any_mode_needs_no_probe_but_named_modes_do() {
    assert!(!world_needs(&[network_rule("any")]).ssid);
    assert!(world_needs(&[network_rule("connected-to")]).ssid);
    assert!(world_needs(&[network_rule("not-connected-to")]).ssid);
}

#[test]
fn malformed_rules_need_nothing() {
    let rules = [
        Value::Null,
        json!({ "enabled": true }),
        json!({ "enabled": true, "conditions": 3 }),
    ];
    assert_eq!(world_needs(&rules), WorldNeeds::default());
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
fn battery_status_maps_levels_and_missing_batteries() {
    assert_eq!(battery_percent_from_status(1, 80), Some(80));
    assert_eq!(battery_percent_from_status(9, 100), Some(100)); // high + charging
    assert_eq!(
        battery_percent_from_status(128, 100),
        None,
        "no system battery"
    );
    assert_eq!(battery_percent_from_status(255, 0), None, "unknown status");
    assert_eq!(battery_percent_from_status(1, 255), None, "unknown level");
}

const NETSH_JOINED: &str = "\
There is 1 interface on the system:

    Name                   : Wi-Fi
    Description            : Adapter
    State                  : connected
    SSID                   : Office : Guest
    BSSID                  : aa:bb:cc:dd:ee:ff
";

const NETSH_IDLE: &str = "\
There is 1 interface on the system:

    Name                   : Wi-Fi
    Description            : Adapter
    State                  : disconnected
";

#[test]
fn netsh_reports_the_joined_network_without_confusing_bssid() {
    assert_eq!(
        parse_netsh_ssid(NETSH_JOINED),
        Some(Some("Office : Guest".into()))
    );
}

#[test]
fn netsh_with_an_idle_adapter_is_known_to_be_disconnected() {
    assert_eq!(parse_netsh_ssid(NETSH_IDLE), Some(None));
}

#[test]
fn netsh_output_that_is_not_an_interface_table_is_unknown() {
    for text in [
        "",
        "There is no wireless interface on the system.",
        "Network shell commands need location permission to access WLAN information.",
    ] {
        assert_eq!(parse_netsh_ssid(text), None, "{text}");
    }
}

#[test]
fn usb_devices_parse_from_a_list_or_a_single_object() {
    let one = json!({ "InstanceId": "USB\\A", "FriendlyName": "Key" });
    let many = json!([one.clone(), { "InstanceId": "USB\\B", "FriendlyName": "" }]);
    let single = usb_present_from_pnp(&one).unwrap();
    assert_eq!(single[0].name.as_deref(), Some("Key"));
    let list = usb_present_from_pnp(&many).unwrap();
    assert_eq!(list.len(), 2);
    assert_eq!(list[1].name, None, "an empty friendly name is not a name");
    assert_eq!(usb_present_from_pnp(&Value::Null), None);
}
