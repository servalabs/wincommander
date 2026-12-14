import { describe, expect, test } from "bun:test";
import { ALL_TOGGLES, getRadarDriftToggles, getToggleById } from "../registry";
import { setByPath, type ToggleDef } from "../types/toggles";
import type { AppSettings, ThreatPersona } from "../types/settings";
import type { CapabilityBundle, Density } from "../types/persona";
import {
  getToggleAudience,
  isToggleApplicable,
  isFindingOfferedTo,
  isToggleOfferedTo,
  isToggleRowVisible,
  isToggleShownTo,
  isToggleUsableBy,
  TOGGLE_SECTION_PLACEMENT,
} from "./toggleAudience";
import { ACCESS_OPEN, deriveAccess } from "./rolloutPolicy";
import { buildRadarReport } from "./radarScan";
import { automaticFixAllCandidates } from "./automaticFixAll";
import { mayAutoHeal } from "./autoHeal";

const PERSONAS: ThreatPersona[] = ["casual", "secure"];
const DENSITIES: Density[] = ["guided", "expert"];
const PROFILE_SETS: CapabilityBundle[][] = [
  ["privacy"],
  ["network"],
  ["privacy", "network", "monitoring", "safeguards"],
];
const ALL_LICENSED = () => true;
const UNCHECKED = "__unchecked__";

function toggle(id: string): ToggleDef {
  const found = getToggleById(id);
  if (!found) throw new Error(`missing toggle ${id}`);
  return found;
}

/** Every toggle is wanted ON but reported OFF, so each one would become a
 *  recommendation and a drift finding if any path let it through. */
function settingsFor(
  persona: ThreatPersona,
  density: Density,
  capabilities: CapabilityBundle[],
  isServerSku = true,
): AppSettings {
  const settings: Record<string, unknown> = {
    app: {
      persona,
      density,
      experienceLevel: density === "expert" ? "advanced" : "standard",
      capabilities,
      modules: { privacy: true, tweaks: true, network: true, cleanup: true },
      firstRunComplete: true,
      autoHeal: true,
    },
    ideal: {},
    current: {},
  };
  for (const t of ALL_TOGGLES) {
    setByPath(settings, t.settingsPath, t.checkedWhen ?? true);
    setByPath(settings, t.currentPath, t.checkedWhen !== undefined ? UNCHECKED : false);
  }
  setByPath(settings, "current.tweaks.server.isServerSku", isServerSku);
  return settings as unknown as AppSettings;
}

function toggleFindingIds(settings: AppSettings): Set<string> {
  return new Set(buildRadarReport({ appSettings: settings, canUse: ALL_LICENSED }).findings
    .map((finding) => finding.id.replace(/^drift:/, ""))
    .filter((id) => getToggleById(id)));
}

const AUDIENCES = PERSONAS.flatMap((persona) => DENSITIES.flatMap((density) =>
  PROFILE_SETS.flatMap((profiles) => [true, false].map((isServerSku) => ({ persona, density, profiles, isServerSku })))));

describe("Needs Attention / Fix All never offer a toggle the panels hide", () => {
  for (const { persona, density, profiles, isServerSku } of AUDIENCES) {
    const name = `${persona} + ${density} + [${profiles.join(", ")}]${isServerSku ? " on Server" : ""}`;

    test(`${name}: every radar and drift finding is a visible panel row`, () => {
      const settings = settingsFor(persona, density, profiles, isServerSku);
      const audience = getToggleAudience(settings, { canUse: ALL_LICENSED });
      const leaked = [...toggleFindingIds(settings)].filter((id) => !isToggleShownTo(audience, toggle(id)));
      expect(leaked).toEqual([]);
    });

    test(`${name}: dashboard drift repair and Auto Heal stay inside the visible rows`, () => {
      const settings = settingsFor(persona, density, profiles, isServerSku);
      const audience = getToggleAudience(settings, { canUse: ALL_LICENSED });
      const drift = getRadarDriftToggles().filter((t) => isToggleOfferedTo(audience, t));
      const healed = ALL_TOGGLES.filter((t) => mayAutoHeal(settings, t, ALL_LICENSED));
      expect([...drift, ...healed].filter((t) => !isToggleShownTo(audience, t)).map((t) => t.id)).toEqual([]);
    });
  }

  test("the full audience still gets a broad Fix All list", () => {
    const ids = toggleFindingIds(settingsFor("secure", "expert", PROFILE_SETS[2]));
    expect(ids.size).toBeGreaterThan(100);
    expect(ids.has("anonymousSam")).toBe(true);
    expect(ids.has("serverWdigest")).toBe(true);
  });

  test("Guided users no longer get Expert-only rows", () => {
    const ids = toggleFindingIds(settingsFor("secure", "guided", PROFILE_SETS[2]));
    for (const id of ["anonymousSam", "kernelDmaProtect", "lidClosePowerOff", "serverWdigest", "superfetch", "contextMenuScrub", "internetComm"]) {
      expect([id, ids.has(id)]).toEqual([id, false]);
    }
    expect(ids.has("telemetry")).toBe(true);
    expect(ids.has("bing")).toBe(true);
  });

  test("Remove Copilot & AI is shown and offered to Guided users", () => {
    const settings = settingsFor("casual", "guided", PROFILE_SETS[0]);
    const audience = getToggleAudience(settings, { canUse: ALL_LICENSED });
    expect(isToggleShownTo(audience, toggle("copilotAI"))).toBe(true);
    expect(toggleFindingIds(settings).has("copilotAI")).toBe(true);
  });

  test("privacy rows need the privacy capability, like the Privacy panel tabs", () => {
    const ids = toggleFindingIds(settingsFor("secure", "expert", ["network"]));
    expect(ids.has("telemetry")).toBe(false);
    expect(ids.has("cap-webcam")).toBe(false);
    expect(ids.has("anonymousSam")).toBe(true);
  });

  test("without a licence check, paid rows are not offered", () => {
    const settings = settingsFor("secure", "expert", PROFILE_SETS[2]);
    const ids = new Set(buildRadarReport({ appSettings: settings }).findings.map((f) => f.id.replace(/^drift:/, "")));
    expect(ids.has("lidClosePowerOff")).toBe(false);
    expect(ids.has("anonymousSam")).toBe(true);
  });
});

describe("section placement mirrors the panels", () => {
  test("every registry section is placed, except the ones no panel renders", () => {
    const unplaced = [...new Set(ALL_TOGGLES.map((t) => t.section ?? "(none)"))]
      .filter((section) => !TOGGLE_SECTION_PLACEMENT[section]);
    expect(unplaced).toEqual(["rdp"]);
  });

  test("Windows Settings Expert-only tabs and cards show no rows in Guided", () => {
    const guided = { density: "guided" as const, persona: "secure" as const, profiles: new Set(PROFILE_SETS[2]), dependencies: new Set<string>() };
    const expertSections = ["security", "os", "boot", "exploitProtection", "gpu", "radar-only"];
    const shown = ALL_TOGGLES.filter((t) => expertSections.includes(t.section ?? "") && isToggleRowVisible(t, guided));
    expect(shown.map((t) => t.id)).toEqual([]);
  });

  test("the Server tab needs a Server SKU", () => {
    const audience = getToggleAudience(settingsFor("secure", "expert", PROFILE_SETS[2], false));
    expect(isToggleShownTo(audience, toggle("serverWdigest"))).toBe(false);
  });

  test("a switched-off module hides its panel's rows", () => {
    const settings = settingsFor("secure", "expert", PROFILE_SETS[2]);
    settings.app.modules = { privacy: false, tweaks: true };
    const audience = getToggleAudience(settings);
    expect(isToggleShownTo(audience, toggle("telemetry"))).toBe(false);
    expect(isToggleShownTo(audience, toggle("bing"))).toBe(true);
  });
});

describe("Secure + Expert only toggles", () => {
  const SECURE_EXPERT_ONLY = ["remoteAssistance", "clipboardHistoryOff", "forensicToolBlock"];

  for (const persona of PERSONAS) {
    for (const density of DENSITIES) {
      const shown = persona === "secure" && density === "expert";
      test(`${persona} + ${density} ${shown ? "shows" : "hides"} them`, () => {
        const audience = getToggleAudience(settingsFor(persona, density, PROFILE_SETS[2]), { canUse: ALL_LICENSED });
        for (const id of SECURE_EXPERT_ONLY) {
          expect([id, isToggleShownTo(audience, toggle(id))]).toEqual([id, shown]);
        }
      });
    }
  }

  test("an unset persona is treated as Casual", () => {
    const settings = settingsFor("secure", "expert", PROFILE_SETS[2]);
    delete (settings.app as { persona?: ThreatPersona }).persona;
    expect(isToggleShownTo(getToggleAudience(settings), toggle("clipboardHistoryOff"))).toBe(false);
  });

  test("Remote Assistance is shown but never part of Needs Attention or Fix All", () => {
    const settings = settingsFor("secure", "expert", PROFILE_SETS[2]);
    const audience = getToggleAudience(settings, { canUse: ALL_LICENSED });
    expect(isToggleShownTo(audience, toggle("remoteAssistance"))).toBe(true);
    expect(toggleFindingIds(settings).has("remoteAssistance")).toBe(false);
    expect(isFindingOfferedTo(audience, "drift:remoteAssistance")).toBe(false);
  });

  test("no toggle that cuts remote access (RDP, Remote Assistance) is offered by Fix All", () => {
    // Blocking incoming Remote Desktop is a manual machine-wide button in Privacy, not a
    // toggle; a bulk Fix All must never lock admins out of a managed PC.
    const cutsRemoteAccess = /remote.?assistance|remote.?desktop|rdp.?(lock|block|deny)|fDenyTS|termservice/i;
    const offending = ALL_TOGGLES.filter(
      (t) =>
        !t.excludeFromFixAll &&
        [t.id, t.enableCmd, t.disableCmd, t.settingsPath].some((v) => typeof v === "string" && cutsRemoteAccess.test(v)),
    ).map((t) => t.id);
    expect(offending).toEqual([]);
  });

  test("no Fix All exclusion is contradicted by a radar opt-in", () => {
    expect(ALL_TOGGLES.filter((t) => t.excludeFromFixAll && t.radar).map((t) => t.id)).toEqual([]);
  });
});

describe("persona and density switches take effect immediately", () => {
  const switches: Array<[string, Partial<AppSettings["app"]>, string[]]> = [
    ["Secure → Casual", { persona: "casual" }, ["clipboardHistoryOff", "forensicToolBlock"]],
    ["Expert → Guided", { density: "guided", experienceLevel: "standard" }, ["anonymousSam", "kernelDmaProtect"]],
  ];

  for (const [name, patch, dropped] of switches) {
    test(`${name} drops the hidden rows from the list, queued fixes and Auto Heal`, () => {
      const before = settingsFor("secure", "expert", PROFILE_SETS[2]);
      const staleFindings = buildRadarReport({ appSettings: before, canUse: ALL_LICENSED }).findings
        .map((finding) => ({ ...finding, drift: false, safeDefault: true }));
      for (const id of dropped) expect(staleFindings.some((f) => f.id === id)).toBe(true);

      const after = { ...before, app: { ...before.app, ...patch } } as AppSettings;
      const audience = getToggleAudience(after, { canUse: ALL_LICENSED });
      const fresh = toggleFindingIds(after);
      const automatic = automaticFixAllCandidates(staleFindings, [], audience).map((f) => f.id);
      for (const id of dropped) {
        expect([id, fresh.has(id)]).toEqual([id, false]);
        // A Fix All step queued before the switch re-checks at start and is skipped.
        expect([id, isFindingOfferedTo(audience, id)]).toEqual([id, false]);
        expect([id, automatic.includes(id)]).toEqual([id, false]);
        expect([id, mayAutoHeal(after, toggle(id), ALL_LICENSED)]).toEqual([id, false]);
      }
    });
  }
});

describe("Auto Heal and organisation policy", () => {
  test("a managed lock is enforced even for a row the user's interface hides", () => {
    const settings = settingsFor("casual", "guided", PROFILE_SETS[2]);
    settings.app.autoHeal = false;
    settings.policy = { syncMode: "managed", lockedPaths: ["tweaks.security"] } as AppSettings["policy"];
    const anonymousSam = toggle("anonymousSam");
    expect(anonymousSam.settingsPath.startsWith("ideal.tweaks.security")).toBe(true);
    expect(mayAutoHeal(settings, anonymousSam, ALL_LICENSED)).toBe(true);
    expect(mayAutoHeal(settings, anonymousSam, () => false)).toBe(false);
  });
});

describe("product applicability", () => {
  const officeLog = toggle("officeLog");
  const withOffice = (officeInstalled: boolean | null | undefined) => {
    const settings = settingsFor("secure", "expert", PROFILE_SETS[2]);
    setByPath(settings as unknown as Record<string, unknown>, "current.privacy.tracking.officeInstalled", officeInstalled);
    return settings;
  };

  test("Office logging is hidden and never offered when the probe found no Office", () => {
    expect(officeLog.applicableWhen).toBe("current.privacy.tracking.officeInstalled");
    expect(isToggleApplicable(withOffice(false), officeLog)).toBe(false);
    const audience = getToggleAudience(withOffice(false), { canUse: ALL_LICENSED });
    expect(isToggleShownTo(audience, officeLog)).toBe(false);
    expect(isToggleOfferedTo(audience, officeLog)).toBe(false);
  });

  test("Office logging stays available when Office is installed or not yet probed", () => {
    for (const value of [true, null, undefined]) {
      expect(isToggleApplicable(withOffice(value), officeLog)).toBe(true);
      const audience = getToggleAudience(withOffice(value), { canUse: ALL_LICENSED });
      expect(isToggleOfferedTo(audience, officeLog)).toBe(true);
    }
  });
});

describe("3.7.0 rollout: Fix All on a managed PC", () => {
  const AVAILABLE = { active: false, available: true, idleMinutes: 10 };
  const managed = (extra: Record<string, { value: boolean; source: "group" | "fleet" }> = {}) => deriveAccess({
    values: { HideShred: { value: true, source: "group" }, ...extra },
    lockedByGroup: ["HideShred"],
    lockedByFleet: [],
  }, AVAILABLE);

  test("Casual Fix All no longer offers Disable Clipboard Sync, and keeps the rest of the privacy set", () => {
    const settings = settingsFor("casual", "guided", PROFILE_SETS[0]);
    const audience = getToggleAudience(settings, { canUse: ALL_LICENSED, rollout: ACCESS_OPEN });
    expect(isToggleOfferedTo(audience, toggle("cloudClipboard"))).toBe(false);
    expect(isToggleOfferedTo(audience, toggle("telemetry"))).toBe(true);
    // Still a visible panel row: only Fix All skips it.
    expect(isToggleShownTo(audience, toggle("cloudClipboard"))).toBe(true);
  });

  test("Secure Fix All still offers Disable Clipboard Sync", () => {
    const settings = settingsFor("secure", "expert", PROFILE_SETS[2]);
    const audience = getToggleAudience(settings, { canUse: ALL_LICENSED, rollout: ACCESS_OPEN });
    expect(isToggleOfferedTo(audience, toggle("cloudClipboard"))).toBe(true);
  });

  test("a value Group Policy or Fleet locked is never offered or auto-healed", () => {
    const settings = settingsFor("casual", "guided", PROFILE_SETS[0]);
    const locked = deriveAccess({
      values: { LockTelemetryOff: { value: true, source: "fleet" } },
      lockedByGroup: [],
      lockedByFleet: ["LockTelemetryOff"],
    }, AVAILABLE);
    const audience = getToggleAudience(settings, { canUse: ALL_LICENSED, rollout: locked });
    expect(isToggleOfferedTo(audience, toggle("telemetry"))).toBe(false);
    expect(isToggleUsableBy(audience, toggle("telemetry"))).toBe(false);
    expect(isFindingOfferedTo(audience, "telemetry")).toBe(false);
    expect(isFindingOfferedTo(audience, "drift:telemetry")).toBe(false);
  });

  test("administrator-only items are skipped for staff and offered in an elevated administrator window", () => {
    const settings = settingsFor("casual", "guided", PROFILE_SETS[0]);
    const adminOnly = ALL_TOGGLES.find((t) => t.needsAdmin && t.tier === "free" && !t.excludeFromFixAll
      && isToggleUsableBy(getToggleAudience(settings, { canUse: ALL_LICENSED, rollout: ACCESS_OPEN }), t));
    if (!adminOnly) throw new Error("no administrator-only toggle to test with");
    const staff = getToggleAudience(settings, { canUse: ALL_LICENSED, rollout: managed(), isAdmin: false });
    expect(staff.skipAdminOnly).toBe(true);
    expect(isToggleOfferedTo(staff, adminOnly)).toBe(false);

    const adminWindow = getToggleAudience(settings, {
      canUse: ALL_LICENSED,
      rollout: deriveAccess(managed().policy, { active: true, available: true }),
      isAdmin: true,
    });
    expect(adminWindow.skipAdminOnly).toBe(false);
    expect(isToggleOfferedTo(adminWindow, adminOnly)).toBe(true);
  });

  test("an ordinary PC keeps offering administrator items as before", () => {
    const settings = settingsFor("casual", "guided", PROFILE_SETS[0]);
    const audience = getToggleAudience(settings, { canUse: ALL_LICENSED, rollout: ACCESS_OPEN, isAdmin: false });
    expect(audience.skipAdminOnly).toBe(false);
  });

  test("Service Profile and clipboard-history cleanup are not registry toggles, so they pass through unchanged", () => {
    const audience = getToggleAudience(settingsFor("casual", "guided", PROFILE_SETS[0]), {
      canUse: ALL_LICENSED, rollout: managed(), isAdmin: false,
    });
    expect(isFindingOfferedTo(audience, "services-profile")).toBe(true);
    expect(isFindingOfferedTo(audience, "disk-cleanup")).toBe(true);
  });
});
