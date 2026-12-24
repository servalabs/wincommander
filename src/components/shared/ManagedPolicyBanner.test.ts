import { describe, expect, test } from "bun:test";
import { bannerPolicy, describeActivePolicies, type ManagedPolicy } from "./ManagedPolicyBanner";

function policy(values: ManagedPolicy["values"], invalid?: string[]): ManagedPolicy {
  return { managed: true, source: "HKLM\\SOFTWARE\\Policies\\ServaLabs\\WinCommander", values, invalid };
}

describe("describeActivePolicies", () => {
  test("lists enforced flags and the DNS text", () => {
    const lines = describeActivePolicies(
      policy({ LockTelemetryOff: true, RequireStartupPin: false, ForceSecureDNS: "https://dns.example/q" }),
    );
    expect(lines).toContain("Telemetry setting locked");
    expect(lines).toContain("Startup PIN required (off)");
    expect(lines).toContain("DNS settings managed by your organisation: https://dns.example/q");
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
      "Telemetry setting locked",
    ]);
  });
});

describe("bannerPolicy (the merged policy, not the Group Policy key alone)", () => {
  const effective = (entries: Record<string, [boolean | string | number, "group" | "fleet"]>) => ({
    values: Object.fromEntries(Object.entries(entries).map(([name, [value, source]]) => [name, { value, source }])),
    lockedByGroup: [], lockedByFleet: [],
  });

  test("a Fleet-set banner text and DNS lock show on a PC Group Policy never touched", () => {
    const shown = bannerPolicy(effective({ ManagedBannerText: ["Call 0123", "fleet"], ForceSecureDNS: ["https://dns.example/q", "fleet"] }));
    expect(shown.managed).toBe(true);
    expect(shown.source).toBe("Fleet");
    expect(shown.values.ManagedBannerText).toBe("Call 0123");
    expect(describeActivePolicies(shown)).toEqual(["DNS settings managed by your organisation: https://dns.example/q"]);
  });

  test("both layers: source says so; invalid Group Policy names still count as managed", () => {
    expect(bannerPolicy(effective({ HideShred: [true, "group"], LockTelemetryOff: [true, "fleet"] })).source).toBe("Group Policy and Fleet");
    const onlyInvalid = bannerPolicy(effective({}), ["RequireStartupPin"]);
    expect(onlyInvalid.managed).toBe(true);
    expect(describeActivePolicies(onlyInvalid)).toEqual(["Startup PIN required: invalid value, not enforced (blocks Fleet)"]);
  });

  test("negative control: no policy, nothing shown", () => {
    const none = bannerPolicy(effective({}));
    expect(none.managed).toBe(false);
    expect(none.source).toBe("");
  });
});
