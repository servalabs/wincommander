// src/hooks/useSovereigntyScore.ts
//
// ═══════════════════════════════════════════════════════════════════════
// REGISTRY-DRIVEN SCORE — Privacy Score + Cleanup Score
// ═══════════════════════════════════════════════════════════════════════
//
// BEFORE: 90+ lines of hardcoded signal checks with values that conflicted
//         with the registry, the docs, and each other.
// AFTER:  One loop over ALL_TOGGLES. Score values live in the registry,
//         this hook just sums them. Zero manual wiring.
//
// Privacy Score — all users
//   4 categories: telemetry, surface, hardening, capabilities
//   ALL categories scored uniformly from the registry via privacyScore/privacyScoreCategory.
//   Capability toggles use checkedWhen: "Deny" for string comparison against settings.json.
//
// Cleanup Score (100 pts max) — cleanup mode only
//   3 categories: traces, memory, behavior
//   Only persistent toggle states. Never one-shot cleaners.
//
// Both count only toggles the user can see and switch for their persona,
// density, capabilities, modules and licence (see computeToggleScores).

import { useEffect, useMemo, useRef } from "react";
import { useAppState } from "../context/AppContext";
import { ALL_TOGGLES } from "../registry";
import { getToggleAudience, isToggleUsableBy } from "../lib/toggleAudience";
import { computeToggleScores } from "../lib/toggleScore";
import useEntitlements from "./useEntitlements";
import { playSound } from "../utils/sound";
import type { AppSettings } from "../types/settings";
import type { Tier } from "../types/toggles";

export interface CategoryScore {
    score: number;
    max: number;
    label: string;
}

export interface SovereigntyBreakdown {
    telemetry: CategoryScore;
    surface: CategoryScore;
    hardening: CategoryScore;
    capabilities: CategoryScore;
}

export interface CleanupBreakdown {
    traces: CategoryScore;
    memory: CategoryScore;
    behavior: CategoryScore;
}

export interface SovereigntyScore {
    total: number;
    isArmed: boolean;
    color: string;
    breakdown: SovereigntyBreakdown;
    cleanupTotal: number;
    cleanupEnabled: boolean;
    cleanupBreakdown: CleanupBreakdown;
}

const THRESHOLDS = [30, 50, 70, 90];

function getColor(score: number): string {
    if (score >= 90) return "var(--color-success)";
    if (score >= 60) return "var(--color-accent)";
    if (score >= 30) return "var(--color-warning)";
    return "var(--color-danger)";
}

export function useSovereigntyScore(): SovereigntyScore {
    const {
        appSettings,
        loading,
    } = useAppState();

    const lastThresholdRef = useRef<number>(-1);
    const isInitialLoad = useRef(true);

    const isLoading = loading?.hardening || loading?.privacy || loading?.network || loading?.dashboard;
    const { canUse } = useEntitlements();
    // Mounted in the sidebar, title bar and dashboard: recompute only when the
    // settings or licence change, and hand the same result object to memoized
    // children.
    const score = useMemo(() => computeSovereigntyScore(appSettings, canUse), [appSettings, canUse]);
    const { total } = score;

    // Threshold sound — fires once per upward crossing, silent on cold load
    useEffect(() => {
        if (isLoading) return;
        if (isInitialLoad.current) {
            const crossed = THRESHOLDS.filter(t => total >= t);
            lastThresholdRef.current = crossed.length > 0 ? crossed[crossed.length - 1] : -1;
            isInitialLoad.current = false;
            return;
        }
        const crossed = THRESHOLDS.filter(t => total >= t);
        const highest = crossed.length > 0 ? crossed[crossed.length - 1] : -1;
        if (highest > lastThresholdRef.current) {
            lastThresholdRef.current = highest;
            playSound("threshold");
        } else if (highest < lastThresholdRef.current) {
            lastThresholdRef.current = highest;
        }
    }, [total, isLoading]);

    return score;
}

export function computeSovereigntyScore(
    appSettings: AppSettings | null | undefined,
    canUse: (tier: Tier) => boolean,
): SovereigntyScore {
    const audience = getToggleAudience(appSettings, { canUse });
    const {
        total,
        byCategory: privacyByCategory,
        maxByCategory: privacyMaxByCategory,
        cleanupTotal,
        cleanupByCategory,
        cleanupMaxByCategory,
    } = computeToggleScores(appSettings, ALL_TOGGLES, ALL_TOGGLES.filter((t) => isToggleUsableBy(audience, t)));
    const isArmed = total >= 80;
    const cleanupEnabled = appSettings?.app?.privacyCleanEnabled ?? false;

    return {
        total,
        isArmed,
        color: getColor(total),
        breakdown: {
            telemetry:    { score: privacyByCategory.telemetry,    max: privacyMaxByCategory.telemetry,    label: "Core Telemetry" },
            surface:      { score: privacyByCategory.surface,      max: privacyMaxByCategory.surface,      label: "Surface Tracking" },
            hardening:    { score: privacyByCategory.hardening,    max: privacyMaxByCategory.hardening,    label: "Active Hardening" },
            capabilities: { score: privacyByCategory.capabilities, max: privacyMaxByCategory.capabilities, label: "App Capabilities" },
        },
        cleanupTotal,
        cleanupEnabled,
        cleanupBreakdown: {
            traces:   { score: cleanupByCategory.traces,   max: cleanupMaxByCategory.traces,   label: "Execution Traces" },
            memory:   { score: cleanupByCategory.memory,   max: cleanupMaxByCategory.memory,   label: "Memory Artifacts" },
            behavior: { score: cleanupByCategory.behavior, max: cleanupMaxByCategory.behavior, label: "Activity Trail" },
        },
    };
}
