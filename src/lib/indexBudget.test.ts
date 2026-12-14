import { describe, expect, test } from "bun:test";
import {
  DEFAULT_INDEX_BUDGET_BYTES, effectiveIndexBudget, effectiveIndexCeiling, formatIndexBytes, indexBudgetLabel,
  indexBudgetNotice, indexBudgetOptions, indexCoverageSummary, indexLimitPromptText, indexRaiseSteps,
  indexedPercent, indexUsageSummary, MAX_INDEX_BUDGET_BYTES, MIN_INDEX_BUDGET_BYTES,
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
    expect(effectiveIndexBudget(10 * GIB)).toBe(MAX_INDEX_BUDGET_BYTES);
  });
  test("a budget above 3 GB needs an approved ceiling and never passes 10 GB", () => {
    expect(effectiveIndexCeiling(0)).toBe(3 * GIB);
    expect(effectiveIndexBudget(5 * GIB, 5 * GIB)).toBe(5 * GIB);
    expect(effectiveIndexBudget(10 * GIB, 5 * GIB)).toBe(5 * GIB);
    expect(effectiveIndexBudget(50 * GIB, 50 * GIB)).toBe(10 * GIB);
  });
  test("settings choices include only approved steps and the current value", () => {
    expect(indexBudgetOptions(2 * GIB)).toEqual([512 * 1024 ** 2, GIB, 2 * GIB, 3 * GIB]);
    expect(indexBudgetOptions(5 * GIB, 5 * GIB)).toEqual([512 * 1024 ** 2, GIB, 2 * GIB, 3 * GIB, 5 * GIB]);
    expect(indexRaiseSteps(2 * GIB)).toEqual([3 * GIB, 5 * GIB, 10 * GIB]);
    expect(indexRaiseSteps(5 * GIB)).toEqual([10 * GIB]);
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
  });
});
