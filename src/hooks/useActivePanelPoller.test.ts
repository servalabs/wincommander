import { describe, expect, test } from "bun:test";
import { getAutoPollRefreshKey, getDashboardPanelRefreshKeys, resolvePollingPause, shouldAutoPollPanel } from "./useActivePanelPoller";

describe("active panel polling policy", () => {
  test("keeps heavy panels out of automatic polling", () => {
    expect(shouldAutoPollPanel("dashboard", "refreshDashboard")).toBe(true);
    expect(shouldAutoPollPanel("network", "refreshNetwork")).toBe(true);

    expect(shouldAutoPollPanel("apps", undefined)).toBe(false);
    expect(shouldAutoPollPanel("cleanup", undefined)).toBe(false);
    expect(shouldAutoPollPanel("vault", "refreshVault")).toBe(true);
    expect(getAutoPollRefreshKey("vault")).toBe("refreshVault");
  });

  test("dashboard only auto-polls dashboard-owned refresh work", () => {
    expect(getAutoPollRefreshKey("dashboard")).toBe("refreshDashboard");
    expect(getDashboardPanelRefreshKeys()).toEqual(["refreshDashboard"]);
    expect(getDashboardPanelRefreshKeys()).not.toContain("refreshPrivacy");
    expect(getDashboardPanelRefreshKeys()).not.toContain("refreshNetwork");
  });

});

describe("polling pause policy", () => {
  const running = { externallyPaused: false, panelPollsPaused: false, startupComplete: true, visible: true };

  test("idle pauses panel refresh but not live metrics", () => {
    expect(resolvePollingPause({ ...running, panelPollsPaused: true })).toEqual({ paused: false, panelPaused: true });
  });

  test("low-performance mode pauses live metrics and panel refresh", () => {
    expect(resolvePollingPause({ ...running, externallyPaused: true })).toEqual({ paused: true, panelPaused: true });
  });

  test("startup and a hidden window pause both", () => {
    expect(resolvePollingPause({ ...running, startupComplete: false }).paused).toBe(true);
    expect(resolvePollingPause({ ...running, visible: false }).panelPaused).toBe(true);
  });

  test("nothing is paused while running normally", () => {
    expect(resolvePollingPause(running)).toEqual({ paused: false, panelPaused: false });
  });
});
