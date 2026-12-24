import { replaceEqualDeep } from "@tanstack/react-query";

/**
 * Returns `previous` itself when `next` holds the same data, otherwise `next`
 * with every unchanged subtree kept at its previous identity. A poll or write
 * that changed nothing then leaves React state untouched.
 */
export function keepUnchanged<T>(previous: T | null | undefined, next: T): T {
  return replaceEqualDeep(previous, next);
}

/** `keepUnchanged` as a state updater: `setState(unchangedOr(fresh))`. */
export function unchangedOr<T>(next: T): (previous: T) => T {
  return (previous) => replaceEqualDeep(previous, next);
}

function isPlainObject(value: unknown): value is Record<string, unknown> {
  return typeof value === "object" && value !== null && !Array.isArray(value);
}

/**
 * False only when merging `patch` into `base` cannot change a value. Objects
 * merge key by key; arrays and scalars replace. Anything uncertain counts as a
 * change, so a caller that skips unchanged writes never drops a real one.
 */
export function patchWouldChange(base: unknown, patch: unknown): boolean {
  if (isPlainObject(patch)) {
    if (!isPlainObject(base)) return true;
    return Object.keys(patch).some((key) => patchWouldChange(base[key], patch[key]));
  }
  return replaceEqualDeep(base, patch) !== base;
}
