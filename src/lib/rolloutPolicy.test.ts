import { describe, expect, test } from "bun:test";
import type { AdminModeStatus, EffectivePolicy, PolicySource } from "../types/rollout";
import type { AppSettings } from "../types/settings";
import {
  ACCESS_OPEN,
  applyStaffProfile,
  areUpdatesManagedByIt,
  deriveAccess,
  isCleanupCategoryHidden,
  isFeatureHiddenByPolicy,
  isFeatureShown,
  isManagedProfile,
  isPanelHiddenByPolicy,
  isTourSkippedByPolicy,
  lockInfo,
  lockTooltip,
  MANAGED_BY_ORG_LABEL,
  NO_ADMIN,
  toggleLockInfo,
} from "./rolloutPolicy";

function policy(entries: Record<string, [boolean | number | string, PolicySource]>): EffectivePolicy {
  const values: EffectivePolicy["values"] = {};
  const lockedByGroup: string[] = [];
  const lockedByFleet: string[] = [];
  for (const [name, [value, source]] of Object.entries(entries)) {
    values[name] = { value: typeof value === "number" && /^(Hide|Lock|Admin.*Allowed|Enable)/.test(name) ? value !== 0 : value, source };
    (source === "group" ? lockedByGroup : lockedByFleet).push(name);
  }
  return { values, lockedByGroup, lockedByFleet };
}

const ACTIVE: AdminModeStatus = { active: true, available: true, idleMinutes: 10 };
const AVAILABLE: AdminModeStatus = { active: false, available: true, idleMinutes: 10 };
const STAFF = deriveAccess(policy({ HideShred: [true, "group"] }), AVAILABLE);
const ADMIN = deriveAccess(policy({ HideShred: [true, "group"] }), ACTIVE);

describe("locks", () => {
  test("the lock names its source so the tooltip can say Group Policy or Fleet", () => {
    const p = policy({ LockTelemetryOff: [true, "group"], ManagedBannerText: ["Call 100", "fleet"] });
    expect(lockInfo(p, "LockTelemetryOff")).toEqual({ locked: true, source: "group" });
    expect(lockInfo(p, "ManagedBannerText")).toEqual({ locked: true, source: "fleet" });
    expect(lockInfo(p, "HideShred")).toEqual({ locked: false });
    expect(lockTooltip("group")).toContain("Group Policy");
    expect(lockTooltip("fleet")).toContain("Fleet");
    expect(lockTooltip("group")).toContain(MANAGED_BY_ORG_LABEL);
  });

  test("the telemetry switch is locked only while the policy value is on", () => {
    expect(toggleLockInfo(policy({ LockTelemetryOff: [true, "fleet"] }), "telemetry")).toEqual({ locked: true, source: "fleet" });
    expect(toggleLockInfo(policy({ LockTelemetryOff: [false, "group"] }), "telemetry").locked).toBe(false);
    expect(toggleLockInfo(policy({}), "telemetry").locked).toBe(false);
    expect(toggleLockInfo(policy({ LockTelemetryOff: [true, "group"] }), "bing").locked).toBe(false);
  });

  test("an administrator session never lifts a lock", () => {
    const p = policy({ LockTelemetryOff: [true, "group"], HideShred: [true, "group"] });
    expect(toggleLockInfo(deriveAccess(p, ACTIVE).policy, "telemetry").locked).toBe(true);
  });
});

describe("managed profile", () => {
  test("only the rollout signals make a PC managed", () => {
    expect(isManagedProfile(policy({}))).toBe(false);
    expect(isManagedProfile(policy({ LockTelemetryOff: [true, "group"] }))).toBe(false);
    expect(isManagedProfile(policy({ HideLockdown: [true, "group"] }))).toBe(true);
    expect(isManagedProfile(policy({ HideTraceWipes: [true, "fleet"] }))).toBe(true);
    expect(isManagedProfile(policy({ UpdateSharePath: ["\\\\srv\\wc", "group"] }))).toBe(true);
    expect(isManagedProfile(policy({ UpdateSharePath: ["  ", "group"] }))).toBe(false);
    expect(isManagedProfile(policy({ HideShred: [false, "group"] }))).toBe(false);
  });

  test("a hide flag set to 0 hides nothing even though Group Policy holds the name", () => {
    const p = policy({ HideShred: [false, "group"] });
    expect(isFeatureHiddenByPolicy(p, "shred")).toBe(false);
    expect(isFeatureShown(deriveAccess(p, NO_ADMIN), "shred")).toBe(true);
  });
});

describe("staff versus administrator", () => {
  test("staff lose the hidden features; an administrator session gets them back", () => {
    expect(isFeatureShown(STAFF, "shred")).toBe(false);
    expect(isFeatureShown(STAFF, "lockdown")).toBe(true);
    expect(isFeatureShown(ADMIN, "shred")).toBe(true);
  });

  test("panels hidden by policy follow the staff profile only", () => {
    for (const id of ["server-apps", "flows", "productivity", "secret"] as const) {
      expect(isPanelHiddenByPolicy(id, STAFF)).toBe(true);
      expect(isPanelHiddenByPolicy(id, ADMIN)).toBe(false);
      expect(isPanelHiddenByPolicy(id, ACCESS_OPEN)).toBe(false);
    }
    expect(isPanelHiddenByPolicy("dashboard", STAFF)).toBe(false);
    expect(isPanelHiddenByPolicy("privacy", STAFF)).toBe(false);
  });

  test("tour and update prompts are off for staff and normal elsewhere", () => {
    expect(isTourSkippedByPolicy(STAFF)).toBe(true);
    expect(areUpdatesManagedByIt(STAFF)).toBe(true);
    expect(isTourSkippedByPolicy(ADMIN)).toBe(false);
    expect(areUpdatesManagedByIt(ADMIN)).toBe(false);
    expect(areUpdatesManagedByIt(ACCESS_OPEN)).toBe(false);
  });

  test("Unlock as administrator is offered to staff only when policy allows it", () => {
    expect(STAFF.adminAvailable).toBe(true);
    expect(ADMIN.adminAvailable).toBe(false);
    expect(ACCESS_OPEN.adminAvailable).toBe(false);
    const off = deriveAccess(policy({ HideShred: [true, "group"], AdminModeAllowed: [0, "group"] }), AVAILABLE);
    expect(off.adminAvailable).toBe(false);
    // Even a session the backend still reports is not honoured once policy turns the mode off.
    const stale = deriveAccess(policy({ HideShred: [true, "group"], AdminModeAllowed: [0, "fleet"] }), ACTIVE);
    expect(stale.adminActive).toBe(false);
    expect(stale.staffRestricted).toBe(true);
  });

  test("an unmanaged PC is never restricted, with or without an administrator session", () => {
    expect(deriveAccess(policy({}), NO_ADMIN).staffRestricted).toBe(false);
    expect(deriveAccess(policy({ LockTelemetryOff: [true, "group"] }), NO_ADMIN).staffRestricted).toBe(false);
  });
});

describe("forced Casual and Guided", () => {
  const settings = { app: { persona: "secure", density: "expert", theme: "dark" } } as unknown as AppSettings;

  test("staff see Casual and Guided without the saved choice being rewritten", () => {
    const shown = applyStaffProfile(settings, STAFF);
    expect(shown?.app.persona).toBe("casual");
    expect(shown?.app.density).toBe("guided");
    expect(shown?.app.theme).toBe("dark");
    expect(settings.app.persona).toBe("secure");
  });

  test("an administrator, an unmanaged PC and missing settings pass through untouched", () => {
    expect(applyStaffProfile(settings, ADMIN)).toBe(settings);
    expect(applyStaffProfile(settings, ACCESS_OPEN)).toBe(settings);
    expect(applyStaffProfile(null, STAFF)).toBeNull();
  });

  test("an already Casual and Guided profile keeps its identity (no re-render)", () => {
    const calm = { app: { persona: "casual", density: "guided" } } as unknown as AppSettings;
    expect(applyStaffProfile(calm, STAFF)).toBe(calm);
  });
});

describe("trace wipes", () => {
  const ids = new Set(["shellBags", "usbHistory"]);
  const traceStaff = deriveAccess(policy({ HideTraceWipes: [true, "group"] }), AVAILABLE);
  test("only trace categories disappear, and only for staff", () => {
    expect(isCleanupCategoryHidden("usbHistory", ids, traceStaff)).toBe(true);
    expect(isCleanupCategoryHidden("tempFiles", ids, traceStaff)).toBe(false);
    expect(isCleanupCategoryHidden("usbHistory", ids, deriveAccess(traceStaff.policy, ACTIVE))).toBe(false);
    expect(isCleanupCategoryHidden("usbHistory", ids, ACCESS_OPEN)).toBe(false);
  });
});
