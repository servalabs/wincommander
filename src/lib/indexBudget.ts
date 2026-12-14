// SPDX-License-Identifier: AGPL-3.0-or-later
// Display + validation helpers for the content-index disk budget. The backend
// clamps again (wincmd-search `limits::clamp_max_index_bytes`); these only keep
// the UI honest about what will be applied. There is no maximum: the user is
// asked at every cap hit, and free disk space is the only hard blocker.

import type { IndexStatus } from "@/types/wincmd-search";

const MIB = 1024 * 1024;
const GIB = 1024 * MIB;

export const MIN_INDEX_BUDGET_BYTES = 512 * MIB;
export const DEFAULT_INDEX_BUDGET_BYTES = 2 * GIB;
/** One step of "Raise by 3 GB": relative to the cap in force, so every hit asks again. */
export const INDEX_RAISE_STEP_BYTES = 3 * GIB;

const BASE_OPTIONS: readonly number[] = [512 * MIB, GIB, 2 * GIB, 3 * GIB];

/** Same rule as the backend: 0/absent = default, otherwise at least 512 MiB, no upper bound. */
export function effectiveIndexBudget(configured?: number | null): number {
  if (!configured || configured <= 0) return DEFAULT_INDEX_BUDGET_BYTES;
  return Math.max(MIN_INDEX_BUDGET_BYTES, configured);
}

/** Choices for the settings select: the base sizes plus whatever is in force. */
export function indexBudgetOptions(current: number): number[] {
  return [...new Set<number>([...BASE_OPTIONS, current])].sort((a, b) => a - b);
}

/** The cap after "Raise by 3 GB" from `cap` (13 GB gives 16 GB). */
export function indexRaiseTarget(cap: number): number {
  return cap + INDEX_RAISE_STEP_BYTES;
}

export function indexRaiseLabel(cap: number): string {
  return `Raise by ${indexBudgetLabel(INDEX_RAISE_STEP_BYTES)} (to ${indexBudgetLabel(indexRaiseTarget(cap))})`;
}

/** Disk space beyond the free-space reserve (largest of 5 GiB and 5% of the volume) is all a raise can use. */
export function diskAllowsLimit(status: IndexStatus | null, limit: number): boolean {
  if (!status) return true;
  if (status.budget_state === "low_disk") return false;
  const room = status.disk_headroom_bytes;
  return room == null || Math.max(0, limit - status.index_size_bytes) <= room;
}

/** A custom size in GB from the settings field: any value of at least 512 MB, no maximum; null when invalid. */
export function parseCustomIndexLimit(gigabytes: string): number | null {
  const value = Number(gigabytes.trim().replace(",", "."));
  if (!Number.isFinite(value) || value <= 0) return null;
  const bytes = Math.round(value * GIB);
  return bytes >= MIN_INDEX_BUDGET_BYTES && Number.isSafeInteger(bytes) ? bytes : null;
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

const FULL_NOTICE =
  "Index is full: new files are not being added, so search inside files is partial. File-name search is not affected by this limit. Raise the size limit or choose fewer folders.";
const LOW_DISK_NOTICE =
  "Not enough free disk space: new files are not being added, so search inside files is partial. File-name search is not affected. Free up disk space or choose fewer folders.";

/** Text for a near-full or full index; null while there is room or the prompt is showing. */
export function indexBudgetNotice(status: IndexStatus | null, promptShown = false): string | null {
  switch (status?.budget_state) {
    case "near":
      return "Index is nearly full. Space is being reclaimed; new files stop being added when it reaches the limit.";
    case "paused":
      // Until the user decides, the prompt carries the message; without it the notice must not go silent.
      return promptShown ? null : FULL_NOTICE;
    case "full":
      return FULL_NOTICE;
    case "low_disk":
      return promptShown ? null : LOW_DISK_NOTICE;
    default:
      return null;
  }
}

/** The question asked each time the index reaches its cap. Never claims more than the figures show. */
export function indexLimitPromptText(status: IndexStatus): string {
  const percent = indexedPercent(status);
  const share = percent === null ? "" : ` ${percent}% of your files are indexed.`;
  const used = `${formatIndexBytes(status.index_size_bytes)} of its ${formatIndexBytes(status.max_index_bytes)} limit used`;
  if (status.budget_state === "low_disk") {
    return `Search index paused: not enough free disk space (${used}).${share} New files are not being added, so searching inside files is partial. File-name search is not affected. Free up disk space to continue.`;
  }
  return `Search index is full: ${used}.${share} New files are not being added, so searching inside files is partial. File-name search is not affected by this limit.`;
}
