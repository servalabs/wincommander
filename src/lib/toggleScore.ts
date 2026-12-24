import { getByPath, type ToggleDef } from "../types/toggles";

export const PRIVACY_SCORE_CATEGORIES = ["telemetry", "surface", "hardening", "capabilities"] as const;
export const CLEANUP_SCORE_CATEGORIES = ["traces", "memory", "behavior"] as const;
// KT: Keep protection score shy of 100 by product rule.
const MAX_PROTECTION_SCORE = 95;
const MAX_CLEANUP_SCORE = 100;

type Points = Record<string, number>;

export interface ToggleScores {
  total: number;
  byCategory: Points;
  maxByCategory: Points;
  cleanupTotal: number;
  cleanupByCategory: Points;
  cleanupMaxByCategory: Points;
}

function isToggleActive(appSettings: unknown, toggle: Pick<ToggleDef, "currentPath" | "checkedWhen">): boolean {
  const raw = getByPath(appSettings, toggle.currentPath);
  if (toggle.checkedWhen !== undefined) return raw === toggle.checkedWhen;
  return Boolean(raw);
}

function emptyPoints(categories: readonly string[]): Points {
  return Object.fromEntries(categories.map((category) => [category, 0]));
}

function pick(points: Points, categories: readonly string[]): number {
  return categories.reduce((total, category) => total + (points[category] ?? 0), 0);
}

/**
 * The totals are points, capped. A user who can see only part of the registry
 * has their points scaled by registryMax / usableMax, so switching every
 * visible protection on reaches the same score as a full-registry user, and a
 * full-registry user's score is unchanged.
 */
function scaledTotal(points: number, usableMax: number, registryMax: number, cap: number): number {
  if (usableMax <= 0) return 0;
  return Math.min(cap, Math.max(0, Math.round((points * registryMax) / usableMax)));
}

/**
 * Privacy and cleanup scores over `usable` (the toggles this user can see and
 * switch). Hidden or locked toggles count neither as points nor towards the
 * maximum, whatever their Windows state.
 */
export function computeToggleScores(
  appSettings: unknown,
  registry: readonly ToggleDef[],
  usable: readonly ToggleDef[],
): ToggleScores {
  const registryMax = emptyPoints(PRIVACY_SCORE_CATEGORIES);
  const registryCleanupMax = emptyPoints(CLEANUP_SCORE_CATEGORIES);
  for (const toggle of registry) {
    if (toggle.privacyScore && toggle.privacyScoreCategory) {
      registryMax[toggle.privacyScoreCategory] = (registryMax[toggle.privacyScoreCategory] ?? 0) + toggle.privacyScore;
    }
    if (toggle.cleanupScore && toggle.cleanupScoreCategory) {
      registryCleanupMax[toggle.cleanupScoreCategory] = (registryCleanupMax[toggle.cleanupScoreCategory] ?? 0) + toggle.cleanupScore;
    }
  }

  const byCategory = emptyPoints(PRIVACY_SCORE_CATEGORIES);
  const maxByCategory = emptyPoints(PRIVACY_SCORE_CATEGORIES);
  const cleanupByCategory = emptyPoints(CLEANUP_SCORE_CATEGORIES);
  const cleanupMaxByCategory = emptyPoints(CLEANUP_SCORE_CATEGORIES);
  for (const toggle of usable) {
    const active = isToggleActive(appSettings, toggle);
    if (toggle.privacyScore && toggle.privacyScoreCategory) {
      const category = toggle.privacyScoreCategory;
      maxByCategory[category] = (maxByCategory[category] ?? 0) + toggle.privacyScore;
      if (active) byCategory[category] = (byCategory[category] ?? 0) + toggle.privacyScore;
    }
    if (toggle.cleanupScore && toggle.cleanupScoreCategory) {
      const category = toggle.cleanupScoreCategory;
      cleanupMaxByCategory[category] = (cleanupMaxByCategory[category] ?? 0) + toggle.cleanupScore;
      if (active) cleanupByCategory[category] = (cleanupByCategory[category] ?? 0) + toggle.cleanupScore;
    }
  }

  return {
    total: scaledTotal(
      pick(byCategory, PRIVACY_SCORE_CATEGORIES),
      pick(maxByCategory, PRIVACY_SCORE_CATEGORIES),
      pick(registryMax, PRIVACY_SCORE_CATEGORIES),
      MAX_PROTECTION_SCORE,
    ),
    byCategory,
    maxByCategory,
    cleanupTotal: scaledTotal(
      pick(cleanupByCategory, CLEANUP_SCORE_CATEGORIES),
      pick(cleanupMaxByCategory, CLEANUP_SCORE_CATEGORIES),
      pick(registryCleanupMax, CLEANUP_SCORE_CATEGORIES),
      MAX_CLEANUP_SCORE,
    ),
    cleanupByCategory,
    cleanupMaxByCategory,
  };
}
