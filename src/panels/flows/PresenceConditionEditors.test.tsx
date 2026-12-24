import { describe, expect, test } from "bun:test";
import { renderToStaticMarkup } from "react-dom/server";
import { defaultNetworkCondition, defaultUsbPresenceCondition } from "./conditions";
import { NetworkConditionFields, UsbPresenceConditionFields } from "./PresenceConditionEditors";

const noop = () => {};

describe("flow presence condition editors", () => {
  test("the Wi-Fi editor shows the stored network name and a name field for named modes", () => {
    const markup = renderToStaticMarkup(
      <NetworkConditionFields condition={{ ...defaultNetworkCondition(), ssidName: "Office" }} disabled={false} onChange={noop} />,
    );
    expect(markup).toContain('aria-label="Network condition"');
    expect(markup).toContain('aria-label="Wi-Fi network name"');
    expect(markup).toContain('value="Office"');
  });

  test("the Wi-Fi editor hides the name field when the mode is 'any network'", () => {
    const markup = renderToStaticMarkup(
      <NetworkConditionFields condition={{ type: "NetworkCondition", mode: "any", ssidName: null }} disabled={false} onChange={noop} />,
    );
    expect(markup).toContain('aria-label="Network condition"');
    expect(markup).not.toContain("Wi-Fi network name");
  });

  test("the USB editor shows both filters with their stored values", () => {
    const markup = renderToStaticMarkup(
      <UsbPresenceConditionFields
        condition={{ ...defaultUsbPresenceCondition(), mode: "absent", deviceName: "SanDisk", deviceInstanceId: "USB\\VID_1" }}
        disabled={false}
        onChange={noop}
      />,
    );
    expect(markup).toContain('aria-label="USB presence"');
    expect(markup).toContain('value="SanDisk"');
    expect(markup).toContain('value="USB\\VID_1"');
  });

  test("a managed (locked) rule renders every field disabled", () => {
    const markup = renderToStaticMarkup(
      <UsbPresenceConditionFields condition={defaultUsbPresenceCondition()} disabled onChange={noop} />,
    );
    const inputs = markup.match(/<input[^>]*>/g) ?? [];
    expect(inputs).toHaveLength(2);
    for (const input of inputs) expect(input).toMatch(/\sdisabled=""/);
  });

  test("a managed rule's Wi-Fi editor and every dropdown are disabled too", () => {
    const network = renderToStaticMarkup(
      <NetworkConditionFields condition={defaultNetworkCondition()} disabled onChange={noop} />,
    );
    const usb = renderToStaticMarkup(
      <UsbPresenceConditionFields condition={defaultUsbPresenceCondition()} disabled onChange={noop} />,
    );
    for (const markup of [network, usb]) {
      const controls = markup.match(/<(?:input|button)[^>]*>/g) ?? [];
      expect(controls.length).toBeGreaterThan(1);
      for (const control of controls) expect(control).toMatch(/\sdisabled=""/);
    }
  });
});