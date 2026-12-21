use super::*;
use serde_json::json;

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

#[test]
fn netsh_with_non_ascii_text_that_did_not_decode_is_unknown() {
    let garbled = "    Name : Wi-Fi\n    State : connected\n    SSID : Caf\u{FFFD}\n";
    assert_eq!(parse_netsh_ssid(garbled), None);
}

#[test]
fn netsh_with_adapters_on_different_networks_is_unknown_but_the_same_network_is_not() {
    let two = |a: &str, b: &str| {
        format!("Name : Wi-Fi\nState : connected\nSSID : {a}\nName : Wi-Fi 2\nState : connected\nSSID : {b}\n")
    };
    assert_eq!(parse_netsh_ssid(&two("Office", "Cafe")), None);
    assert_eq!(
        parse_netsh_ssid(&two("Office", "Office")),
        Some(Some("Office".into()))
    );
}

#[test]
fn an_empty_pnp_result_means_no_devices_not_unknown() {
    assert_eq!(usb_present_from_pnp(&json!([])), Some(vec![]));
}

#[test]
fn a_cached_reading_is_shared_only_while_fresh_and_only_for_inputs_it_holds() {
    let usb = WorldNeeds {
        usb: true,
        ..WorldNeeds::default()
    };
    let both = WorldNeeds {
        usb: true,
        ssid: true,
        battery: false,
    };
    let soon = Duration::from_millis(200);
    assert!(cache_covers(soon, both, usb));
    assert!(cache_covers(soon, usb, usb));
    assert!(
        !cache_covers(soon, usb, both),
        "an input that was never read"
    );
    assert!(!cache_covers(Duration::from_secs(2), both, usb), "stale");
}
