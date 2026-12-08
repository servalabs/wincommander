import { describe, expect, test } from "bun:test";
import {
  automaticFixAllCandidates,
  automaticFixAllFingerprint,
} from "./automaticFixAll";
import type { ScanFinding } from "@/lib/scanFindings";
import type { AppSettings } from "../types/settings";
import { getToggleAudience } from "./toggleAudience";

const finding = (id: string, partial: Partial<ScanFinding> = {}): ScanFinding => ({
  id,
  category: "privacy",
  label: id,
  impact: "",
  severity: "info",
  ...partial,
});

function audienceFor(density: "guided" | "expert") {
  return getToggleAudience({
    app: { persona: "secure", density, capabilities: ["privacy"], modules: { privacy: true, tweaks: true } },
  } as unknown as AppSettings);
}
const expert = audienceFor("expert");

describe("automatic Fix All", () => {
  test("applies only safe, non-ignored recommendations", () => {
    const candidates = automaticFixAllCandidates([
      finding("safe", { safeDefault: true }),
      finding("ignored", { safeDefault: true }),
      finding("manual", { safeDefault: false }),
    ], ["ignored"], expert);

    expect(candidates.map((item) => item.id)).toEqual(["safe"]);
  });

  test("keeps Fix All manual when a person has a drift setting", () => {
    const candidates = automaticFixAllCandidates([
      finding("safe", { safeDefault: true }),
      finding("user-choice", { safeDefault: true, drift: true, targetChecked: true }),
    ], [], expert);

    expect(candidates).toEqual([]);
  });

  test("never runs a safe toggle the user's interface does not show", () => {
    // kernelDmaProtect lives in the Expert-only Security & Apps section.
    const findings = [
      finding("telemetry", { safeDefault: true }),
      finding("kernelDmaProtect", { safeDefault: true }),
      finding("copilotAI", { safeDefault: true }),
      finding("disk-cleanup", { safeDefault: true }),
    ];
    expect(automaticFixAllCandidates(findings, [], audienceFor("guided")).map((item) => item.id))
      .toEqual(["telemetry", "copilotAI", "disk-cleanup"]);
    expect(automaticFixAllCandidates(findings, [], expert).map((item) => item.id))
      .toEqual(["telemetry", "kernelDmaProtect", "copilotAI", "disk-cleanup"]);
  });

  test("a hidden drift finding neither runs nor blocks the visible batch", () => {
    const candidates = automaticFixAllCandidates([
      finding("telemetry", { safeDefault: true }),
      finding("drift:anonymousSam", { safeDefault: true, drift: true, targetChecked: false }),
    ], [], audienceFor("guided"));
    expect(candidates.map((item) => item.id)).toEqual(["telemetry"]);
  });

  test("uses a stable fingerprint regardless of finding order", () => {
    const first = [finding("b"), finding("a", { targetChecked: true })];
    expect(automaticFixAllFingerprint(first)).toBe(
      automaticFixAllFingerprint([...first].reverse()),
    );
  });
});
