// conditions.ts — pure helpers for the Wi-Fi network and USB presence
// conditions of a flow rule. Field names match flow-core's `Condition` schema;
// empty text is stored as null so the engine reads it as "no filter".

import type { Condition, NetworkMode, Rule, UsbPresenceMode } from "./rules";

export type NetworkCondition = Extract<Condition, { type: "NetworkCondition" }>;
export type UsbPresenceCondition = Extract<Condition, { type: "USBPresenceCondition" }>;

export const NETWORK_MODE_LABELS: Record<NetworkMode, string> = {
  "connected-to": "Connected to Wi-Fi",
  "not-connected-to": "Not connected to Wi-Fi",
  any: "Any network (always passes)",
};

export const USB_PRESENCE_MODE_LABELS: Record<UsbPresenceMode, string> = {
  present: "A matching USB device is plugged in",
  absent: "No matching USB device is plugged in",
};

export function defaultNetworkCondition(): NetworkCondition {
  return { type: "NetworkCondition", mode: "connected-to", ssidName: null };
}

export function defaultUsbPresenceCondition(): UsbPresenceCondition {
  return { type: "USBPresenceCondition", mode: "present", deviceInstanceId: null, deviceName: null };
}

// Kept verbatim (names may contain spaces, and the field is edited keystroke by
// keystroke); only blank text means "no filter".
function textOrNull(text: string): string | null {
  return text.trim() === "" ? null : text;
}

export function withNetworkMode(condition: NetworkCondition, mode: NetworkMode): NetworkCondition {
  return { ...condition, mode, ssidName: mode === "any" ? null : condition.ssidName ?? null };
}

export function withSsidName(condition: NetworkCondition, text: string): NetworkCondition {
  return { ...condition, ssidName: textOrNull(text) };
}

export function withUsbPresenceMode(condition: UsbPresenceCondition, mode: UsbPresenceMode): UsbPresenceCondition {
  return { ...condition, mode };
}

export function withUsbDeviceField(
  condition: UsbPresenceCondition,
  field: "deviceInstanceId" | "deviceName",
  text: string,
): UsbPresenceCondition {
  return { ...condition, [field]: textOrNull(text) };
}

const trimmedOrNull = (text?: string | null): string | null => textOrNull(text ?? "")?.trim() ?? null;

/**
 * Names are kept verbatim while they are typed (see `textOrNull`), but the
 * engine compares them to the machine's own text exactly, so surrounding
 * spaces are removed once, when the flow is saved.
 */
export function trimPresenceFields(rule: Rule): Rule {
  return {
    ...rule,
    conditions: rule.conditions.map((condition): Condition => {
      if (condition.type === "NetworkCondition") return { ...condition, ssidName: trimmedOrNull(condition.ssidName) };
      if (condition.type === "USBPresenceCondition") {
        return {
          ...condition,
          deviceName: trimmedOrNull(condition.deviceName),
          deviceInstanceId: trimmedOrNull(condition.deviceInstanceId),
        };
      }
      return condition;
    }),
  };
}
