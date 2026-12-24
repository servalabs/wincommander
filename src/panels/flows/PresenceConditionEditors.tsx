// Editors for the two "machine state" conditions of a flow: which Wi-Fi network
// the PC is on, and whether a USB device is plugged in. Both read live state
// when the flow runs; the engine skips a flow whose state cannot be read.

import { Input } from "@/components/ui/input";
import { Sel } from "./Sel";
import {
  NETWORK_MODE_LABELS,
  USB_PRESENCE_MODE_LABELS,
  withNetworkMode,
  withSsidName,
  withUsbDeviceField,
  withUsbPresenceMode,
  type NetworkCondition,
  type UsbPresenceCondition,
} from "./conditions";
import type { NetworkMode, UsbPresenceMode } from "./rules";

const NETWORK_MODES = Object.keys(NETWORK_MODE_LABELS) as NetworkMode[];
const USB_MODES = Object.keys(USB_PRESENCE_MODE_LABELS) as UsbPresenceMode[];

export function NetworkConditionFields({
  condition,
  disabled,
  onChange,
}: {
  condition: NetworkCondition;
  disabled: boolean;
  onChange: (c: NetworkCondition) => void;
}) {
  return (
    <>
      <Sel
        ariaLabel="Network condition"
        disabled={disabled}
        value={condition.mode}
        onChange={(mode) => onChange(withNetworkMode(condition, mode))}
        options={NETWORK_MODES.map((mode) => ({ value: mode, label: NETWORK_MODE_LABELS[mode] }))}
      />
      {condition.mode !== "any" && (
        <Input
          aria-label="Wi-Fi network name"
          placeholder="Network name (blank = any Wi-Fi)"
          disabled={disabled}
          value={condition.ssidName ?? ""}
          onChange={(e) => onChange(withSsidName(condition, e.target.value))}
        />
      )}
    </>
  );
}

export function UsbPresenceConditionFields({
  condition,
  disabled,
  onChange,
}: {
  condition: UsbPresenceCondition;
  disabled: boolean;
  onChange: (c: UsbPresenceCondition) => void;
}) {
  return (
    <>
      <Sel
        ariaLabel="USB presence"
        disabled={disabled}
        value={condition.mode}
        onChange={(mode) => onChange(withUsbPresenceMode(condition, mode))}
        options={USB_MODES.map((mode) => ({ value: mode, label: USB_PRESENCE_MODE_LABELS[mode] }))}
      />
      <Input
        aria-label="USB device name contains"
        placeholder="Device name contains (blank = any device)"
        disabled={disabled}
        value={condition.deviceName ?? ""}
        onChange={(e) => onChange(withUsbDeviceField(condition, "deviceName", e.target.value))}
      />
      <Input
        aria-label="USB device instance ID"
        placeholder="Exact instance ID (optional)"
        disabled={disabled}
        value={condition.deviceInstanceId ?? ""}
        onChange={(e) => onChange(withUsbDeviceField(condition, "deviceInstanceId", e.target.value))}
      />
    </>
  );
}
