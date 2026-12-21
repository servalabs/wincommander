import { describe, expect, test } from "bun:test";
import { describeUsbPolicyBlock, type UsbPolicyBlockInput } from "./usbPolicyBlock";

const off: UsbPolicyBlockInput = {
  status: { policyBlock: false, allowListInUse: false, windows: { ok: true, active: false } },
  readError: null,
  saved: false,
  hasPaid: true,
  proInstalled: true,
  armed: true,
  adminLocked: false,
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
    expect(reason({ adminLocked: true })).toContain("administrator");
    expect(reason({ armed: false })).toContain("Arm USB Protection");
    expect(reason({ status: { ...off.status!, allowListInUse: true } })).toContain("allow-list");
    expect(reason({ status: null, readError: "unknown feature" })).toBe("unknown feature");
  });

  test("a disarmed or lapsed PC can still turn the block off", () => {
    expect(describeUsbPolicyBlock({ ...on, armed: false }).cannotTurnOff).toBeNull();
    const lapsed = describeUsbPolicyBlock({ ...on, hasPaid: false, status: null, adminLocked: true });
    expect(lapsed.on).toBe(true);
    expect(lapsed.cannotTurnOff).toBeNull();
  });

  test("an administrator lock holds the switch while the licence does", () => {
    expect(describeUsbPolicyBlock({ ...on, adminLocked: true }).cannotTurnOff).toContain("administrator");
  });

  test("offers to lift a block it cannot read and has no record of", () => {
    expect(describeUsbPolicyBlock({ ...off, hasPaid: false, status: null }).offerLift).toBe(true);
    expect(describeUsbPolicyBlock({ ...off, status: null, readError: "busy" }).offerLift).toBe(true);
    // Still loading: nothing to offer yet.
    expect(describeUsbPolicyBlock({ ...off, status: null }).offerLift).toBe(false);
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
});
