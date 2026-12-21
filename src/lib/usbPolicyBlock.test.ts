import { describe, expect, test } from "bun:test";
import { adminRefuses, describeUsbPolicyBlock, turnOffNote, type UsbPolicyBlockInput } from "./usbPolicyBlock";

const off: UsbPolicyBlockInput = {
  status: { policyBlock: false, allowListInUse: false, windows: { ok: true, active: false } },
  readError: null,
  saved: false,
  hasPaid: true,
  proInstalled: true,
  armed: true,
  adminRefusesOn: false,
  adminRefusesOff: false,
};
const on: UsbPolicyBlockInput = {
  ...off,
  status: { policyBlock: true, windows: { ok: true, active: true } },
  saved: true,
};

describe("USB policy block switch", () => {
  test("is off by default and can be turned on only when nothing refuses it", () => {
    const view = describeUsbPolicyBlock(off);
    expect(view.on).toBe(false);
    expect(view.cannotTurnOn).toBeNull();
    expect(view.offerLift).toBe(false);
  });

  test("says why it cannot be turned on", () => {
    const reason = (change: Partial<UsbPolicyBlockInput>) => describeUsbPolicyBlock({ ...off, ...change }).cannotTurnOn;
    expect(reason({ hasPaid: false, status: null })).toContain("licence");
    expect(reason({ proInstalled: false, status: null })).toContain("Install");
    expect(reason({ adminRefusesOn: true })).toContain("administrator");
    expect(reason({ armed: false })).toContain("Arm USB Protection");
    expect(reason({ status: { ...off.status!, allowListInUse: true } })).toContain("allow-list");
    expect(reason({ status: null, readError: "unknown feature" })).toBe("unknown feature");
  });

  test("a disarmed or lapsed PC can still turn the block off", () => {
    expect(describeUsbPolicyBlock({ ...on, armed: false }).cannotTurnOff).toBeNull();
    const lapsed = describeUsbPolicyBlock({ ...on, hasPaid: false, status: null, adminRefusesOff: true });
    expect(lapsed.on).toBe(true);
    expect(lapsed.cannotTurnOff).toBeNull();
  });

  test("an administrator lock holds the switch while the licence does", () => {
    expect(describeUsbPolicyBlock({ ...on, adminRefusesOff: true }).cannotTurnOff).toContain("administrator");
  });

  test("a lock refuses only a change away from the value it keeps", () => {
    const paths = ["privacy.usbSecurity"];
    // Locked while off: cannot be turned on, can still be lifted.
    expect(adminRefuses(true, null, paths, false)).toBe(true);
    expect(adminRefuses(false, null, paths, false)).toBe(false);
    // Locked while on: cannot be turned off.
    expect(adminRefuses(false, null, paths, true)).toBe(true);
    // Forced on lets it be turned on; forced off lets it be lifted.
    expect(adminRefuses(true, { locked: true, value: true }, [], false)).toBe(false);
    expect(adminRefuses(false, { locked: true, value: false }, [], true)).toBe(false);
    expect(adminRefuses(false, { locked: true, value: true }, [], false)).toBe(true);
    expect(adminRefuses(false, { confirmed: false }, [], false)).toBe(true);
    expect(adminRefuses(true, { locked: false, confirmed: true }, ["privacy.usb", "app.persona"], false)).toBe(false);
    expect(adminRefuses(true, null, ["ideal.privacy"], false)).toBe(true);
  });

  test("offers to lift a block it cannot read and has no record of", () => {
    expect(describeUsbPolicyBlock({ ...off, hasPaid: false, status: null }).offerLift).toBe(true);
    expect(describeUsbPolicyBlock({ ...off, status: null, readError: "busy" }).offerLift).toBe(true);
    // Still loading: nothing to offer yet.
    expect(describeUsbPolicyBlock({ ...off, status: null }).offerLift).toBe(false);
  });

  test("offers to retry when Windows still blocks with the setting off", () => {
    const still = (mine: boolean | null) => describeUsbPolicyBlock({
      ...off,
      status: { policyBlock: false, windows: { ok: true, active: true, detail: { set_by_wincommander: mine } } },
    }).offerLift;
    expect(still(true)).toBe(true);
    expect(still(null)).toBe(true);
    expect(still(false)).toBe(false);
  });

  test("shows what Windows reports, not what was asked for", () => {
    const state = (input: UsbPolicyBlockInput) => describeUsbPolicyBlock(input);
    expect(state(on).tone).toBe("success");
    const missing = state({ ...on, status: { policyBlock: true, windows: { ok: true, active: false } } });
    expect(missing.tone).toBe("warning");
    expect(missing.state).toContain("does not report");
    const failed = state({ ...on, status: { policyBlock: true, windows: { ok: false, error: "no" } } });
    expect(failed.state).toBe("Windows state unknown");
    const foreign = state({
      ...off,
      status: { policyBlock: false, windows: { ok: true, active: true, detail: { set_by_wincommander: false } } },
    });
    expect(foreign.state).toContain("did not set");
  });

  test("after a turn-off it never claims more than Windows reported", () => {
    expect(turnOffNote({ active: false, detail: { note: "Some of this was not set by Fleet." } }, true)).toBeNull();
    expect(turnOffNote({ active: false }, false)?.warn).toBe(false);
    expect(turnOffNote({ active: true }, true)?.text).toContain("may still be blocking");
    expect(turnOffNote(null, false)?.warn).toBe(true);
    const released = "WinCommander stopped managing this policy, but Windows may still block removable disks.";
    expect(turnOffNote({ active: true, detail: { note: released } }, true)?.text).toBe(released);
  });
});
