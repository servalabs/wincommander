export const SCRAMBLE_TICK_MS = 60;

// The brand resolves inside one fixed budget whatever its length, so a long
// custom company name cannot stretch the launch.
const SCRAMBLE_BUDGET_MS = 600;
const RESOLVED_BRAND_HOLD_MS = 240;
const REDUCED_MOTION_SPLASH_MS = 150;

export const SCRAMBLE_TICKS = Math.ceil(SCRAMBLE_BUDGET_MS / SCRAMBLE_TICK_MS);

/** Characters of the brand shown resolved after `tick` scramble ticks. */
export function resolvedBrandCharacters(labelLength: number, tick: number): number {
    if (labelLength <= 0 || tick <= 0) return 0;
    if (tick >= SCRAMBLE_TICKS) return labelLength;
    return Math.floor((labelLength * tick) / SCRAMBLE_TICKS);
}

/** Shortest time the splash stays up after the window becomes visible. */
export function minimumSplashMs(reducedMotion: boolean): number {
    return reducedMotion ? REDUCED_MOTION_SPLASH_MS : SCRAMBLE_BUDGET_MS + RESOLVED_BRAND_HOLD_MS;
}
