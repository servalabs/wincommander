// Receipt status tiers shared with backend_receipt.rs; the JSON file is the single source.
import contract from "../../src-tauri/commander-free/src/backend_status_contract.json";

export const BACKEND_STATUS_CONTRACT = {
  failed: contract.failed,
  notApplied: contract.notApplied,
  pending: contract.pending,
  succeeded: contract.succeeded,
  observed: contract.observed,
} as const;

const PENDING_STATUSES = new Set<string>(contract.pending);
const UNCONFIRMED_FIX_STATUSES = new Set([...contract.failed, ...contract.notApplied, ...contract.pending]);

/** True when a backend receipt status means the requested change is not in effect yet. */
export function isUnconfirmedFixStatus(status: unknown): boolean {
  return typeof status === "string" && UNCONFIRMED_FIX_STATUSES.has(status);
}

/** True when the change was written but only takes effect after a restart or later step. */
export function isPendingStatus(status: unknown): boolean {
  return typeof status === "string" && PENDING_STATUSES.has(status);
}
