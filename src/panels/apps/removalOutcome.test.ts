import { describe, expect, test } from "bun:test";
import { resolveRemovalOutcome } from "./removalOutcome";

describe("Windows extra removal outcome", () => {
  test("a reported success while Edge is still present is a failure and keeps the button", () => {
    const outcome = resolveRemovalOutcome("Edge", null, true);
    expect(outcome.stillInstalled).toBe(true);
    expect(outcome.confirmedRemoved).toBe(false);
    expect(outcome.failureMessage).toBe("Edge removal finished, but Windows still reports Edge as installed.");
  });

  test("the backend's failure reason reaches the user instead of a generic message", () => {
    const outcome = resolveRemovalOutcome("Edge", "Microsoft Edge is still installed: the Edge uninstaller exited with code 93.", true);
    expect(outcome.failureMessage).toBe("Could not remove Edge: Microsoft Edge is still installed: the Edge uninstaller exited with code 93.");
    expect(outcome.confirmedRemoved).toBe(false);
  });

  test("an error after Edge actually disappeared is reported as removed", () => {
    const outcome = resolveRemovalOutcome("Edge", "Command timed out", false);
    expect(outcome).toEqual({ stillInstalled: false, confirmedRemoved: true, failureMessage: null });
  });

  test("a failed presence probe never turns a backend failure into a removal", () => {
    const outcome = resolveRemovalOutcome("OneDrive", "Access denied", null);
    expect(outcome.stillInstalled).toBe(true);
    expect(outcome.confirmedRemoved).toBe(false);
  });

  test("a failed presence probe after a verified backend removal is a removal", () => {
    expect(resolveRemovalOutcome("Teams", null, null)).toEqual({ stillInstalled: false, confirmedRemoved: true, failureMessage: null });
  });
});
