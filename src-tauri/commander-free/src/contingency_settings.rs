// Stored contingency settings (identity table, signal transport, USB gate).
//
// These types back `settings.app.contingency`. They are plain data shared by
// the settings file, the personal-settings secret split and the PowerShell
// contingency scripts; nothing here runs automation. Field names, defaults and
// serde attributes are part of the on-disk format and must not change.

use serde::{Deserialize, Serialize};
use std::collections::HashMap;

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct ContingencyIdentity {
    #[serde(default)]
    pub brand: String,
    #[serde(default)]
    pub color: String,
    #[serde(default)]
    pub phrase: String,
    #[serde(default)]
    pub icon: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ContingencySettings {
    #[serde(default)]
    pub identities: HashMap<String, ContingencyIdentity>,
    #[serde(default)]
    pub my_index: u32,
    #[serde(default = "default_signal_transport")]
    pub signal_transport: String,
    #[serde(default)]
    pub hmac_key: String,
    #[serde(default)]
    pub server_tailscale_ip: String,
    #[serde(default)]
    pub usb_key_device_id: Option<String>,
    #[serde(default)]
    pub usb_gate_enabled: bool,
    #[serde(default = "default_webhook_port")]
    pub webhook_port: u16,
}

fn default_signal_transport() -> String {
    "taildrop".to_string()
}

fn default_webhook_port() -> u16 {
    47821
}

impl Default for ContingencySettings {
    fn default() -> Self {
        Self {
            identities: HashMap::new(),
            my_index: 0,
            signal_transport: default_signal_transport(),
            hmac_key: String::new(),
            server_tailscale_ip: String::new(),
            usb_key_device_id: None,
            usb_gate_enabled: false,
            webhook_port: default_webhook_port(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stored_format_and_defaults_are_unchanged() {
        let defaults: ContingencySettings = serde_json::from_str("{}").expect("empty object");
        assert_eq!(defaults.signal_transport, "taildrop");
        assert_eq!(defaults.webhook_port, 47821);
        let value = serde_json::to_value(ContingencySettings::default()).expect("serialise");
        for key in [
            "identities",
            "myIndex",
            "signalTransport",
            "hmacKey",
            "serverTailscaleIp",
            "usbKeyDeviceId",
            "usbGateEnabled",
            "webhookPort",
        ] {
            assert!(value.get(key).is_some(), "missing {key}");
        }
    }
}
