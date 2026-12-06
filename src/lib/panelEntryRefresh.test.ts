import { describe, expect, test } from "bun:test";
import { markPanelPrioritized, wasPanelPrioritizedRecently } from "./panelEntryRefresh";

describe("panel entry refresh de-duplication", () => {
  test("a panel prioritized moments ago is reported as recent", () => {
    markPanelPrioritized("network", 10_000);
    expect(wasPanelPrioritizedRecently("network", 10_000)).toBe(true);
    expect(wasPanelPrioritizedRecently("network", 11_999)).toBe(true);
  });

  test("the window expires after two seconds", () => {
    markPanelPrioritized("privacy", 50_000);
    expect(wasPanelPrioritizedRecently("privacy", 52_000)).toBe(false);
  });

  test("another panel and a never-prioritized panel are not recent", () => {
    markPanelPrioritized("vault", 70_000);
    expect(wasPanelPrioritizedRecently("fleet", 70_001)).toBe(false);
    expect(wasPanelPrioritizedRecently("dashboard", 70_001)).toBe(false);
  });
});
