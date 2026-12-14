import { describe, expect, test } from "bun:test";
import type { AdminModeStatus, EffectivePolicy, PolicySource } from "../types/rollout";
import type { AppSettings } from "../types/settings";
import { readFileSync } from "node:fs";
import pagePolicy from "./policyPages.json";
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
  NARROW_PANEL_FLAGS,
  NO_ADMIN,
  parseHiddenPages,
  policyExcludedFindingIds,
  STAFF_HIDDEN_PANELS,
  enforcedBlocklistIds,
  enforcedPortBlockIds,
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
    for (const id of ["server-apps", "flows", "productivity", "secret", "dev"] as const) {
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

describe("narrow flags on their own (no staff profile)", () => {
  const only = (names: string[], admin = NO_ADMIN) =>
    deriveAccess(policy(Object.fromEntries(names.map((name) => [name, [true, "group" as PolicySource]]))), admin);
  const settings = { app: { persona: "secure", density: "expert", theme: "dark" } } as unknown as AppSettings;

  test("negative control: only narrow flags set, the PC is not managed and nothing but their own item changes", () => {
    const access = only(["HideFlowsPanel", "ForceCasualPersona", "SkipFirstRunTour"]);
    expect(access.managed).toBe(false);
    expect(access.staffRestricted).toBe(false);
    expect(access.hiddenPanels).toEqual(["flows"]);
    expect(isPanelHiddenByPolicy("server-apps", access)).toBe(false);
    expect(isPanelHiddenByPolicy("secret", access)).toBe(false);
    expect(areUpdatesManagedByIt(access)).toBe(false);
    const shown = applyStaffProfile(settings, access);
    expect(shown?.app.persona).toBe("casual");
    expect(shown?.app.density).toBe("expert");
  });

  test("each panel flag hides exactly its own panel", () => {
    expect(NARROW_PANEL_FLAGS).toEqual({ HideSavedSitesPanel: "server-apps", HideFlowsPanel: "flows", HideProductivityPanel: "productivity" });
    for (const [name, panel] of Object.entries(NARROW_PANEL_FLAGS)) {
      const access = only([name]);
      expect(access.hiddenPanels).toEqual([panel]);
      expect(isPanelHiddenByPolicy(panel, access)).toBe(true);
    }
  });

  test("each of ForceCasualPersona, ForceGuidedInterface, SkipFirstRunTour, UpdatesManagedByIT works alone", () => {
    expect(only(["ForceCasualPersona"]).forcesCasual).toBe(true);
    expect(only(["ForceCasualPersona"]).forcesGuided).toBe(false);
    expect(only(["ForceGuidedInterface"]).forcesGuided).toBe(true);
    expect(applyStaffProfile(settings, only(["ForceGuidedInterface"]))?.app).toEqual({ persona: "secure", density: "guided", theme: "dark" });
    expect(isTourSkippedByPolicy(only(["SkipFirstRunTour"]))).toBe(true);
    expect(isTourSkippedByPolicy(only(["ForceCasualPersona"]))).toBe(false);
    expect(areUpdatesManagedByIt(only(["UpdatesManagedByIT"]))).toBe(true);
  });

  test("a flag Group Policy set to 0 enforces nothing, even when Fleet says 1", () => {
    const access = deriveAccess(policy({ HideFlowsPanel: [false, "group"], ForceCasualPersona: [false, "group"] }), NO_ADMIN);
    expect(access.hiddenPanels).toEqual([]);
    expect(access.forcesCasual).toBe(false);
  });

  test("an administrator session reveals the hidden panels but never lifts the forced persona, tour or updates", () => {
    const names = ["HideFlowsPanel", "ForceCasualPersona", "SkipFirstRunTour", "UpdatesManagedByIT"];
    const waiting = only(names, AVAILABLE);
    expect(waiting.adminAvailable).toBe(true);
    const active = only(names, ACTIVE);
    expect(active.hiddenPanels).toEqual([]);
    expect(active.forcesCasual && active.tourSkipped && active.updatesManaged).toBe(true);
  });

  test("with the staff profile on, behaviour is unchanged and the narrow flags add nothing new", () => {
    const access = deriveAccess(policy({ HideShred: [true, "group"], HideFlowsPanel: [true, "group"] }), AVAILABLE);
    expect([...access.hiddenPanels].sort()).toEqual([...STAFF_HIDDEN_PANELS].sort());
    expect(access.forcesCasual && access.forcesGuided && access.tourSkipped && access.updatesManaged).toBe(true);
  });
});

describe("page table drift", () => {
  test("policyPages.json lists exactly the PanelId union in types/panels.ts", () => {
    const source = readFileSync("src/types/panels.ts", "utf8");
    const union = /export type PanelId =([^;]+);/.exec(source)?.[1] ?? "";
    const ids = [...union.matchAll(/"([^"]+)"/g)].map(([, id]) => id);
    expect([...pagePolicy.pages].sort()).toEqual([...ids].sort());
    for (const id of [...pagePolicy.protected, ...pagePolicy.staffHidden, ...Object.values(pagePolicy.narrowFlags)]) {
      expect(pagePolicy.pages).toContain(id);
    }
  });
});

describe("Fix All exclusions", () => {
  test("each FixAllExclude flag that is on keeps its findings out of the list and Fix All; flags off or at 0 keep nothing out", () => {
    expect(policyExcludedFindingIds(policy({}))).toEqual([]);
    expect(policyExcludedFindingIds(policy({ FixAllExcludeServiceProfile: [true, "group"] }))).toEqual(["services-profile"]);
    expect(policyExcludedFindingIds(policy({ FixAllExcludeClipboardHistory: [true, "fleet"], FixAllExcludeClipboardSync: [true, "group"] })).sort())
      .toEqual(["clipboardHistory", "cloudClipboard", "drift:clipboardHistory", "drift:cloudClipboard"]);
    expect(policyExcludedFindingIds(policy({ FixAllExcludeServiceProfile: [false, "group"] }))).toEqual([]);
  });
});

describe("HiddenPages (generic hide-pages list)", () => {
  const hiding = (text: string, admin = NO_ADMIN, source: PolicySource = "group") =>
    deriveAccess(policy({ HiddenPages: [text, source] }), admin);

  test("hides Network Control, Privacy and Windows Settings without making the PC managed", () => {
    const access = hiding("network, privacy ,TWEAKS");
    expect(access.hiddenPanels).toEqual(["network", "privacy", "tweaks"]);
    for (const id of ["network", "privacy", "tweaks"] as const) expect(isPanelHiddenByPolicy(id, access)).toBe(true);
    expect(isPanelHiddenByPolicy("vault", access)).toBe(false);
    expect(access.managed).toBe(false);
    expect(access.staffRestricted).toBe(false);
    expect(access.forcesCasual || access.forcesGuided || access.tourSkipped || access.updatesManaged).toBe(false);
  });

  test("the dashboard and Settings can never be hidden, and unknown ids are ignored", () => {
    const parsed = parseHiddenPages("dashboard,system-identity,not-a-page,network");
    expect(parsed.hidden).toEqual(["network"]);
    expect(parsed.protectedIds).toEqual(["dashboard", "system-identity"]);
    expect(parsed.unknown).toEqual(["not-a-page"]);
    expect(hiding("dashboard,system-identity").hiddenPanels).toEqual([]);
  });

  test("every page id in the table except the protected ones can be hidden", () => {
    for (const id of pagePolicy.pages.filter((p) => !pagePolicy.protected.includes(p))) {
      expect(parseHiddenPages(id).hidden).toEqual([id]);
    }
  });

  test("an administrator session reveals the listed pages; the unlock button is offered while they are hidden", () => {
    expect(hiding("network", AVAILABLE).adminAvailable).toBe(true);
    expect(hiding("network", ACTIVE).hiddenPanels).toEqual([]);
    expect(hiding("network", ACTIVE).adminAvailable).toBe(false);
  });

  test("combines with a narrow flag and the staff profile without repeats", () => {
    const access = deriveAccess(policy({ HiddenPages: ["flows,network", "group"], HideFlowsPanel: [true, "group"], HideShred: [true, "group"] }), NO_ADMIN);
    expect([...access.hiddenPanels].sort()).toEqual(["dev", "flows", "network", "productivity", "secret", "server-apps"]);
  });

  test("negative control: nothing set, a non-text value or an empty list hides nothing", () => {
    expect(deriveAccess(policy({}), AVAILABLE).hiddenPanels).toEqual([]);
    expect(hiding("").hiddenPanels).toEqual([]);
    expect(hiding("", AVAILABLE).adminAvailable).toBe(false);
    expect(parseHiddenPages(1).hidden).toEqual([]);
  });

  test("a Fleet list applies when Group Policy does not define the name", () => {
    expect(hiding("vault", NO_ADMIN, "fleet").hiddenPanels).toEqual(["vault"]);
  });
});

describe("EnforcedBlocklists", () => {
  test("names the enforced list ids, trimmed, case-blind, without repeats or the app's prefix", () => {
    expect(enforcedBlocklistIds(policy({}))).toEqual([]);
    expect(enforcedBlocklistIds(policy({ EnforcedBlocklists: [" Remote-Access, blocklist.social-media,,remote-access", "fleet"] }))).toEqual(["remote-access", "social-media"]);
    expect(enforcedBlocklistIds(policy({ EnforcedBlocklists: [true, "group"] }))).toEqual([]);
    expect(enforcedPortBlockIds(policy({ EnforcedPortBlocks: ["Telnet, tftp", "group"] }))).toEqual(["telnet", "tftp"]);
    expect(enforcedPortBlockIds(policy({ EnforcedBlocklists: ["telnet", "group"] }))).toEqual([]);
  });
});

describe("EnforceWifiGuard", () => {
  test("is read from the policy alone, with or without the staff profile", () => {
    expect(deriveAccess(policy({}), NO_ADMIN).wifiGuardEnforced).toBe(false);
    expect(deriveAccess(policy({ EnforceWifiGuard: [true, "group"] }), NO_ADMIN).wifiGuardEnforced).toBe(true);
    expect(deriveAccess(policy({ EnforceWifiGuard: [true, "fleet"] }), NO_ADMIN).managed).toBe(false);
    expect(deriveAccess(policy({ EnforceWifiGuard: [false, "group"] }), NO_ADMIN).wifiGuardEnforced).toBe(false);
  });
  test("an administrator session does not lift it", () => {
    expect(deriveAccess(policy({ EnforceWifiGuard: [true, "group"] }), ACTIVE).wifiGuardEnforced).toBe(true);
  });
});
