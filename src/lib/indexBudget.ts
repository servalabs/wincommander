// SPDX-License-Identifier: AGPL-3.0-or-later
// Display + validation helpers for the content-index disk budget. The backend
// clamps again (wincmd-search `limits::clamp_max_index_bytes`); these only keep
// the UI honest about what will be applied.

import type { IndexStatus } from "@/types/wincmd-search";

const MIB = 1024 * 1024;
const GIB = 1024 * MIB;

export const MIN_INDEX_BUDGET_BYTES = 512 * MIB;
export const DEFAULT_INDEX_BUDGET_BYTES = 2 * GIB;
/** Largest budget available without approving a raise in the "index is full" prompt. */
export const MAX_INDEX_BUDGET_BYTES = 3 * GIB;
/** Mirrors `limits::ABSOLUTE_MAX_INDEX_BYTES`: nothing above this is ever applied. */
export const ABSOLUTE_MAX_INDEX_BUDGET_BYTES = 10 * GIB;
/** Sizes the prompt offers; picking one is the explicit approval that lifts the ceiling. */
export const INDEX_RAISE_STEPS: readonly number[] = [3 * GIB, 5 * GIB, 10 * GIB];

const BASE_OPTIONS: readonly number[] = [512 * MIB, GIB, 2 * GIB, 3 * GIB];

/** Highest budget in force: 3 GiB unless the user approved a higher step. */
export function effectiveIndexCeiling(approved?: number | null): number {
  if (!approved || approved <= MAX_INDEX_BUDGET_BYTES) return MAX_INDEX_BUDGET_BYTES;
  return Math.min(ABSOLUTE_MAX_INDEX_BUDGET_BYTES, approved);
}

/** Same rule as the backend: 0/absent = default, otherwise 512 MiB up to the ceiling. */
export function effectiveIndexBudget(configured?: number | null, approvedCeiling?: number | null): number {
  if (!configured || configured <= 0) return DEFAULT_INDEX_BUDGET_BYTES;
  return Math.min(effectiveIndexCeiling(approvedCeiling), Math.max(MIN_INDEX_BUDGET_BYTES, configured));
}

/** Choices for the settings select: the base sizes plus steps already approved. */
export function indexBudgetOptions(current: number, approvedCeiling?: number | null): number[] {
  const ceiling = effectiveIndexCeiling(approvedCeiling);
  const options = new Set<number>([...BASE_OPTIONS, ...INDEX_RAISE_STEPS.filter((step) => step <= ceiling), current]);
  return [...options].sort((a, b) => a - b);
}

/** Raise steps larger than the current limit, for the prompt. */
export function indexRaiseSteps(cap: number): number[] {
  return INDEX_RAISE_STEPS.filter((step) => step > cap);
}

export function formatIndexBytes(bytes: number): string {
  if (bytes >= GIB) return `${(bytes / GIB).toFixed(bytes >= 10 * GIB ? 0 : 1)} GB`;
  if (bytes >= MIB) return `${Math.round(bytes / MIB)} MB`;
  return `${Math.max(0, Math.round(bytes / 1024))} KB`;
}

export function indexBudgetLabel(bytes: number): string {
  return bytes % GIB === 0 ? `${bytes / GIB} GB` : `${Math.round(bytes / MIB)} MB`;
}

/** "120 MB of 2 GB", or null when the backend reports no budget. */
export function indexUsageSummary(status: IndexStatus | null): string | null {
  if (!status || !status.max_index_bytes) return null;
  return `${formatIndexBytes(status.index_size_bytes)} of ${formatIndexBytes(status.max_index_bytes)}`;
}

/** Share of crawled files that can be searched by content; null until a crawl has counted them. */
export function indexedPercent(status: IndexStatus | null): number | null {
  if (!status || !status.eligible_files) return null;
  const skipped = Math.min(status.skipped_for_budget, status.eligible_files);
  const percent = Math.floor((100 * (status.eligible_files - skipped)) / status.eligible_files);
  return skipped > 0 ? Math.min(percent, 99) : percent;
}

/** "63% of files searchable inside", only while some files are left out. */
export function indexCoverageSummary(status: IndexStatus | null): string | null {
  const percent = indexedPercent(status);
  return percent !== null && status && status.skipped_for_budget > 0 ? `${percent}% of files searchable inside` : null;
}

/** Text for a near-full or full index; null while there is room or the prompt is showing. */
const FULL_NOTICE =
  "Index is full: new files are not being added, so search inside files is partial. File-name search is not affected by this limit. Raise the size limit or choose fewer folders.";

export function indexBudgetNotice(status: IndexStatus | null, promptShown = false): string | null {
  switch (status?.budget_state) {
    case "near":
      return "Index is nearly full. Space is being reclaimed; new files stop being added when it fills.";
    case "paused":
      // Until the user decides, the prompt carries the message; without it the notice must not go silent.
      return promptShown ? null : FULL_NOTICE;
    case "full":
      return FULL_NOTICE;
    default:
      return null;
  }
}

/** The question asked when the index fills up. Never claims more than the figures show. */
export function indexLimitPromptText(status: IndexStatus): string {
  const percent = indexedPercent(status);
  const share = percent === null ? "" : ` ${percent}% of your files are indexed.`;
  return `Search index is full: ${formatIndexBytes(status.index_size_bytes)} of its ${formatIndexBytes(status.max_index_bytes)} limit used (some space is kept free for upkeep, so new files stop a little before the limit).${share} New files are not being added, so searching inside files is partial. File-name search is not affected by this limit.`;
}
