import { FORENSIC_SCHEDULE_ALLOWED_IDS } from "./forensicSchedulePolicy";
import { DEEP_DFIR_CATEGORIES } from "./cleanupCategories";
import { isCleanupCategoryHidden, type RolloutAccess } from "../../lib/rolloutPolicy";
import type { CleanupCategory } from "./cleanupCategories";

/** What policy `HideTraceWipes` means in Cleanup: the forensic trace categories and their schedules. */
export const TRACE_WIPE_IDS: ReadonlySet<string> = new Set([
  ...DEEP_DFIR_CATEGORIES.map((category) => category.id),
  ...FORENSIC_SCHEDULE_ALLOWED_IDS,
]);

export function withoutHiddenTraceWipes<T extends Pick<CleanupCategory, "id">>(
  categories: readonly T[],
  access: RolloutAccess,
): T[] {
  return categories.filter((category) => !isCleanupCategoryHidden(category.id, TRACE_WIPE_IDS, access));
}
