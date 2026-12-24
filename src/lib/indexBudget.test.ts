import { describe, expect, test } from "bun:test";
import {
  DEFAULT_INDEX_BUDGET_BYTES, diskAllowsLimit, effectiveIndexBudget, formatIndexBytes, indexBudgetLabel,
  indexBudgetNotice, indexBudgetOptions, indexCoverageSummary, indexLimitPromptText, indexRaiseLabel, indexRaiseTarget,
  indexedPercent, indexUsageSummary, MIN_INDEX_BUDGET_BYTES, parseCustomIndexLimit,
} from "./indexBudget";
import type { IndexStatus } from "@/types/wincmd-search";

const GIB = 1024 ** 3;
const status = (patch: Partial<IndexStatus> = {}): IndexStatus => ({
  indexed_docs: 1, pending_docs: 0, is_indexing: false, last_error: null,
  index_size_bytes: 120 * 1024 * 1024, max_index_bytes: 2 * GIB, budget_state: "ok", skipped_for_budget: 0, eligible_files: 0,
  ...patch,
});

describe("index budget helpers", () => {
  test("clamps like the backend and treats absent as the default", () => {
    expect(effectiveIndexBudget(undefined)).toBe(DEFAULT_INDEX_BUDGET_BYTES);
    expect(effectiveIndexBudget(0)).toBe(DEFAULT_INDEX_BUDGET_BYTES);
    expect(effectiveIndexBudget(1)).toBe(MIN_INDEX_BUDGET_BYTES);
    expect(effectiveIndexBudget(MIN_INDEX_BUDGET_BYTES - 1)).toBe(MIN_INDEX_BUDGET_BYTES);
  });
  test("has no upper clamp: any size of at least 512 MB is applied as chosen", () => {
    for (const size of [3 * GIB + 1, 13 * GIB, 16 * GIB, 500 * GIB, 10_000 * GIB]) expect(effectiveIndexBudget(size)).toBe(size);
    expect(indexBudgetOptions(13 * GIB)).toEqual([512 * 1024 ** 2, GIB, 2 * GIB, 3 * GIB, 13 * GIB]);
    expect(indexBudgetOptions(2 * GIB)).toEqual([512 * 1024 ** 2, GIB, 2 * GIB, 3 * GIB]);
  });
  test("a raise is relative to the cap in force: 13 GB offers 16 GB, and 16 GB then offers 19 GB", () => {
    expect(indexRaiseTarget(13 * GIB)).toBe(16 * GIB);
    expect(indexRaiseLabel(13 * GIB)).toBe("Raise by 3 GB (to 16 GB)");
    expect(indexRaiseLabel(16 * GIB)).toBe("Raise by 3 GB (to 19 GB)");
    expect(indexRaiseLabel(2 * GIB)).toBe("Raise by 3 GB (to 5 GB)");
  });
  test("a custom size needs at least 512 MB and has no maximum", () => {
    expect(parseCustomIndexLimit("0.5")).toBe(512 * 1024 ** 2);
    expect(parseCustomIndexLimit("0.4")).toBeNull();
    expect(parseCustomIndexLimit("2,5")).toBe(2.5 * GIB);
    expect(parseCustomIndexLimit("250")).toBe(250 * GIB);
    for (const bad of ["", "abc", "-3", "0", "Infinity", "1e400"]) expect(parseCustomIndexLimit(bad)).toBeNull();
  });
  test("free disk space is the only blocker: low space or too little headroom refuses a raise", () => {
    expect(diskAllowsLimit(null, 16 * GIB)).toBe(true);
    expect(diskAllowsLimit(status({ max_index_bytes: 13 * GIB, index_size_bytes: 13 * GIB }), 16 * GIB)).toBe(true);
    expect(diskAllowsLimit(status({ max_index_bytes: 13 * GIB, index_size_bytes: 13 * GIB, disk_headroom_bytes: 4 * GIB }), 16 * GIB)).toBe(true);
    expect(diskAllowsLimit(status({ max_index_bytes: 13 * GIB, index_size_bytes: 13 * GIB, disk_headroom_bytes: 2 * GIB }), 16 * GIB)).toBe(false);
    expect(diskAllowsLimit(status({ budget_state: "low_disk", disk_headroom_bytes: 0 }), 3 * GIB)).toBe(false);
  });
  test("formats usage against the cap and hides it without a budget", () => {
    expect(indexUsageSummary(status())).toBe("120 MB of 2.0 GB");
    expect(indexUsageSummary(status({ max_index_bytes: 0 }))).toBeNull();
    expect(indexUsageSummary(null)).toBeNull();
    expect(formatIndexBytes(2048)).toBe("2 KB");
    expect(indexBudgetLabel(512 * 1024 ** 2)).toBe("512 MB");
    expect(indexBudgetLabel(3 * GIB)).toBe("3 GB");
  });
  test("reports the indexed share and never rounds a partial index up to 100%", () => {
    expect(indexedPercent(status())).toBeNull();
    expect(indexedPercent(status({ eligible_files: 200, skipped_for_budget: 0 }))).toBe(100);
    expect(indexedPercent(status({ eligible_files: 200, skipped_for_budget: 74 }))).toBe(63);
    expect(indexedPercent(status({ eligible_files: 100000, skipped_for_budget: 1 }))).toBe(99);
    expect(indexedPercent(status({ eligible_files: 10, skipped_for_budget: 50 }))).toBe(0);
    expect(indexCoverageSummary(status({ eligible_files: 200, skipped_for_budget: 74 }))).toBe("63% of files searchable inside");
    expect(indexCoverageSummary(status({ eligible_files: 200 }))).toBeNull();
  });
  test("only warns when the index is near or full, and the prompt text states real figures", () => {
    expect(indexBudgetNotice(status())).toBeNull();
    expect(indexBudgetNotice(status({ budget_state: "near" }))).toContain("nearly full");
    expect(indexBudgetNotice(status({ budget_state: "full" }))).toContain("not being added");
    expect(indexBudgetNotice(status({ budget_state: "paused" }), true)).toBeNull();
    expect(indexBudgetNotice(status({ budget_state: "paused" }))).toContain("not being added");
    expect(indexBudgetNotice(null)).toBeNull();
    const text = indexLimitPromptText(status({ budget_state: "paused", index_size_bytes: 1.6 * GIB, eligible_files: 1000, skipped_for_budget: 370 }));
    expect(text).toContain("of its 2.0 GB limit used");
    expect(text).toContain("1.6 GB of its");
    expect(text).toContain("63% of your files are indexed");
    expect(text).toContain("File-name search is not affected");
    expect(text).not.toContain("a little before");
    const low = status({ budget_state: "low_disk", index_size_bytes: 13 * GIB, max_index_bytes: 16 * GIB });
    expect(indexLimitPromptText(low)).toContain("not enough free disk space");
    expect(indexBudgetNotice(low)).toContain("Not enough free disk space");
    expect(indexBudgetNotice(low, true)).toBeNull();
  });
});
