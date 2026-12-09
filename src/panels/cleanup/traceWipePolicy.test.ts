import { describe, expect, test } from "bun:test";
import { deriveAccess } from "../../lib/rolloutPolicy";
import { DEEP_DFIR_CATEGORIES, STANDARD_CATEGORIES } from "./cleanupCategories";
import { TRACE_WIPE_IDS, withoutHiddenTraceWipes } from "./traceWipePolicy";

const POLICY = {
  values: { HideTraceWipes: { value: true, source: "group" as const } },
  lockedByGroup: ["HideTraceWipes"],
  lockedByFleet: [],
};
const STAFF = deriveAccess(POLICY, { active: false, available: true });
const ADMIN = deriveAccess(POLICY, { active: true, available: true });
const ALL = [...STANDARD_CATEGORIES, ...DEEP_DFIR_CATEGORIES];

describe("HideTraceWipes in System Cleanup", () => {
  test("staff lose every forensic trace category and keep ordinary cleanup", () => {
    const shown = withoutHiddenTraceWipes(ALL, STAFF);
    expect(shown.some((category) => TRACE_WIPE_IDS.has(category.id))).toBe(false);
    expect(DEEP_DFIR_CATEGORIES.every((category) => !shown.includes(category))).toBe(true);
    expect(shown.length > 0).toBe(true);
    expect(shown.length < ALL.length).toBe(true);
  });

  test("an administrator session, or no policy, shows everything", () => {
    expect(withoutHiddenTraceWipes(ALL, ADMIN)).toHaveLength(ALL.length);
    expect(withoutHiddenTraceWipes(ALL, deriveAccess({ values: {}, lockedByGroup: [], lockedByFleet: [] }, { active: false, available: false }))).toHaveLength(ALL.length);
  });
});
