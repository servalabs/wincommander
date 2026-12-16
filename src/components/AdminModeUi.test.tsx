// jsdom does not submit native forms and this UI has none: plain buttons only.
import { afterEach, describe, expect, test } from "bun:test";
import { renderToStaticMarkup } from "react-dom/server";
import AdminModeBanner from "./AdminModeBanner";
import AdminUnlockButton from "./AdminUnlockButton";
import UpdatesManagedByIt from "./UpdatesManagedByIt";
import { resetRolloutStore, setRolloutAdmin, setRolloutPolicy } from "../lib/rolloutStore";
import type { EffectivePolicy } from "../types/rollout";

const HIDE_SHRED: EffectivePolicy = {
  values: { HideShred: { value: true, source: "group" } },
  lockedByGroup: ["HideShred"],
  lockedByFleet: [],
};

afterEach(resetRolloutStore);

describe("Unlock as administrator button", () => {
  test("staff on a managed PC see the button with no password field", () => {
    setRolloutPolicy(HIDE_SHRED);
    setRolloutAdmin({ active: false, available: true, idleMinutes: 10 });
    const html = renderToStaticMarkup(<AdminUnlockButton />);
    expect(html).toContain("Unlock as administrator");
    expect(html).not.toContain("<input");
    expect(html).not.toContain("<form");
  });

  test("nothing is shown on an ordinary PC, once unlocked, or when policy turns the mode off", () => {
    setRolloutAdmin({ active: false, available: true });
    expect(renderToStaticMarkup(<AdminUnlockButton />)).toBe("");
    setRolloutPolicy(HIDE_SHRED);
    setRolloutAdmin({ active: true, available: true });
    expect(renderToStaticMarkup(<AdminUnlockButton />)).toBe("");
    setRolloutPolicy({
      values: { ...HIDE_SHRED.values, AdminModeAllowed: { value: false, source: "group" } },
      lockedByGroup: ["HideShred", "AdminModeAllowed"],
      lockedByFleet: [],
    });
    setRolloutAdmin({ active: false, available: true });
    expect(renderToStaticMarkup(<AdminUnlockButton />)).toBe("");
  });
});

describe("administrator banner", () => {
  test("is visible, with Lock again, only while a session runs", () => {
    setRolloutPolicy(HIDE_SHRED);
    setRolloutAdmin({ active: false, available: true });
    expect(renderToStaticMarkup(<AdminModeBanner />)).toBe("");
    setRolloutAdmin({ active: true, available: true, idleMinutes: 10 });
    const html = renderToStaticMarkup(<AdminModeBanner />);
    expect(html).toContain("Administrator mode");
    expect(html).toContain("administrator account");
    expect(html).toContain("Lock again");
  });
});

describe("updates managed by IT", () => {
  test("says so plainly", () => {
    expect(renderToStaticMarkup(<UpdatesManagedByIt />)).toContain("Updates: managed by IT");
  });
});
