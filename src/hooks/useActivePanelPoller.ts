// src/hooks/useActivePanelPoller.ts
//
// Active-Panel Polling — only polls data for the panel the user is currently viewing.
// Replaces the old "poll everything always" approach that pinned CPU at 80-90%.
//
// Behavior:
//   1. On panel ENTER: one-shot refresh (Vault only on first unloaded visit)
//   2. While on panel: silent refresh every 10s (Vault every 5s while visible)
//   3. On panel LEAVE: interval is cleared (zero CPU for hidden panels)
//   4. A device change made outside the UI (a Fleet command; see
//      lib/deviceStateRefresh.ts) refreshes the active panel at once; the
//      10s poll stays as the fallback if that event is missed.
//   5. Dashboard special case: refreshLiveMetrics runs every 2s (Rust-native,
//      zero PS spawns) so CPU/RAM gauges stay live.
//
// Panels without auto-poll (apps, cleanup, server-apps, search-files, system-identity):
//   → No interval created. User uses manual refresh button.

import { useEffect, useRef, useCallback } from 'react';
import type { PanelId } from '../types/panels';
import { PANEL_MANIFESTS } from '../types/panels';
import { useAppState } from '../context/AppContext';
import { useLiveMetricsRefresh } from '../context/LiveMetricsContext';
import { getModuleForPanel, isModuleEnabled } from '../types/modules';
import { usePageVisible } from './usePageVisible';
import { onDeviceStateRefresh, refreshWhenIdle } from '../lib/deviceStateRefresh';
import { wasPanelPrioritizedRecently } from '../lib/panelEntryRefresh';

const LIVE_METRICS_INTERVAL = 2_000;  // 2s — Rust sysinfo, <1ms cost
// Drive health is fetched once per app lifetime — smartctl+PS spin up ~1s
// and SMART data doesn't change in seconds. Module-level flag survives
// dashboard remounts (panel switch back & forth) so we don't re-run.
let driveHealthChecked = false;
const PANEL_POLL_INTERVAL = 10_000; // 10s — PS-backed panel data
const MANUAL_REFRESH_PANELS = new Set<PanelId>([
    'apps',
    'cleanup',
    'server-apps',
    'search-files',
    'system-identity',
    'advisor',
    'flows',
]);

type RefreshInFlightRef = { current: boolean };
type RefreshResult = 'ran' | 'skipped';

export function shouldAutoPollPanel(panel: PanelId, refreshKey?: string): boolean {
    return Boolean(refreshKey) && !MANUAL_REFRESH_PANELS.has(panel);
}

export function getAutoPollRefreshKey(panel: PanelId): string | null {
    const refreshKey = PANEL_MANIFESTS.find((m) => m.id === panel)?.refreshKey;
    return shouldAutoPollPanel(panel, refreshKey) ? refreshKey! : null;
}

export function getDashboardPanelRefreshKeys(): string[] {
    const refreshKey = getAutoPollRefreshKey('dashboard');
    return refreshKey ? [refreshKey] : [];
}

export async function runRefreshIfIdle(
    inFlight: RefreshInFlightRef,
    refresh: () => Promise<void> | void,
): Promise<RefreshResult> {
    if (inFlight.current) return 'skipped';
    inFlight.current = true;
    try {
        await refresh();
        return 'ran';
    } finally {
        inFlight.current = false;
    }
}

// Idle only stops the PowerShell-backed panel refresh; the Rust-native live
// gauges are cheap and keep moving. Low-performance mode pauses everything.
export function resolvePollingPause(options: {
    externallyPaused: boolean;
    panelPollsPaused: boolean;
    startupComplete: boolean;
    visible: boolean;
}): { paused: boolean; panelPaused: boolean } {
    const paused = options.externallyPaused || !options.startupComplete || !options.visible;
    return { paused, panelPaused: paused || options.panelPollsPaused };
}

export function useActivePanelPoller({ activePanel, paused: externallyPaused = false, panelPollsPaused = false }: {
    activePanel: PanelId;
    paused?: boolean;
    panelPollsPaused?: boolean;
}) {
    const appState = useAppState();
    const visible = usePageVisible();
    const { paused, panelPaused } = resolvePollingPause({
        externallyPaused,
        panelPollsPaused,
        startupComplete: appState.startupComplete,
        visible,
    });
    const {
        appSettings,
        refreshDriveHealth,
        refreshPrivacy,
        refreshNetwork,
        refreshDashboard,
        refreshHardening,
        refreshMesh,
        refreshProductivity,
        refreshVault,
    } = appState;
    const refreshLiveMetrics = useLiveMetricsRefresh();

    // Track previous panel to fire immediate one-shot on panel change
    const prevPanelRef = useRef<PanelId | null>(null);
    const panelRefreshInFlightRef = useRef(false);
    const vaultInitialReadRef = useRef(false);
    const vaultHasObservationRef = useRef(false);
    vaultHasObservationRef.current = Boolean(appState.encryptionStatus || appState.vaultStatusError);

    // ── Manifest-driven refresh lookup ───────────────────────────────────
    // Instead of a switch-case mapping panel → refresh function, we look up
    // the manifest's refreshKey and grab the function from appState dynamically.
    // Adding a new panel with auto-poll = just set refreshKey in its manifest.
    const getPanelRefresh = useCallback((): (() => Promise<void>) | null => {
        const refreshKey = getAutoPollRefreshKey(activePanel);
        if (!refreshKey) return null;
        // Module gate — if the panel's module is disabled, skip all backend work
        const mod = getModuleForPanel(activePanel);
        if (mod && !isModuleEnabled(appSettings?.app?.modules, mod)) return null;
        const refreshers: Record<string, ((silent?: boolean) => Promise<unknown>) | undefined> = {
            refreshDashboard,
            refreshPrivacy,
            refreshNetwork,
            refreshHardening,
            refreshMesh,
            refreshProductivity,
            refreshVault,
        };
        const fn = refreshers[refreshKey];
        if (typeof fn !== 'function') return null;
        // Most refresh functions accept a `silent` boolean param
        return async () => { await (activePanel === 'vault' ? refreshVault(true, true) : fn(true)); };
    }, [
        activePanel,
        appSettings?.app?.modules,
        refreshDashboard,
        refreshHardening,
        refreshMesh,
        refreshNetwork,
        refreshPrivacy,
        refreshProductivity,
        refreshVault,
    ]);

    // KT: Entering idle-pause should force a fresh one-shot refresh when resuming.
    // Clearing prevPanelRef guarantees panel-entry logic runs again after pause lifts.
    useEffect(() => {
        if (panelPaused) {
            prevPanelRef.current = null;
        }
    }, [panelPaused]);

    // ── Dashboard: Rust-native live metrics at 2s (CPU / RAM / Disk) ─────
    useEffect(() => {
        if (paused) return;
        if (activePanel !== 'dashboard') return;

        // Fire immediately so gauges populate at once without waiting 2s
        refreshLiveMetrics();

        const id = setInterval(() => refreshLiveMetrics(), LIVE_METRICS_INTERVAL);
        return () => clearInterval(id);
    }, [activePanel, refreshLiveMetrics, paused]);

    // ── Dashboard: SMART disk health — once per app lifetime ─────────────
    // Per user feedback: SMART values don't change second-to-second, and the
    // smartctl probe is heavy enough that re-running it on every dashboard
    // remount visibly slowed the panel. Fire once total; re-launch the app
    // to refresh.
    useEffect(() => {
        if (paused) return;
        if (activePanel !== 'dashboard') return;
        if (driveHealthChecked) return;
        // Let the dashboard paint and navigation settle before starting another
        // native hardware process. Leaving the dashboard cancels this pending
        // probe; the next visit gets a fresh idle window.
        const timer = setTimeout(() => {
            driveHealthChecked = true;
            void refreshDriveHealth();
        }, 30_000);
        return () => clearTimeout(timer);
    }, [activePanel, refreshDriveHealth, paused]);

    // ── All panels: PS-backed data at 10s (only the active panel) ──────────
    useEffect(() => {
        if (panelPaused) return;
        const refreshFn = getPanelRefresh();

        // ── One-shot on panel entry ──
        if (prevPanelRef.current !== activePanel) {
            prevPanelRef.current = activePanel;
            // AppProvider owns the once-per-launch hardware refresh. Returning
            // to the dashboard must not start another PowerShell hardware scan.
            // Navigation already refreshed a panel it just prioritized.
            if (refreshFn && activePanel !== 'vault' && !wasPanelPrioritizedRecently(activePanel)) {
                void runRefreshIfIdle(panelRefreshInFlightRef, refreshFn);
            }
        }

        // ── Periodic refresh while panel is active ──
        if (!refreshFn) return;
        if (activePanel === 'vault' && !vaultInitialReadRef.current && document.visibilityState === 'visible') {
            vaultInitialReadRef.current = true;
            if (!vaultHasObservationRef.current) void runRefreshIfIdle(panelRefreshInFlightRef, refreshFn);
        }

        const refreshVisible = () => {
            if (activePanel === 'vault' && document.visibilityState !== 'visible') return;
            void runRefreshIfIdle(panelRefreshInFlightRef, refreshFn);
        };
        const id = setInterval(refreshVisible, activePanel === 'vault' ? 5_000 : PANEL_POLL_INTERVAL);
        return () => clearInterval(id);

    }, [
        activePanel,
        getPanelRefresh,
        panelPaused,
    ]);

    // ── Device changed outside the UI (e.g. a Fleet command applied) ─────
    // Re-read the visible panel now instead of at the next 10s tick. Reads
    // back; the poll above stays as the fallback if the event is missed.
    useEffect(() => {
        if (panelPaused) return;
        const panelRefresh = getPanelRefresh();
        if (!panelRefresh) return;
        // The network refresh skips a read taken within its TTL; a device change
        // must bypass that, as a manual refresh does.
        const refreshFn = activePanel === 'network'
            ? async () => { await refreshNetwork(true, true); }
            : panelRefresh;
        return onDeviceStateRefresh(() => {
            void refreshWhenIdle(() => runRefreshIfIdle(panelRefreshInFlightRef, refreshFn));
        });
    }, [activePanel, getPanelRefresh, panelPaused, refreshNetwork]);
}
