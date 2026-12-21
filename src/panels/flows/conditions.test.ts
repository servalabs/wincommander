import { describe, expect, test } from "bun:test";
import { emptyRule } from "./rules";
import {
  defaultNetworkCondition,
  defaultUsbPresenceCondition,
  withNetworkMode,
  withSsidName,
  withUsbDeviceField,
  trimPresenceFields,
  withUsbPresenceMode,
} from "./conditions";

// The engine deserializes these objects as-is, so the tests pin the exact wire shape.
describe("flow network and USB presence conditions", () => {
  test("a new network condition serializes to the engine's NetworkCondition shape", () => {
    expect(JSON.parse(JSON.stringify(defaultNetworkCondition()))).toEqual({
      type: "NetworkCondition",
      mode: "connected-to",
      ssidName: null,
    });
  });

  test("a new USB condition serializes to the engine's USBPresenceCondition shape", () => {
    expect(JSON.parse(JSON.stringify(defaultUsbPresenceCondition()))).toEqual({
      type: "USBPresenceCondition",
      mode: "present",
      deviceInstanceId: null,
      deviceName: null,
    });
  });

  test("a network name keeps its spaces while it is typed and blank means no filter", () => {
    const named = withSsidName(defaultNetworkCondition(), "Home ");
    expect(named.ssidName).toBe("Home ");
    expect(withSsidName(named, "   ").ssidName).toBeNull();
    expect(withSsidName(named, "").ssidName).toBeNull();
  });

  test("choosing 'any network' drops the name so it cannot linger in the saved rule", () => {
    const named = withSsidName(defaultNetworkCondition(), "Office");
    expect(withNetworkMode(named, "any").ssidName).toBeNull();
    expect(withNetworkMode(named, "not-connected-to").ssidName).toBe("Office");
  });

  test("USB fields are edited independently and presence mode toggles", () => {
    let usb = withUsbDeviceField(defaultUsbPresenceCondition(), "deviceName", "SanDisk");
    usb = withUsbDeviceField(usb, "deviceInstanceId", "USB\\VID_0781");
    usb = withUsbPresenceMode(usb, "absent");
    expect(usb).toEqual({
      type: "USBPresenceCondition",
      mode: "absent",
      deviceName: "SanDisk",
      deviceInstanceId: "USB\\VID_0781",
    });
    expect(withUsbDeviceField(usb, "deviceName", "").deviceName).toBeNull();
    expect(withUsbDeviceField(usb, "deviceName", "").deviceInstanceId).toBe("USB\\VID_0781");
  });

  test("surrounding spaces are removed from names when the flow is saved, and only then", () => {
    const rule = {
      ...emptyRule(),
      conditions: [
        { ...defaultNetworkCondition(), ssidName: "  Home " },
        { ...defaultUsbPresenceCondition(), deviceName: " Key ", deviceInstanceId: "   " },
        { type: "TimeCondition" as const, startHour: 1, endHour: 2 },
      ],
    };
    expect(trimPresenceFields(rule).conditions).toEqual([
      { type: "NetworkCondition", mode: "connected-to", ssidName: "Home" },
      { type: "USBPresenceCondition", mode: "present", deviceName: "Key", deviceInstanceId: null },
      { type: "TimeCondition", startHour: 1, endHour: 2 },
    ]);
    expect(rule.conditions[0]).toMatchObject({ ssidName: "  Home " });
  });
});
