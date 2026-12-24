import { describe, expect, test } from "bun:test";
import { keepUnchanged, patchWouldChange, unchangedOr } from "./stableState";

describe("keepUnchanged", () => {
  test("an identical poll result keeps the previous object", () => {
    const previous = { defender: { realtimeEnabled: true }, disks: [{ letter: "C:", free: 10 }] };
    const fresh = { defender: { realtimeEnabled: true }, disks: [{ letter: "C:", free: 10 }] };
    expect(keepUnchanged(previous, fresh)).toBe(previous);
    expect(unchangedOr(fresh)(previous)).toBe(previous);
  });

  test("a changed leaf replaces only its own branch", () => {
    const previous = { defender: { realtimeEnabled: true }, disks: [{ letter: "C:", free: 10 }] };
    const fresh = { defender: { realtimeEnabled: false }, disks: [{ letter: "C:", free: 10 }] };
    const next = keepUnchanged(previous, fresh);
    expect(next).toEqual(fresh);
    expect(next === previous).toBe(false);
    expect(next.disks).toBe(previous.disks);
  });

  test("the first value replaces an empty state", () => {
    const fresh = { running: true };
    expect(keepUnchanged<{ running: boolean } | null>(null, fresh)).toBe(fresh);
  });
});

describe("patchWouldChange", () => {
  const base = {
    current: {
      tweaks: { security: { defenderDisabled: false, windowsUpdateDisabled: true, other: 1 } },
      network: { hosts: { enabledBlocklists: ["ads", "malware"] } },
    },
  };

  test("a probe that matches the stored values is not written", () => {
    expect(patchWouldChange(base, { current: { tweaks: { security: { defenderDisabled: false } } } })).toBe(false);
    expect(patchWouldChange(base, { current: { network: { hosts: { enabledBlocklists: ["ads", "malware"] } } } })).toBe(false);
    expect(patchWouldChange(base, { current: { tweaks: { security: {} } } })).toBe(false);
  });

  test("a changed scalar or list is written", () => {
    expect(patchWouldChange(base, { current: { tweaks: { security: { defenderDisabled: true } } } })).toBe(true);
    expect(patchWouldChange(base, { current: { network: { hosts: { enabledBlocklists: ["ads"] } } } })).toBe(true);
    expect(patchWouldChange(base, { current: { network: { hosts: { enabledBlocklists: ["malware", "ads"] } } } })).toBe(true);
  });

  test("a value the store does not hold yet is written", () => {
    expect(patchWouldChange(base, { current: { network: { dns: { provider: null } } } })).toBe(true);
    expect(patchWouldChange(null, { current: {} })).toBe(true);
    expect(patchWouldChange(base, { current: { tweaks: { security: { defenderDisabled: null } } } })).toBe(true);
  });
});
