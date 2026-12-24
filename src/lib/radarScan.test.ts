import { describe, expect, test } from "bun:test";
import { buildRadarReport, shouldProbeBrowserHardening } from "./radarScan";
import { getForensicTraceScheduleCategories } from "../panels/cleanup/forensicSchedulePolicy";

function makeSettings(
  modules: Record<string, boolean>,
  current: Record<string, unknown> = {},
  persona?: "casual" | "secure",
) {
  return {
    app: {
      capabilities: [],
      experienceLevel: "standard",
      modules,
      privacyCleanEnabled: false,
      ...(persona ? { persona } : {}),
    },
    ideal: {},
    current,
  } as any;
}

describe("radar scan filtering", () => {
  test("service profile follows Windows state instead of a lost or expired run timestamp", () => {
    const settings = makeSettings({ tweaks: true }, {}, "secure");
    settings.app.density = "expert";
    settings.app.firstRunComplete = true;
    settings.ideal = { tweaks: { maintenanceRuns: {} } };
    const healthy = buildRadarReport({ appSettings: settings, serviceProfile: { applied: true, checkedCount: 4, driftCount: 0 } });
    expect(healthy.findings.some((f) => f.id === "services-profile")).toBe(false);
    settings.ideal.tweaks.maintenanceRuns.services = { lastRunAt: new Date().toISOString() };
    const drift = buildRadarReport({ appSettings: settings, serviceProfile: { applied: false, checkedCount: 4, driftCount: 1 } });
    expect(drift.findings.some((f) => f.id === "services-profile")).toBe(true);
    const unknown = buildRadarReport({ appSettings: settings });
    expect(unknown.findings.some((f) => f.id === "services-profile")).toBe(false);
  });

  test("offers the service profile only to Secure + Expert", () => {
    const offered = (persona: "casual" | "secure", density: "guided" | "expert") => {
      const settings = makeSettings({ tweaks: true }, {}, persona);
      settings.app.density = density;
      settings.app.firstRunComplete = true;
      const report = buildRadarReport({ appSettings: settings, serviceProfile: { applied: false, checkedCount: 4, driftCount: 1 } });
      return report.findings.some((f) => f.id === "services-profile");
    };
    expect(offered("casual", "guided")).toBe(false);
    expect(offered("casual", "expert")).toBe(false);
    expect(offered("secure", "guided")).toBe(false);
    expect(offered("secure", "expert")).toBe(true);
  });

  test("does not surface findings for disabled modules", () => {
    const report = buildRadarReport({
      appSettings: makeSettings({
        privacy: false,
        network: false,
        tweaks: false,
        cleanup: false,
      }),
      networkBlocklistStatus: { applied: [] },
      browserHardening: [{ Name: "Chrome", Hardened: false }],
    });

    expect(report.findings).toEqual([]);
  });

  test("never offers browser hardening in Needs Attention or Fix All", () => {
    const report = buildRadarReport({
      appSettings: makeSettings({ privacy: true, network: false, tweaks: false, cleanup: false }),
      browserHardening: [
        { Name: "Microsoft Edge", Hardened: false },
        { Name: "Google Chrome", Hardened: false },
      ],
    });

    expect(report.findings.filter((f) => f.id.startsWith("browser-hardening:"))).toEqual([]);
  });

  test("does not probe browser hardening unless privacy is enabled and the Expert section is shown", () => {
    const expert = (modules: Record<string, boolean>) => {
      const settings = makeSettings(modules);
      settings.app.density = "expert";
      return settings;
    };
    expect(shouldProbeBrowserHardening(expert({ privacy: false }))).toBe(false);
    expect(shouldProbeBrowserHardening(expert({ privacy: true }))).toBe(true);
    // Browser Hardening is an Expert-only card, so Guided users never get it as a finding.
    expect(shouldProbeBrowserHardening(makeSettings({ privacy: true }))).toBe(false);
  });

  test("marks recommendation-only toggle findings as drift when ideal and current differ", () => {
    const settings = makeSettings(
      { privacy: true, network: false, tweaks: false, cleanup: false },
      { privacy: { appCapabilities: { webcam: "Allow" } } },
    );
    settings.ideal = {
      privacy: { appCapabilities: { webcam: "Deny" } },
    };

    const report = buildRadarReport({
      appSettings: settings,
      networkBlocklistStatus: { applied: [] },
    });

    const finding = report.findings.find((f) => f.id === "cap-webcam");
    expect(finding?.drift).toBe(true);
    expect(finding?.targetChecked).toBe(true);
  });

  test("surfaces safe recommended defaults on a fresh install where current.* is null", () => {
    // A fresh install serializes every current.* field as null (not undefined,
    // not {}), which the radar previously skipped — so recommended tweaks never
    // showed until the system probe ran. `telemetry` is a safeDefault toggle.
    const settings = makeSettings(
      { privacy: true, network: false, tweaks: false, cleanup: false },
      { privacy: { telemetry: { windowsDisabled: null } } },
    );

    const report = buildRadarReport({
      appSettings: settings,
      networkBlocklistStatus: { applied: [] },
    });

    const finding = report.findings.find((f) => f.id === "telemetry");
    expect(finding?.id).toBe("telemetry");
    expect(finding?.drift).toBe(false);
  });

  test("casual persona does not get the secure-only Quick Access / clipboard nudges", () => {
    const settings = makeSettings(
      { privacy: true, network: false, tweaks: false, cleanup: false },
      {
        privacy: {
          clipboard: { historyDisabled: null },
          tracking: { quickAccessRecentDisabled: null, quickAccessFrequentDisabled: null, searchHistoryDisabled: null },
        },
      },
      "casual",
    );

    const report = buildRadarReport({ appSettings: settings, networkBlocklistStatus: { applied: [] } });
    const ids = report.findings.map((f) => f.id);

    expect(ids).not.toContain("clipboardHistory");
    expect(ids).not.toContain("hideQuickAccessRecent");
    expect(ids).not.toContain("hideQuickAccessFrequent");
    expect(ids).not.toContain("disableSearchHistory");
  });

  test("secure persona recommends hide-recent, hide-frequent, disable-search but not the Privacy clipboard copy", () => {
    const settings = makeSettings(
      { privacy: true, network: false, tweaks: false, cleanup: false },
      {
        privacy: {
          clipboard: { historyDisabled: null },
          tracking: { quickAccessRecentDisabled: null, quickAccessFrequentDisabled: null, searchHistoryDisabled: null },
        },
      },
      "secure",
    );

    const report = buildRadarReport({ appSettings: settings, networkBlocklistStatus: { applied: [] } });
    const ids = report.findings.map((f) => f.id);

    expect(ids).not.toContain("clipboardHistory");
    expect(ids).toContain("hideQuickAccessRecent");
    expect(ids).toContain("hideQuickAccessFrequent");
    expect(ids).toContain("disableSearchHistory");
  });

  test("Secure persona recommends recurring forensic wipes only while eligible schedules are missing", () => {
    const secureSettings = makeSettings(
      { privacy: false, network: false, tweaks: false, cleanup: true },
      {},
      "secure",
    );
    const missingScheduleReport = buildRadarReport({
      appSettings: secureSettings,
      autoEraseSchedules: [],
    });
    expect(missingScheduleReport.findings.some((finding) => finding.id === "auto-schedule-wipes")).toBe(true);

    const allScheduled = getForensicTraceScheduleCategories().map((category) => ({
      categoryId: category.schedulerCategoryId ?? category.id,
      enabled: true,
      intervalMinutes: 360,
      targetUser: null,
    }));
    const completeScheduleReport = buildRadarReport({
      appSettings: secureSettings,
      autoEraseSchedules: allScheduled,
    });
    expect(completeScheduleReport.findings.some((finding) => finding.id === "auto-schedule-wipes")).toBe(false);

    const casualSettings = makeSettings(
      { privacy: false, network: false, tweaks: false, cleanup: true },
      {},
      "casual",
    );
    const casualReport = buildRadarReport({ appSettings: casualSettings, autoEraseSchedules: [] });
    expect(casualReport.findings.some((finding) => finding.id === "auto-schedule-wipes")).toBe(false);
  });

  test("Windows Server findings only surface when isServerSku is true", () => {
    const clientSettings = makeSettings(
      { privacy: false, network: false, tweaks: true, cleanup: false },
      { tweaks: { server: { isServerSku: false, wdigestBlocked: false, smb1Disabled: false } } },
    );
    // The Server rows are Expert-only, like the panel.
    clientSettings.app.density = "expert";
    const clientReport = buildRadarReport({ appSettings: clientSettings, networkBlocklistStatus: { applied: [] } });
    expect(clientReport.findings.some((f) => f.id === "serverWdigest")).toBe(false);
    expect(clientReport.findings.some((f) => f.id === "serverSmb1")).toBe(false);
    expect(clientReport.findings.some((f) => f.id === "serverHideLastUser")).toBe(false);

    const serverSettings = makeSettings(
      { privacy: false, network: false, tweaks: true, cleanup: false },
      { tweaks: { server: { isServerSku: true, wdigestBlocked: false, smb1Disabled: false } } },
    );
    serverSettings.app.density = "expert";
    const serverReport = buildRadarReport({ appSettings: serverSettings, networkBlocklistStatus: { applied: [] } });
    expect(serverReport.findings.some((f) => f.id === "serverWdigest")).toBe(true);
    expect(serverReport.findings.some((f) => f.id === "serverSmb1")).toBe(true);
    expect(serverReport.findings.some((f) => f.id === "serverHideLastUser")).toBe(true);

    // reducesSecurity toggles are never radar-eligible, on Server or client.
    expect(serverReport.findings.some((f) => f.id === "serverCtrlAltDel")).toBe(false);
    expect(serverReport.findings.some((f) => f.id === "serverIeEsc")).toBe(false);
  });

  test("surfaces stale Windows storage cleanup when the cleanup module is enabled", () => {
    const settings = makeSettings(
      { privacy: false, network: false, tweaks: false, cleanup: true },
    );
    settings.app.firstRunComplete = true;

    const report = buildRadarReport({ appSettings: settings });

    expect(report.findings.some((finding) => finding.id === "disk-cleanup")).toBe(true);
  });
});
