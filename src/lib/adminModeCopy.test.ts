import { describe, expect, test } from "bun:test";
import { bannerDetail, bannerHeadline, UNLOCK_HELP, UNLOCK_LABEL, unlockFailureMessage } from "./adminModeCopy";

describe("administrator mode wording", () => {
  test("the button and banner use the agreed words", () => {
    expect(UNLOCK_LABEL).toBe("Unlock as administrator");
    expect(bannerHeadline()).toBe("Administrator mode");
  });

  test("the banner says whose account the window runs as and when it ends", () => {
    const text = bannerDetail({ active: true, available: true, idleMinutes: 15 });
    expect(text).toContain("administrator account");
    expect(text).toContain("close the window");
    expect(text).toContain("lock the PC");
    expect(text).toContain("15 minutes");
    expect(bannerDetail({ active: true, available: true, idleMinutes: 1 })).toContain("1 minute.");
  });

  test("the help text promises no password field and says locks stay locked", () => {
    expect(UNLOCK_HELP).toContain("Windows asks");
    expect(UNLOCK_HELP).toContain("stay locked");
  });

  test("a cancelled Windows prompt is not reported as a failure", () => {
    expect(unlockFailureMessage("Administrator approval was cancelled.").cancelled).toBe(true);
    expect(unlockFailureMessage(new Error("Windows could not start the administrator window (error 5).")).cancelled).toBe(false);
  });
});
