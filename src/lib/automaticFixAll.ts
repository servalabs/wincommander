import type { ScanFinding } from "@/lib/scanFindings";
import { isFindingOfferedTo, type ToggleAudience } from "./toggleAudience";

/**
 * Returns the findings that may be applied without a dashboard click.
 *
 * `safeDefault` is the registry's explicit "safe for every user" marker.
 * A drift finding represents a setting the person has already chosen, so one
 * such finding makes the whole batch manual.  That prevents the automatic
 * preference from silently changing a deliberate per-setting choice.
 * A toggle this audience is not offered never runs, even if a stale list
 * still carries it.
 */
export function automaticFixAllCandidates(
  findings: readonly ScanFinding[],
  ignoredFindingIds: readonly string[],
  audience: ToggleAudience,
): ScanFinding[] {
  const ignored = new Set(ignoredFindingIds);
  const visible = findings.filter((finding) => !ignored.has(finding.id) && isFindingOfferedTo(audience, finding.id));

  if (visible.some((finding) => finding.drift)) return [];

  return visible.filter((finding) => finding.safeDefault === true);
}

/** A stable key prevents retry loops when an automatic operation fails. */
export function automaticFixAllFingerprint(findings: readonly ScanFinding[]): string {
  return findings
    .map((finding) => `${finding.id}:${finding.targetChecked ?? ""}`)
    .sort()
    .join("|");
}
