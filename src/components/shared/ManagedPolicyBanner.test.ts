import { describe, expect, test } from "bun:test";
import { describeActivePolicies, type ManagedPolicy } from "./ManagedPolicyBanner";

function policy(values: ManagedPolicy["values"], invalid?: string[]): ManagedPolicy {
  return { managed: true, source: "HKLM\\SOFTWARE\\Policies\\ServaLabs\\WinCommander", values, invalid };
}

describe("describeActivePolicies", () => {
  test("lists enforced flags and the DNS text", () => {
    const lines = describeActivePolicies(
      policy({ LockTelemetryOff: true, RequireStartupPin: false, ForceSecureDNS: "https://dns.example/q" }),
    );
    expect(lines).toContain("Telemetry settings locked off");
    expect(lines).toContain("Startup PIN required (off)");
    expect(lines).toContain("Secure DNS enforced: https://dns.example/q");
  });

  test("a flag Group Policy wrote with the wrong type is never shown as enforced", () => {
    // The backend moves it from values to invalid (RequireStartupPin = REG_SZ "yes").
    const lines = describeActivePolicies(policy({}, ["RequireStartupPin"]));
    expect(lines).toEqual(["Startup PIN required: invalid value, not enforced (blocks Fleet)"]);
    expect(lines.join("\n")).not.toContain("yes");
  });

  test("an invalid name without a label is still reported, by its registry name", () => {
    expect(describeActivePolicies(policy({}, ["HideShred"]))).toEqual([
      "HideShred: invalid value, not enforced (blocks Fleet)",
    ]);
  });

  test("an older backend without the invalid list behaves as before", () => {
    expect(describeActivePolicies({ managed: true, source: "x", values: { LockTelemetryOff: true } })).toEqual([
      "Telemetry settings locked off",
    ]);
  });
});
