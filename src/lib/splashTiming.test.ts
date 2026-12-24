import { describe, expect, test } from "bun:test";
import { SCRAMBLE_TICK_MS, SCRAMBLE_TICKS, minimumSplashMs, resolvedBrandCharacters } from "./splashTiming";

describe("splash timing", () => {
    test("a long custom brand does not lengthen the launch", () => {
        const shortBrand = "SERVALABS".length;
        const longBrand = "A VERY LONG CUSTOM COMPANY NAME LIMITED".length;
        expect(resolvedBrandCharacters(shortBrand, SCRAMBLE_TICKS)).toBe(shortBrand);
        expect(resolvedBrandCharacters(longBrand, SCRAMBLE_TICKS)).toBe(longBrand);
        expect(1000).toBeGreaterThan(minimumSplashMs(false));
    });

    test("the brand is fully resolved before the splash may complete", () => {
        expect(minimumSplashMs(false)).toBeGreaterThan(SCRAMBLE_TICKS * SCRAMBLE_TICK_MS);
    });

    test("letters resolve left to right without skipping back", () => {
        let previous = 0;
        for (let tick = 0; tick <= SCRAMBLE_TICKS + 2; tick += 1) {
            const resolved = resolvedBrandCharacters(9, tick);
            expect(resolved).toBeGreaterThanOrEqual(previous);
            expect(9).toBeGreaterThanOrEqual(resolved);
            previous = resolved;
        }
        expect(resolvedBrandCharacters(9, 0)).toBe(0);
        expect(resolvedBrandCharacters(0, 5)).toBe(0);
    });

    test("reduced motion keeps only a short floor", () => {
        expect(minimumSplashMs(false)).toBeGreaterThan(minimumSplashMs(true));
        expect(minimumSplashMs(true)).toBeGreaterThan(0);
    });
});
