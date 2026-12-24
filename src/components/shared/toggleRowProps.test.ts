import { describe, expect, test } from "bun:test";
import { deriveToggleRowProps, type ToggleRowInputs } from "./toggleRowProps";
import type { ToggleDef } from "../../types/toggles";

function toggle(id: string, extra: Partial<ToggleDef> = {}): ToggleDef {
  return {
    id,
    label: id,
    description: id,
    section: "privacy",
    settingsPath: `ideal.${id}`,
    currentPath: `current.${id}`,
    enableCmd: "Enable-Test",
    disableCmd: "Disable-Test",
    tier: "free",
    needsAdmin: false,
    irreversible: false,
    reducesSecurity: false,
    proOnly: false,
    domain: "privacy",
    ...extra,
  };
}

function inputs(def: ToggleDef, extra: Partial<ToggleRowInputs> = {}): ToggleRowInputs {
  return {
    toggle: def,
    label: def.label,
    baseDescription: def.description,
    checked: false,
    pending: false,
    orgLocked: false,
    needsElevation: false,
    extraDisabled: false,
    isAdmin: true,
    ...extra,
  };
}

describe("deriveToggleRowProps", () => {
  test("returns the same riskFlags object for unchanged inputs so a memoized row can skip", () => {
    const def = toggle("a", { reducesSecurity: true });
    const first = deriveToggleRowProps(inputs(def));
    const second = deriveToggleRowProps(inputs(def));
    expect(second.riskFlags).toBe(first.riskFlags);
  });

  test("shares riskFlags across different rows with the same flags", () => {
    const a = deriveToggleRowProps(inputs(toggle("a")));
    const b = deriveToggleRowProps(inputs(toggle("b")));
    expect(b.riskFlags).toBe(a.riskFlags);
  });

  test("changing one row's checked leaves the other row's props identical", () => {
    const rowA = toggle("a");
    const rowB = toggle("b");
    const beforeA = deriveToggleRowProps(inputs(rowA));
    const beforeB = deriveToggleRowProps(inputs(rowB));
    const afterA = deriveToggleRowProps(inputs(rowA, { checked: true }));
    const afterB = deriveToggleRowProps(inputs(rowB));
    expect(afterA.checked).toBe(true);
    expect(beforeA.checked).toBe(false);
    expect(afterB).toEqual(beforeB);
    expect(afterB.riskFlags).toBe(beforeB.riskFlags);
  });

  test("keeps the original disabled, loading, risk and description rules", () => {
    const def = toggle("a", { needsAdmin: true, irreversible: true });
    const pending = deriveToggleRowProps(inputs(def, { pending: true }));
    expect(pending.loading).toBe(true);
    expect(pending.disabled).toBe(true);
    expect(pending.riskLevel).toBe("high");
    expect(deriveToggleRowProps(inputs(toggle("b"))).riskLevel).toBe("low");
    expect(deriveToggleRowProps(inputs(def, { orgLocked: true })).managedByOrg).toBe(true);
    expect(deriveToggleRowProps(inputs(def, { needsElevation: true })).description).toBe("a Requires an administrator.");
    const cap = toggle("c", { capabilityKey: "microphone" });
    expect(deriveToggleRowProps(inputs(cap, { isAdmin: false })).description).toContain("Current Windows account only");
    expect(deriveToggleRowProps(inputs(cap)).description).toBe("c");
  });
});

describe("managed tooltip (3.7.0 rollout)", () => {
  test("a Group Policy lock names Group Policy; a Fleet lock names Fleet", () => {
    const def = toggle("telemetry");
    expect(deriveToggleRowProps(inputs(def, { orgLocked: true, lockSource: "group" })).managedTooltip).toContain("Group Policy");
    expect(deriveToggleRowProps(inputs(def, { orgLocked: true, lockSource: "fleet" })).managedTooltip).toContain("Fleet");
  });

  test("the older admin-config lock keeps the plain label, and an unlocked row has no tooltip", () => {
    const def = toggle("telemetry");
    expect(deriveToggleRowProps(inputs(def, { orgLocked: true })).managedTooltip).toBe("Managed by your organisation");
    expect(deriveToggleRowProps(inputs(def)).managedTooltip).toBeUndefined();
  });
});
