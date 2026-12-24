import { describe, expect, test } from "bun:test";
import { visibleCompactRows } from "./SearchResultContextMenu";

const ids = (rows: ReturnType<typeof visibleCompactRows>) => rows.flat().map((action) => action.id);

describe("search result menu and policy-hidden Shred", () => {
  test("Shred is offered when policy does not hide it", () => {
    expect(ids(visibleCompactRows(true))).toContain("shred");
  });

  test("Shred is not offered when policy hides it, and Delete stays", () => {
    const rows = visibleCompactRows(false);
    expect(ids(rows)).not.toContain("shred");
    expect(ids(rows)).toContain("delete");
    expect(rows.every((row) => row.length > 0)).toBe(true);
  });
});
