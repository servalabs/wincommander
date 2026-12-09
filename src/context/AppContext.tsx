import React, { createContext, useContext, useState, useCallback, useEffect, useRef, useMemo } from 'react';
import { invoke } from '@tauri-apps/api/core';
import { useQueryClient } from '@tanstack/react-query';
import { keepUnchanged, patchWouldChange, unchangedOr } from '../lib/stableState';
import { useAuthMode } from './AuthModeContext';
import useVaultDriveLetters from '../hooks/useVaultDriveLetters';
import { DECOY_APP_SETTINGS, DECOY_INVENTORY } from '../lib/decoyFakeData';
import { settingsKeys } from '../lib/settingsQueryPolicy';
import { enqueueSettingsWrite } from '../lib/settingsWriteQueue';
import { SettingsWriteContext, type SettingsUpdater, type SettingsWriter } from './SettingsWriteContext';
import useBackend, {
    SystemInfo,
    DriveSmartHealthResult,
    HardeningStatus,
    AppPrivacyCapabilitiesStatus,
    EncryptionStatus,
    MeshVPNStatus,
    DefenderStatus,
    UpdateStatus,
    BlocklistStatus,
    DNSStatus,
    executeBackendCommand
} from '../hooks/useBackend';
import type { AppSettings, SettingsPatch, AppInventorySnapshot } from '../types/settings';
import type { DependencyInfo } from '../hooks/useDependencies';
import { _getOperationHandlers } from './TaskStatusContext';
import { getStartupStaggerStep } from '../lib/performancePolicy';
import { isAppInventoryRefreshDue } from '../lib/appInventoryStartup';
import { waitForSoftTimeout } from '../lib/softTimeout';
import { applyStaffProfile } from '../lib/rolloutPolicy';
import { useRolloutAccess } from '../lib/rolloutStore';
import { joinInventoryScan, verifySavedInventory } from '../lib/appInventoryScanResult';
import { continueStartupSettingsHydration, getStartupSettingsRecoveryMessage, normalizeModulesConfig, normalizeStartupSettings, readPersonalSettingsStatus, type PersonalSettingsStatus } from '../lib/startupHydration';
import { canRunStartupJob, type StartupEligibility } from '../lib/startupJobPolicy';
import { createStartupCoordinator, type StartupCoordinator, type StartupJob, type StartupJobResult } from '../services/startupCoordinator';
import { createStartupProbeStore } from '../services/startupProbeStore';
import { useLicenseQuery } from '../hooks/queries/useLicenseQuery';
import { createTauriStartupReporter } from '../events/startup';
import { reportStartupPhase } from '../hooks/startupTrace';
import { recoverSettingsWrite, runSharedSettingsRecoveryRead } from '../lib/settingsWriteRecovery';
import { preserveDashboardPolicyUnknowns } from '../lib/dashboardPolicyObservation';
import { getStartupSettingsFailureMessage } from '../lib/startupSettingsFailure';
import { getPackageUpdateInventorySnapshot, runPackageUpdateInventoryCheck, setPackageUpdateCatalogInventoryFresh } from '../lib/packageUpdateInventoryStore';
import { releasePackageOperation, waitForPackageOperation } from '../lib/packageOperationLock';
import { createVaultStatusRefresh, vaultInventoryFailureMessage } from '../lib/vaultStatusRefresh';
import { FLEET_VAULTS_CHANGED_EVENT } from '../lib/vaultChangeEvents';

interface AppState {
    systemInfo: SystemInfo | null;
    meshInstalled: boolean | null;
    meshStatus: MeshVPNStatus | null;
    defenderStatus: DefenderStatus | null;
    updateStatus: UpdateStatus | null;
    networkBlocklistStatus: BlocklistStatus | null;
    networkDnsStatus: DNSStatus | null;
    encryptionStatus: EncryptionStatus | null;
    vaultStatusError: string | null;
    vaultManualRefreshing: boolean;
    productivityStatus: { installed?: boolean; running: boolean; details: { server: boolean; input: boolean; active: boolean } } | null;

    // App Inventory — persisted snapshot from settings.json → current.apps.inventory
    appInventory: AppInventorySnapshot | null;

    // Unified Settings
    appSettings: AppSettings | null;
    personalSettingsStatus: PersonalSettingsStatus | null;
    /** Accepts a plain patch, or an updater `(latest) => patch` resolved at this
     *  write's turn in the serialized queue. Use the updater form when the patch
     *  is derived from shared array/collection state (e.g. lockedPanelIds,
     *  borrowedHidden) — the backend replaces arrays wholesale rather than
     *  deep-merging them, so computing the next value from a stale render
     *  closure can silently clobber another toggle's just-written change. */
    patchAppSettings: (patch: SettingsPatch | ((latest: AppSettings | null) => SettingsPatch)) => Promise<void>;
    /** Re-read settings.json from Rust. Lightweight (~1ms). Use after bulk
     *  backend operations (e.g. Fix Everything) so the radar auto-updates. */
    refreshSettings: () => Promise<void>;
    /** Re-check a temporary per-account settings service session. This reads
     *  only an authoritative service record; it never retries a cached patch. */
    retryPersonalSettingsRecovery: () => Promise<void>;

    // Dependency status — from centralized dependency module
    dependencyStatus: DependencyInfo[] | null;
    /** Seconds since the last full engine probe. 0 = just probed; null = not yet loaded. */
    depCacheAge: number | null;
    /** Force a fresh engine probe, bypassing the 12-hour file cache. */
    forceRefreshDeps: () => Promise<void>;

    // Status flags
    loading: {
        system: boolean;
        hardening: boolean;
        privacy: boolean;
        network: boolean;
        apps: boolean;
        mesh: boolean;
        dashboard: boolean;
        vault: boolean;
    };

    startupComplete: boolean;
    startupError: string | null;
    retryStartup: () => void;
    /** Whether startup surfaces cached settings, a fresh probe, or stale data. */
    startupDataState: 'loading' | 'waiting' | 'cached' | 'refreshing' | 'ready' | 'stale';

    // Actions
    refreshAll: () => Promise<void>;
    refreshSystem: (silent?: boolean) => Promise<void>;
    refreshHardening: () => Promise<void>;
    refreshPrivacy: (silent?: boolean) => Promise<void>;
    refreshDashboard: (silent?: boolean) => Promise<void>;
    refreshNetwork: (silent?: boolean, force?: boolean) => Promise<void>;
    refreshMesh: (silent?: boolean) => Promise<void>;
    /** Optimistically flip the cached "is mesh installed?" flag without
     *  waiting for a fresh probe round-trip. Used right after the mesh
     *  installer reports success — the subsequent refreshMesh probe can
     *  race with the OS still registering tailscale.exe and report
     *  "not installed", which makes the UI flash "NOT DETECTED" at the
     *  exact moment the task popup says "INSTALLED". */
    markMeshInstalled: (installed: boolean) => void;
    refreshBranding: () => Promise<void>;
    refreshVault: (silent?: boolean, background?: boolean) => Promise<EncryptionStatus | null>;
    refreshProductivity: (silent?: boolean) => Promise<void>;
    /** Run the unified app inventory scan (Get-AppInventory).
     * Auto-persists to settings.json → current.apps.inventory.
     * Called when the startup cache is stale and after install/upgrade/uninstall. */
    runAppInventoryScan: (silent?: boolean, requireVerified?: boolean) => Promise<void>;
    /** Wait until the underlying native Get-AppInventory call actually drains. */
    waitForAppInventoryScan: () => Promise<void>;
    /** Refresh dependency status (Get-DependencyStatus). Called on startup. */
    refreshDependencies: (silent?: boolean) => Promise<void>;
    /** Refresh SMART health for visible logical drives using smartctl CLI. */
    refreshDriveHealth: () => Promise<void>;
    runStartupJob: <T>(job: StartupJob<T>) => Promise<StartupJobResult<T>>;
}

const AppContext = createContext<AppState | null>(null);

// Module-level cache for the once-per-lifetime SMART probe — survives any
// setSystemInfo call that replaces `disks` (notably initializeApp's
// Get-StartupStatus result, which doesn't include SMART data). Lookup keys
// are normalised drive letters ("C:", "D:"). Updated by refreshDriveHealth
// and read by every setSystemInfo merge below.
const smartHealthCache: Record<string, number | null> = {};

// True once seedFromCachedSettings has seeded systemInfo from a populated
// current.device.* cache. Drives the lazy Get-SystemInfo refresh delay: when
// the cache is warm (normal launch) we defer 15s; on a cold first run (no
// cache) we fetch quickly so CPU-model/GPU/hostname labels don't sit blank.
let deviceCacheWarm = false;

// Module-level timestamp of the last successful network (DNS + blocklist) probe.
// Used by refreshNetwork to skip redundant DNS + blocklist probes while the
// Network panel is active. A `force` argument (manual refresh / post-mutation
// callers) bypasses this guard.
const NETWORK_TTL_MS = 300_000; // 5 min
let lastNetworkFetch = 0;
const APP_INVENTORY_SOFT_TIMEOUT_MS = 45_000;

// Recursively strip null/undefined leaves from a probe patch object.
// When a probe script doesn't detect a setting it returns null/undefined.
// Writing null via patch_settings_cmd would OVERWRITE a valid `true` set by
// another probe (merge_json replaces any value with null). Stripping null
// leaves from the patch instead causes merge_json to SKIP the field —
// preserving whatever the authoritative probe (settings-bridge.ps1) wrote.
function stripNullLeaves(obj: unknown): Record<string, unknown> | undefined {
    if (obj === null || obj === undefined || typeof obj !== 'object' || Array.isArray(obj)) return undefined;
    const result: Record<string, unknown> = {};
    for (const [key, val] of Object.entries(obj as Record<string, unknown>)) {
        if (val === null || val === undefined) continue;
        if (typeof val === 'object' && !Array.isArray(val)) {
            const nested = stripNullLeaves(val);
            if (nested !== undefined) result[key] = nested;
        } else {
            result[key] = val;
        }
    }
    return Object.keys(result).length > 0 ? result : undefined;
}

export const AppProvider: React.FC<{ children: React.ReactNode }> = ({ children }) => {
    const { mode: authMode } = useAuthMode();
    const authModeRef = useRef(authMode);
    authModeRef.current = authMode;
    const isDecoyMode = useCallback(() => authModeRef.current === 'decoy', []);
    useVaultDriveLetters(true);
    const { data: startupLicense } = useLicenseQuery();
    const startupCoordinatorRef = useRef<StartupCoordinator | null>(null);
    const settingsReadStoreRef = useRef(createStartupProbeStore<AppSettings>());
    const settingsRecoveryMessageRef = useRef<string | null>(null);
    const settingsFailureMessageRef = useRef<string | null>(null);
    const systemProbeStoreRef = useRef(createStartupProbeStore<unknown>());
    const startupStatusStoreRef = useRef(createStartupProbeStore<unknown>());
    const packageUpdateStartupRequestedRef = useRef(false);
    const {
        getSystemInfo,
        getDriveSmartHealth,
        getStartupStatus,
        getMeshVPNStatus,
        getDefenderStatus,
        getUpdateStatus,
        getBlocklistStatus,
        getDNSStatus,
        getAppBranding,
        getEncryptedVolumeStatus,
        getProductivityStatus,
        getAppInventory,
        packageUpdatesInventory,
    } = useBackend();
    if (!startupCoordinatorRef.current) {
        startupCoordinatorRef.current = createStartupCoordinator({
            reportToNative: createTauriStartupReporter((command, args) => invoke(command, args)),
        });
    }
    const runStartupJob = useCallback(<T,>(job: StartupJob<T>) => startupCoordinatorRef.current!.run(job), []);

    // Data State
    const [systemInfo, setSystemInfo] = useState<SystemInfo | null>(null);
    const [meshInstalled, setMeshInstalled] = useState<boolean | null>(null);
    const [meshStatus, setMeshStatus] = useState<MeshVPNStatus | null>(null);
    const [defenderStatus, setDefenderStatus] = useState<DefenderStatus | null>(null);
    const [updateStatus, setUpdateStatus] = useState<UpdateStatus | null>(null);
    const [networkBlocklistStatus, setNetworkBlocklistStatus] = useState<BlocklistStatus | null>(null);
    const [networkDnsStatus, setNetworkDnsStatus] = useState<DNSStatus | null>(null);
    const [encryptionStatus, setEncryptionStatus] = useState<EncryptionStatus | null>(null);
    const [vaultStatusError, setVaultStatusError] = useState<string | null>(null);
    const [vaultManualRefreshing, setVaultManualRefreshing] = useState(false);
    const [productivityStatus, setProductivityStatus] = useState<{ installed?: boolean; running: boolean; details: { server: boolean; input: boolean; active: boolean } } | null>(null);

    // Unified Settings State
    const [appSettings, setAppSettings] = useState<AppSettings | null>(null);
    const [personalSettingsStatus, setPersonalSettingsStatus] = useState<PersonalSettingsStatus | null>(null);
    const appSettingsRef = useRef<AppSettings | null>(null);
    const settingsWriterRef = useRef<SettingsWriter | null>(null);
    const settingsSeedRef = useRef<((patch: SettingsPatch, generation: number, signal: AbortSignal | undefined, sessionFallback: boolean) => Promise<boolean>) | null>(null);
    const patchChainRef = useRef<Promise<unknown>>(Promise.resolve());
    // A background recovery read must never render an older snapshot over a
    // mutation that started after that read. Native already serializes its
    // personal-session recovery with writes; this protects the renderer cache.
    const settingsMutationGenerationRef = useRef(0);
    const personalSettingsRecoveryReadRef = useRef<{ pending: Promise<void> | null }>({ pending: null });
    const appInventory: AppInventorySnapshot | null = appSettings?.current?.apps?.inventory ?? null;
    // A managed PC shows staff the Casual persona and Guided interface; the saved choice is untouched.
    const rolloutAccess = useRolloutAccess();
    const staffSettings = useMemo(() => applyStaffProfile(appSettings, rolloutAccess), [appSettings, rolloutAccess]);

    // React Query client — kept in sync with AppContext so panels that read
    // via useSettingsQuery (e.g. ToggleSection) see patches immediately
    // instead of waiting for the 30s staleTime to expire.
    const queryClient = useQueryClient();

    // Dependency status — from centralized dependency module
    const [dependencyStatus, setDependencyStatus] = useState<DependencyInfo[] | null>(null);
    const [depCacheAge, setDepCacheAge] = useState<number | null>(null);
    const dependencyStatusRef = useRef<DependencyInfo[] | null>(null);
    // KT: This tracks the real backend Get-AppInventory completion, not just
    // the caller's UI wait. A soft timeout can return while winget is still
    // running; clearing the guard there lets duplicate scans stack up.
    const appInventoryBackendInFlightRef = useRef<Promise<boolean> | null>(null);

    // Loading State
    const [loading, setLoading] = useState({
        system: true,
        hardening: true,
        privacy: true,
        network: true,
        apps: false,
        mesh: false,
        dashboard: true,
        vault: false,
    });

    const [startupComplete, setStartupComplete] = useState(false);
    const vaultStatusRefreshRef = useRef(createVaultStatusRefresh<EncryptionStatus>(
        value => setEncryptionStatus(unchangedOr(value)),
        busy => setLoading(prev => prev.vault === busy ? prev : { ...prev, vault: busy }),
        error => setVaultStatusError(error === null ? null : vaultInventoryFailureMessage(error)),
        setVaultManualRefreshing,
    ));
    const vaultAuthModeRef = useRef(authMode);
    useEffect(() => {
        if (vaultAuthModeRef.current !== authMode) {
            vaultAuthModeRef.current = authMode;
            vaultStatusRefreshRef.current.reset();
        }
    }, [authMode]);
    const [startupError, setStartupError] = useState<string | null>(null);
    const [startupAttempt, setStartupAttempt] = useState(0);
    const retryStartup = useCallback(() => {
        settingsRecoveryMessageRef.current = null;
        settingsFailureMessageRef.current = null;
        setStartupError(null);
        setStartupDataState('loading');
        setStartupAttempt(attempt => attempt + 1);
    }, []);
    const [startupDataState, setStartupDataState] = useState<'loading' | 'waiting' | 'cached' | 'refreshing' | 'ready' | 'stale'>('loading');

    const normalizeDriveLetter = useCallback((value: string | null | undefined): string | null => {
        if (!value) return null;
        const match = value.toUpperCase().match(/[A-Z]:/);
        return match ? match[0] : null;
    }, []);

    const mergeDiskHealth = useCallback((
        disks: any,
        healthByDrive: Record<string, number | null>
    ) => {
        const disksArray = Array.isArray(disks) ? disks : (disks ? [disks] : []);
        return disksArray.map((disk: any) => {
            const letter = normalizeDriveLetter(disk.label) ?? normalizeDriveLetter(disk.id);
            const healthPercent = letter ? (healthByDrive[letter] ?? null) : null;
            return {
                ...disk,
                healthPercent,
            };
        });
    }, [normalizeDriveLetter]);

    const refreshSystem = useCallback(async (silent: boolean = false) => {
        if (!silent) setLoading(prev => ({ ...prev, system: true }));
        try {
            const res = await getSystemInfo();
            if (res.success && res.data) {
                const data = res.data;
                setSystemInfo(prev => {
                    const healthByDrive: Record<string, number | null> = {};
                    const disksArray = Array.isArray(prev?.disks) ? prev.disks : (prev?.disks ? [prev.disks] : []);
                    disksArray.forEach((disk: any) => {
                        const letter = normalizeDriveLetter(disk.label) ?? normalizeDriveLetter(disk.id);
                        if (!letter) return;
                        healthByDrive[letter] = disk.healthPercent ?? null;
                    });
                    return {
                        ...data,
                        disks: mergeDiskHealth(data.disks ?? [], healthByDrive),
                    };
                });
            }
        } finally {
            if (!silent) setLoading(prev => ({ ...prev, system: false }));
        }
    }, [getSystemInfo, mergeDiskHealth, normalizeDriveLetter]);

    const refreshDriveHealth = useCallback(async () => {
        try {
            const result = await getDriveSmartHealth();
            const data = result as DriveSmartHealthResult;
            if (!data || !data.drives) return;

            const healthByDrive: Record<string, number | null> = {};
            const drivesArray = Array.isArray(data.drives) ? data.drives : [data.drives];
            drivesArray.forEach((drive: any) => {
                const letter = normalizeDriveLetter(drive.driveLetter);
                if (!letter) return;
                healthByDrive[letter] = drive.healthPercent ?? null;
                // Persist to the module cache so any later setSystemInfo
                // replace can re-merge the SMART data — needed because
                // initializeApp's Get-StartupStatus result erases disks
                // (no SMART) and otherwise we'd lose the health %.
                smartHealthCache[letter] = drive.healthPercent ?? null;
            });

            setSystemInfo(prev => {
                if (!prev) return prev;
                return {
                    ...prev,
                    disks: mergeDiskHealth(prev.disks ?? [], healthByDrive),
                };
            });
        } catch {
            // smartctl unavailable or probe failed — leave current values unchanged
        }
    }, [getDriveSmartHealth, mergeDiskHealth, normalizeDriveLetter]);

    // ────────────────────────────────────────────────────────────────────
    // persistProbeToSettings — Write fresh probe data back to settings.json
    // ────────────────────────────────────────────────────────────────────
    // KT: The consolidated startup probe (Get-StartupStatus) returns rich
    // data including app capabilities, but Get-WCSystemProbe doesn't probe
    // those. This means capabilities stay null in settings.json → current.
    // We fix this by persisting ALL probe results back to current after each
    // live fetch. Next startup seedFromCachedSettings will have real data.
    // ────────────────────────────────────────────────────────────────────
    const persistProbeToSettings = useCallback(async (data: any) => {
        try {
            const h = data.hardeningStatus as HardeningStatus | undefined;
            const caps = data.appPrivacyCapabilities as AppPrivacyCapabilitiesStatus | undefined;
            const capMap = (v: boolean | undefined | null): string | null =>
                v === true ? 'Deny' : v === false ? 'Allow' : null;

            const patch: any = {
                current: {
                    // Only write device fields when systemInfo is present in this probe.
                    // Omitting it (lazy refresh path) must not overwrite the cached values.
                    ...(data.systemInfo ? {
                        device: {
                            hostname: data.systemInfo.hostname ?? null,
                            osName: data.systemInfo.osName ?? null,
                            osVersion: data.systemInfo.osVersion ?? null,
                            buildNumber: data.systemInfo.buildNumber ?? null,
                            deviceType: data.systemInfo.deviceType ?? null,
                            cpu: data.systemInfo.cpu ?? null,
                            gpu: data.systemInfo.gpu ?? null,
                            ram: data.systemInfo.ram ?? null,
                            isAdmin: data.systemInfo.isAdmin ?? null,
                        },
                    } : {}),
                    privacy: {
                        telemetry: {
                            windowsDisabled: data.telemetryStatus?.blocked ?? null,
                            officeDisabled: data.officePrivacy?.disabled ?? null,
                            activityHistoryDisabled: h?.activityHistoryDisabled ?? null,
                            locationTrackingDisabled: h?.locationTrackingDisabled ?? null,
                            windowsSuggestionsDisabled: data.windowsSuggestions?.disabled ?? null,
                            powershell7Disabled: h?.poshTelemetryDisabled ?? null,
                        },
                        clipboard: {
                            historyDisabled: data.clipboardHistory?.clipboardHistoryDisabled ?? null,
                            cloudSyncDisabled: data.clipboardHistory?.cloudClipboardDisabled ?? null,
                            // autoEraseSchedule moved to the Privacy Clean panel's
                            // per-card scheduler (Set-AutoEraseSchedule). No longer
                            // a single-toggle state in app settings.
                        },
                        tracking: {
                            // ?? undefined (not null): an UNPROBED radar toggle must
                            // surface in "Needs Attention" ("not configured"), not be
                            // skipped as "not supported on this system" (null → skip in
                            // radarScan). stripNullLeaves treats both as "don't persist".
                            recentFilesDisabled: data.privacyProtection?.recentFiles ?? undefined,
                            jumpListsDisabled: data.privacyProtection?.jumpLists ?? undefined,
                            thumbnailCacheDisabled: data.privacyProtection?.thumbnailCache ?? undefined,
                            pagefileDisabled: data.privacyProtection?.pagefile ?? null,
                            // rdpAutoEraseSchedule + eventLogAutoEraseSchedule moved
                            // to the Privacy Clean panel's per-card scheduler.
                            recallSnapshotsDisabled: h?.recallSnapshotsDisabled ?? undefined,
                            typingInsightsDisabled: h?.typingInsightsDisabled ?? undefined,
                            advertisingIdDisabled: h?.advertisingIdDisabled ?? undefined,
                            tailoredExperiencesDisabled: h?.tailoredExperiencesDisabled ?? undefined,
                            officeLoggingDisabled: h?.officeLoggingDisabled ?? undefined,
                            officeInstalled: h?.officeInstalled ?? undefined,
                            diagnosticEventTracingDisabled: h?.diagnosticEventTracingDisabled ?? undefined,
                            // Phase E — hide-recent MRU surfaces (HKCU reads from Get-HardeningStatus).
                            quickAccessRecentDisabled: h?.hideQuickAccessRecent ?? undefined,
                            quickAccessFrequentDisabled: h?.hideQuickAccessFrequent ?? undefined,
                            runMruDisabled: h?.hideRunMRU ?? undefined,
                            searchHistoryDisabled: h?.disableSearchHistory ?? undefined,
                            terminalHistoryDisabled: h?.terminalHistoryDisabled ?? undefined,
                        },
                        internetCommunication: {
                            restrictedEnabled: h?.internetCommRestricted ?? null,
                        },
                        lockscreen: {
                            privacyDisabled: data.lockScreenPrivacy?.disabled ?? null,
                        },
                        setupCompletionNagsDisabled: data.setupNags?.disabled ?? null,
                        ...(caps ? {
                            appCapabilities: {
                                webcam: capMap(caps.webcam),
                                microphone: capMap(caps.microphone),
                                contacts: capMap(caps.contacts),
                                calendar: capMap(caps.appointments),
                                callHistory: capMap(caps.phoneCallHistory),
                                phoneCall: capMap(caps.phoneCall),
                                // KT: location, email, radios aren't in the PS probe
                                // (Get-AppPrivacyCapabilitiesStatus returns 16 caps, not these 3).
                                // Default to "Allow" so they're never stuck as null.
                                location: 'Allow',
                                email: 'Allow',
                                radios: 'Allow',
                                messaging: capMap(caps.chat),
                                notifications: capMap(caps.userNotificationListener),
                                documents: capMap(caps.documentsLibrary),
                                pictures: capMap(caps.picturesLibrary),
                                videos: capMap(caps.videosLibrary),
                                fileSystem: capMap(caps.broadFileSystemAccess),
                                gazeInput: capMap(caps.gazeInput),
                                appDiagnostics: capMap(caps.appDiagnostics),
                                userAccountInformation: capMap(caps.userAccountInformation),
                                bluetoothSync: capMap(caps.bluetoothSync),
                            },
                        } : {}),
                    },
                    tweaks: {
                        security: {
                            defenderDisabled: h?.defenderDisabled ?? null,
                            windowsUpdateDisabled: h?.updatesPaused ?? null,
                            uacDisabled: h?.uacDisabled ?? null,
                            usbWriteProtect: h?.usbWriteProtect ?? null,
                            usbStorageLockdown: h?.usbStorageLockdown ?? null,
                            consumerFeaturesDisabled: h?.consumerFeaturesDisabled ?? null,
                            bitlockerAutoEncryptDisabled: h?.bitlockerAutoEncryptDisabled ?? null,
                            // Host hardening (Feature 4)
                            systemRestoreOff: h?.systemRestoreOff ?? null,
                            recallOff: h?.recallSnapshotsDisabled ?? null,
                            crashDumpsOff: h?.crashDumpsOff ?? null,
                            clipboardHistoryOff: h?.clipboardHistoryOff ?? null,
                            requirePwOnResume: h?.requirePwOnResume ?? null,
                            kernelDmaProtect: h?.kernelDmaProtect ?? null,
                            // RAM-spill control (Feature 3)
                            ramSpillControlEnabled: h?.ramSpillControl ?? null,
                            // Anti-Acquisition Defenses
                            acquisitionDriverBlocklist: h?.acquisitionDriverBlocklist ?? null,
                            forensicToolBlock: h?.forensicToolBlock ?? null,
                            lidClosePowerOff: h?.lidClosePowerOff ?? null,
                            // Exploit Protection (Set-ProcessMitigation)
                            depEnabled: h?.depEnabled ?? null,
                            aslrMandatory: h?.aslrMandatory ?? null,
                            aslrBottomUp: h?.aslrBottomUp ?? null,
                            cfgEnabled: h?.cfgEnabled ?? null,
                            heapIntegrity: h?.heapIntegrity ?? null,
                            sehopEnabled: h?.sehopEnabled ?? null,
                            asrRulesEnabled: h?.asrRulesEnabled ?? null,
                            controlledFolderAccessEnabled: h?.controlledFolderAccessEnabled ?? null,
                            networkProtectionEnabled: h?.networkProtectionEnabled ?? null,
                        },
                        os: {
                            superfetchDisabled: h?.superfetchDisabled ?? null,
                            hibernationDisabled: h?.hibernationDisabled ?? null,
                            fastStartupDisabled: h?.fastStartupDisabled ?? null,
                            ntfsOptimizationsEnabled: h?.ntfsOptimizations ?? null,
                            detailedBsodEnabled: h?.detailedBSOD ?? null,
                            prefetchDisabled: data.privacyProtection?.prefetch ?? null,
                        },
                        ui: {
                            classicContextMenu: h?.classicContextMenu ?? null,
                            fileExtensionsVisible: h?.fileExtensionsShown ?? null,
                            hiddenFilesVisible: h?.hiddenFilesShown ?? null,
                            galleryHomeRemoved: h?.galleryHomeRemoved ?? null,
                            bingSearchDisabled: h?.bingSearchDisabled ?? null,
                            backgroundAppsDisabled: h?.backgroundAppsDisabled ?? null,
                            notificationsDisabled: h?.notificationsDisabled ?? null,
                            endTaskOnTaskbar: h?.endTaskOnTaskbar ?? null,
                            explorerOpensThisPc: h?.explorerOpensThisPC ?? null,
                            // ── Granular UI controls ─────────────────────
                            // These come straight from $state.tweaks.ui.* in
                            // Get-WCSystemProbe — there's no h.* equivalent
                            // because Get-HardeningStatus doesn't probe them.
                            desktopIconThisPc: data.tweaks?.ui?.desktopIconThisPc ?? null,
                            desktopIconRecycleBin: data.tweaks?.ui?.desktopIconRecycleBin ?? null,
                            desktopIconUserFiles: data.tweaks?.ui?.desktopIconUserFiles ?? null,
                            desktopIconNetwork: data.tweaks?.ui?.desktopIconNetwork ?? null,
                            desktopIconControlPanel: data.tweaks?.ui?.desktopIconControlPanel ?? null,
                            shortcutArrowRemoved: data.tweaks?.ui?.shortcutArrowRemoved ?? null,
                            snapAssistFlyoutDisabled: data.tweaks?.ui?.snapAssistFlyoutDisabled ?? null,
                            explorerCompactMode: data.tweaks?.ui?.explorerCompactMode ?? null,
                            explorerCheckboxesEnabled: data.tweaks?.ui?.explorerCheckboxesEnabled ?? null,
                            windowShakeDisabled: data.tweaks?.ui?.windowShakeDisabled ?? null,
                            clockSecondsVisible: data.tweaks?.ui?.clockSecondsVisible ?? null,
                        },
                        rdp: {
                            keepAlive: h?.rdpKeepAlive ?? null,
                            noTimeouts: h?.rdpNoTimeouts ?? null,
                            qosPriority: h?.rdpQosPriority ?? null,
                        },
                        // ── Performance / GPU / Power ────────────────────
                        // Pass through wholesale from $state.tweaks.* — the
                        // probe in settings-bridge.ps1 writes the live state,
                        // and there are no equivalent fields on h to fall back
                        // to. ?? null preserves "unprobed" vs "false" so
                        // toggles don't lie when probe data is missing.
                        performance: {
                            mmcssGamingProfile: data.tweaks?.performance?.mmcssGamingProfile ?? null,
                            keyboardLatencyOptimised: data.tweaks?.performance?.keyboardLatencyOptimised ?? null,
                            numLockOnBoot: data.tweaks?.performance?.numLockOnBoot ?? null,
                            gpuSchedulingEnabled: data.tweaks?.performance?.gpuSchedulingEnabled ?? null,
                            svcHostSplitOptimised: data.tweaks?.performance?.svcHostSplitOptimised ?? null,
                            accessibilityShortcutsDisabled: data.tweaks?.performance?.accessibilityShortcutsDisabled ?? null,
                            instantMenuDelay: data.tweaks?.performance?.instantMenuDelay ?? null,
                            mouseAccelerationDisabled: data.tweaks?.performance?.mouseAccelerationDisabled ?? null,
                            autocorrectDisabled: data.tweaks?.performance?.autocorrectDisabled ?? null,
                            enthusiastModeEnabled: data.tweaks?.performance?.enthusiastModeEnabled ?? null,
                            wallpaperFullQuality: data.tweaks?.performance?.wallpaperFullQuality ?? null,
                        },
                        gpu: {
                            amdUlpsDisabled: data.tweaks?.gpu?.amdUlpsDisabled ?? null,
                            amdPowerGatingDisabled: data.tweaks?.gpu?.amdPowerGatingDisabled ?? null,
                            amdVideoClockGatingDisabled: data.tweaks?.gpu?.amdVideoClockGatingDisabled ?? null,
                            amdAspmDisabled: data.tweaks?.gpu?.amdAspmDisabled ?? null,
                            nvidiaDynamicPstateDisabled: data.tweaks?.gpu?.nvidiaDynamicPstateDisabled ?? null,
                            nvidiaAsyncPstatesDisabled: data.tweaks?.gpu?.nvidiaAsyncPstatesDisabled ?? null,
                            intelAsyncFlipsDisabled: data.tweaks?.gpu?.intelAsyncFlipsDisabled ?? null,
                            intelAdaptiveVsyncDisabled: data.tweaks?.gpu?.intelAdaptiveVsyncDisabled ?? null,
                        },
                        power: {
                            usbSelectiveSuspendDisabled: data.tweaks?.power?.usbSelectiveSuspendDisabled ?? null,
                            cpuThrottlingDisabled: data.tweaks?.power?.cpuThrottlingDisabled ?? null,
                        },
                        // Unified power-plan picker (Ultimate is the 4th option).
                        powerPlan: data.tweaks?.powerPlan ?? null,
                    },
                },
            };

            const stripped = preserveDashboardPolicyUnknowns(stripNullLeaves(patch) ?? {}, h);
            if (Object.keys(stripped).length === 0) return;
            await settingsWriterRef.current!.patch(stripped);
        } catch {
            // Best-effort — don't break startup if settings write fails
        }
    }, []);

    // ────────────────────────────────────────────────────────────────────
    // seedFromCachedSettings — Instant state hydration from settings.json cache
    // ────────────────────────────────────────────────────────────────────
    // KT: settings.json → current already has data from the last probe run.
    // By seeding React state from it (via fast Rust IPC, <5ms), the sovereignty
    // score, dashboard, sidebar, and title bar all render with real values
    // immediately — no waiting for slow PowerShell probes.
    // On first run (no cache), current is all nulls → score naturally = 0.
    // After first probe run, persistProbeToSettings writes real values back,
    // so subsequent launches have full data cached.
    // ────────────────────────────────────────────────────────────────────
    const seedFromCachedSettings = useCallback((settings: AppSettings) => {
        const c = settings.current;
        if (!c) return;

        // ── Defender Status (score uses defenderStatus.realtimeEnabled) ──
        setDefenderStatus(unchangedOr<DefenderStatus | null>({
            serviceRunning: !(c.tweaks?.security?.defenderDisabled ?? false),
            realtimeEnabled: !(c.tweaks?.security?.defenderDisabled ?? false),
        }));

        // ── Update Status (score uses updateStatus.paused) ──
        setUpdateStatus(unchangedOr<UpdateStatus | null>({
            serviceRunning: !(c.tweaks?.security?.windowsUpdateDisabled ?? false),
            paused: c.tweaks?.security?.windowsUpdateDisabled ?? false,
            pausedUntil: null,
        }));

        // ── Device / System Info (static hardware fields from last probe) ──
        // KT: These are written by persistProbeToSettings after each startup probe.
        // Only seed if hostname is non-null — an empty {}/all-null device block
        // (e.g. first run) must NOT trigger a seed, or the Dashboard shows
        // "Unknown" text instead of the loading skeleton.
        const d = c.device as any;
        const hasRealDeviceCache = !!d?.hostname;
        if (hasRealDeviceCache) deviceCacheWarm = true;
        if (hasRealDeviceCache) {
            setSystemInfo(prev => keepUnchanged(prev, {
                // Preserve live volatile fields already populated by refreshSystem / refreshLiveMetrics
                // so re-seeding from cache (e.g. after background probe completes) doesn't zero them out.
                cpuUsage: prev?.cpuUsage ?? 0,
                cpuTemp: prev?.cpuTemp ?? 0,
                ramUsage: prev?.ramUsage ?? 0,
                disks: prev?.disks ?? [],
                uptime: prev?.uptime ?? { days: 0, hours: 0, minutes: 0 },
                // Static device fields from cache:
                hostname: d.hostname ?? "Unknown",
                osName: d.osName ?? "Windows",
                osVersion: d.osVersion ?? "",
                buildNumber: d.buildNumber ?? "",
                deviceType: d.deviceType ?? "Unknown",
                isAdmin: d.isAdmin ?? false,
                cpu: d.cpu ?? "Unknown",
                gpu: d.gpu ?? "Unknown",
                ram: d.ram ?? "Unknown",
            }));
        }

        // KT: Clear sovereignty-critical loading flags so score renders instantly.
        // loading.system cleared only when real device cache exists.
        setLoading(prev => keepUnchanged(prev, {
            ...prev,
            system: hasRealDeviceCache ? false : prev.system,
            hardening: false,
            privacy: false,
            network: false,
            dashboard: false,
        }));
    }, []);

    const initializeApp = useCallback(async (signal?: AbortSignal): Promise<boolean> => {
        // Consolidated startup call - fetches System, Hardening, Privacy, and Essential Apps in one go
        // A warm settings cache is usable. Keep it on screen while probes refresh
        // rather than replacing it with skeletons a second time.
        if (!appSettingsRef.current) {
            setLoading(prev => ({ ...prev, system: true, hardening: true, privacy: true, apps: true }));
        } else {
            setLoading(prev => ({ ...prev, apps: true }));
        }
        try {
            const activeSignal = signal ?? new AbortController().signal;
            const res = await startupStatusStoreRef.current.refresh(
                () => getStartupStatus(),
                activeSignal,
            ) as Awaited<ReturnType<typeof getStartupStatus>>;
            if (activeSignal.aborted) return false;
            if (res.success && res.data) {
                // systemInfo is omitted from Get-StartupStatus — static hardware fields
                // (cpu, gpu, ram, hostname) are already in the UI via seedFromCachedSettings.
                // A lazy 15s background refresh updates them after startup.
                const incoming = res.data.systemInfo;
                if (incoming) {
                    setSystemInfo({
                        ...incoming,
                        disks: mergeDiskHealth(incoming.disks ?? [], smartHealthCache),
                    });
                }

                if (res.data.productivity) {
                    setProductivityStatus(res.data.productivity as any);
                }

                // KT: Persist all fresh probe data back to settings.json → current.
                // persistProbeToSettings writes everything (hardening, privacy,
                // telemetry, caps, etc.) so the SSOT is settings.json.
                // Individual React state vars are gone — UI reads appSettings directly.
                await persistProbeToSettings(res.data);
            }
            return res.success && Boolean(res.data);
        } catch {
            return false;
        } finally {
            setLoading(prev => ({ ...prev, system: false, hardening: false, privacy: false, apps: false }));
        }
    }, [getStartupStatus, mergeDiskHealth, persistProbeToSettings]);

    /** Applies only the authoritative settings record returned by native code. */
    const readAndApplySettings = useCallback(async (refreshPersonal = false) => {
        // Do not snapshot the cache while a serialized patch is still in its
        // native write/restore phase. This is especially important for a
        // recovery read: its result must not paint an older cache entry after
        // that patch has confirmed a newer authoritative value.
        await patchChainRef.current;
        const requestGeneration = settingsMutationGenerationRef.current;
        const updated = await invoke<AppSettings>('get_settings', { refreshPersonal });
        if (isDecoyMode() || requestGeneration !== settingsMutationGenerationRef.current) return;
        setPersonalSettingsStatus(previous => readPersonalSettingsStatus(updated, previous));
        // PERF: the active-panel poller calls this every 10s just to READ
        // settings — it mutates nothing. A fresh object identity re-renders
        // every useAppState consumer, so unchanged settings keep the previous
        // object and a changed read shares every subtree that did not change.
        const prev = appSettingsRef.current;
        const next = keepUnchanged(prev, updated);
        if (prev && next === prev) return;
        appSettingsRef.current = next;
        setAppSettings(next);
        queryClient.setQueryData(settingsKeys.detail(), next);
        seedFromCachedSettings(next);
    }, [queryClient, seedFromCachedSettings, isDecoyMode]);

    /** Lightweight re-read of settings.json from Rust (~1ms). Does NOT
     *  trigger any PowerShell probe — just reads what Rust already has. */
    const refreshSettings = useCallback(async () => {
        // KT: decoy guard — reading real settings here would reseed appSettings
        // with the real config, blowing the fake-data substitution in the ctx memo.
        if (authMode === 'decoy') return;
        try {
            await readAndApplySettings();
        } catch (err) {
            console.error('Failed to refresh settings:', err);
        }
    }, [authMode, readAndApplySettings]);

    // Both the recovery banner and its low-frequency background check share
    // one read. Native decides whether a temporary service session is allowed
    // to reconnect; it returns a fresh authoritative record on success.
    const retryPersonalSettingsRecovery = useCallback(() => {
        if (authMode === 'decoy') return Promise.resolve();
        // Unlike routine refreshes, surface a rejected service read to the
        // recovery banner. It still applies only native's freshly read record.
        return runSharedSettingsRecoveryRead(personalSettingsRecoveryReadRef.current, () => readAndApplySettings(true));
    }, [authMode, readAndApplySettings]);

    useEffect(() => {
        if (authMode === 'decoy'
            || personalSettingsStatus?.mode !== 'temporary'
            || personalSettingsStatus.canSave) {
            return;
        }
        // Do not poll normal settings. A temporary session gets one bounded
        // background recheck; the native transport separately throttles actual
        // service reconnects and preserves its SID/revision contract.
        const interval = window.setInterval(() => {
            void retryPersonalSettingsRecovery().catch((error) => {
                // The banner remains truthful (temporary/not saved); avoid an
                // unhandled rejection if a future transport implementation
                // chooses to reject rather than return that status.
                console.warn('Personal settings recovery check failed:', error);
            });
        }, 15_000);
        return () => window.clearInterval(interval);
    }, [authMode, personalSettingsStatus?.canSave, personalSettingsStatus?.mode, retryPersonalSettingsRecovery]);

    const refreshHardening = useCallback(async () => {
        // Thin wrapper — all hardening data is in settings.json, written by sync patches.
        // refreshSettings() reads it from Rust in ~1ms (zero PS processes).
        await refreshSettings();
    }, [refreshSettings]);

    const refreshPrivacy = useCallback(async (_silent: boolean = false) => {
        // Thin wrapper — all privacy data is in settings.json, written by sync patches.
        // refreshSettings() reads it from Rust in ~1ms (zero PS processes).
        await refreshSettings();
    }, [refreshSettings]);

    const refreshAll = useCallback(async () => {
        // Legacy individual refresh if needed, but initializeApp is preferred for startup
        await Promise.all([
            refreshSystem(),
            refreshHardening(),
            refreshPrivacy()
        ]);
    }, [refreshSystem, refreshHardening, refreshPrivacy]);

    const refreshDashboard = useCallback(async (silent: boolean = false) => {
        if (!silent) setLoading(prev => ({ ...prev, dashboard: true }));
        try {
            const [defender, updates] = await Promise.all([
                getDefenderStatus(),
                getUpdateStatus()
            ]);
            if (defender.success && defender.data) setDefenderStatus(unchangedOr<DefenderStatus | null>(defender.data));
            if (updates.success && updates.data) setUpdateStatus(unchangedOr<UpdateStatus | null>(updates.data));

            // KT: Sync fresh defender/update data back to settings.json → current
            // so next startup seed has real values for score calculation.
            try {
                const dashPatch: any = { current: { tweaks: { security: {} } } };
                if (defender.success && defender.data) {
                    dashPatch.current.tweaks.security.defenderDisabled = !defender.data.realtimeEnabled;
                }
                if (updates.success && updates.data) {
                    dashPatch.current.tweaks.security.windowsUpdateDisabled = updates.data.paused;
                }
                // The poll repeats every few seconds; write only a reading that differs.
                if (patchWouldChange(appSettingsRef.current, dashPatch)) await settingsWriterRef.current!.patch(dashPatch);
            } catch { /* best-effort */ }
        } finally {
            if (!silent) setLoading(prev => ({ ...prev, dashboard: false }));
        }
    }, [getDefenderStatus, getUpdateStatus]);

    const refreshNetwork = useCallback(async (silent: boolean = false, force: boolean = false) => {
        // Staleness guard: active Network-panel polling should not re-probe DNS +
        // blocklists on every tick. Manual refresh and post-mutation callers force
        // a fresh read.
        if (!force && lastNetworkFetch !== 0 && Date.now() - lastNetworkFetch < NETWORK_TTL_MS) {
            return;
        }
        if (!silent) setLoading(prev => ({ ...prev, network: true }));
        try {
            const [blocklists, dns] = await Promise.all([
                getBlocklistStatus(),
                getDNSStatus()
            ]);
            if (blocklists.success && blocklists.data) setNetworkBlocklistStatus(unchangedOr<BlocklistStatus | null>(blocklists.data));
            if (dns.success && dns.data) setNetworkDnsStatus(unchangedOr<DNSStatus | null>(dns.data));
            lastNetworkFetch = Date.now();

            // KT: Sync fresh network data back to settings.json → current
            try {
                const netPatch: any = { current: { network: {} } };
                if (dns.success && dns.data) {
                    netPatch.current.network.dns = {
                        provider: dns.data.provider ?? null,
                        ipv4Preference: dns.data.dohId ? true : false,
                    };
                }
                if (blocklists.success && blocklists.data) {
                    netPatch.current.network.hosts = {
                        enabledBlocklists: blocklists.data.applied ?? [],
                    };
                }
                if (patchWouldChange(appSettingsRef.current, netPatch)) await settingsWriterRef.current!.patch(netPatch);
            } catch { /* best-effort */ }
        } finally {
            if (!silent) setLoading(prev => ({ ...prev, network: false }));
        }
    }, [getBlocklistStatus, getDNSStatus]);

    // ────────────────────────────────────────────────────────────────────
    // runAppInventoryScan — Unified app inventory scan
    // ────────────────────────────────────────────────────────────────────
    // LEARNING: This replaces the need to parallelise Get-AppStatus + Get-UpgradeList +
    // Get-EssentialAppsStatus. One call does everything and the Rust backend auto-persists
    // the result to settings.json → current.apps.inventory.
    //
    // TRIGGERS:
    //   1. App startup (after settings load, delayed so it doesn't block UI)
    //   3. After install/upgrade/uninstall actions (caller invokes this)
    //   4. Manual refresh button in Apps panel
    // ────────────────────────────────────────────────────────────────────
    const runAppInventoryScan = useCallback(async (silent: boolean = false, requireVerified: boolean = false) => {
        const startBackendScan = () => {
            setPackageUpdateCatalogInventoryFresh(false);
            const task = Promise.resolve()
                .then(() => getAppInventory())
                .then(async (res) => {
                    if (!res.success || !res.data) return false;
                    const updatedSettings = await settingsWriterRef.current!.read();
                    if (isDecoyMode()) return false;
                    setAppSettings(updatedSettings);
                    appSettingsRef.current = updatedSettings;
                    seedFromCachedSettings(updatedSettings);
                    const verified = await verifySavedInventory(res.data, updatedSettings.current?.apps?.inventory);
                    const stillCurrent = verified && !isDecoyMode() && appSettingsRef.current === updatedSettings;
                    if (stillCurrent) setPackageUpdateCatalogInventoryFresh(true);
                    return stillCurrent;
                })
                .catch(() => false);
            return task;
        };

        const scanTask = joinInventoryScan(appInventoryBackendInFlightRef, startBackendScan);
        if (!silent) setLoading(prev => ({ ...prev, apps: true }));
        try {
            const result = await waitForSoftTimeout(scanTask, APP_INVENTORY_SOFT_TIMEOUT_MS);
            if (result.status === "timed-out") {
                console.warn('App inventory scan is still running after 45 seconds; keeping cached inventory and applying results when it finishes.');
            }
            if (requireVerified && !await scanTask) {
                throw new Error('The app inventory refresh could not be verified. Refresh again before relying on its results.');
            }
        } finally {
            if (!silent) setLoading(prev => ({ ...prev, apps: false }));
        }
    }, [getAppInventory, isDecoyMode, seedFromCachedSettings]);

    const waitForAppInventoryScan = useCallback(async () => {
        await appInventoryBackendInFlightRef.current;
    }, []);

    const refreshMesh = useCallback(async (silent: boolean = false) => {
        if (!silent) setLoading(prev => ({ ...prev, mesh: true }));
        try {
            const res = await getMeshVPNStatus();
            if (res.success && res.data) {
                setMeshStatus(unchangedOr<MeshVPNStatus | null>(res.data));
                setMeshInstalled(!!res.data.installed);
            }
        } finally {
            if (!silent) setLoading(prev => ({ ...prev, mesh: false }));
        }
    }, [getMeshVPNStatus]);

    const markMeshInstalled = useCallback((installed: boolean) => {
        setMeshInstalled(installed);
    }, []);

    const refreshVault = useCallback(async (_silent: boolean = false, background = false): Promise<EncryptionStatus | null> => {
        // Only the authenticated inventory may expose mounted volumes.
        if (authMode === 'decoy') return null;
        return vaultStatusRefreshRef.current(async () => {
            const res = await getEncryptedVolumeStatus();
            if (!res.success || !res.data) throw new Error(res.error || "vault_inventory_unavailable");
            return res.data;
        }, background);
    }, [authMode, getEncryptedVolumeStatus]);

    useEffect(() => {
        if (authMode === 'decoy') return;
        const refreshChangedVaults = () => {
            void refreshVault(true);
            void queryClient.invalidateQueries({ queryKey: ['vault', 'available-drive-letters'] });
        };
        window.addEventListener(FLEET_VAULTS_CHANGED_EVENT, refreshChangedVaults);
        return () => window.removeEventListener(FLEET_VAULTS_CHANGED_EVENT, refreshChangedVaults);
    }, [authMode, queryClient, refreshVault]);

    const refreshProductivity = useCallback(async (silent: boolean = false) => {
        if (!silent) setLoading(prev => ({ ...prev, dashboard: true }));
        try {
            const res = await getProductivityStatus();
            if (res.success && res.data) {
                const fresh = res.data;
                setProductivityStatus(previous => keepUnchanged(previous, fresh as NonNullable<typeof previous>));
            }
        } finally {
            if (!silent) setLoading(prev => ({ ...prev, dashboard: false }));
        }
    }, [getProductivityStatus]);

    const refreshDependencies = useCallback(async (_silent: boolean = false, force = false) => {
        // Dependency check runs silently — no operation card shown to the user.
        // Status is stored in context and consumed by the panels that need it.
        try {
            const res = await executeBackendCommand<{ dependencies: any; cacheAgeSecs?: number }>(
                'Get-DependencyStatus',
                force ? { Force: true } : {}
            );
            if (res.success && res.data?.dependencies) {
                const depsArray = Array.isArray(res.data.dependencies) ? res.data.dependencies : [res.data.dependencies];
                setDependencyStatus(depsArray);
                setDepCacheAge(res.data.cacheAgeSecs ?? 0);
                dependencyStatusRef.current = depsArray;

                // Auto-start deps that are installed but not running
                for (const dep of depsArray) {
                    if (dep.installed && dep.canStart && dep.running === false) {
                        console.log(`[Dependencies] Auto-starting ${dep.name}…`);
                        executeBackendCommand('Start-DependencyService', { Id: dep.id })
                            .catch(err => console.error(`[Dependencies] Auto-start ${dep.id} failed:`, err));
                    }
                }
            }
        } catch (err) {
            console.error('Dependency status check failed:', err);
        }
    }, []);

    const forceRefreshDeps = useCallback(() => refreshDependencies(false, true), [refreshDependencies]);

    const refreshBranding = useCallback(async () => {
        // settings.json is the SOURCE OF TRUTH for branding — set by the
        // Identity panel's Apply button via patchAppSettings. The
        // registry is a side-effect mirror for external tools that
        // might want to read it. Previously this function read registry
        // → patched settings, which OVERWROTE the user's saved branding
        // with defaults whenever the registry path didn't exist or was
        // cleared. Now we only sync settings → registry (one-way), so
        // settings.json wins on every load.
        const current = await invoke<AppSettings>('get_settings').catch(() => null);
        if (!current) return;
        const company = current.ideal?.identity?.branding?.companyName?.trim();
        const product = current.ideal?.identity?.branding?.productName?.trim();
        // Only push to registry if settings actually has values; never
        // overwrite registry with empty/null.
        if (company || product) {
            try {
                await getAppBranding(); // probe (no-op if backend unavailable)
                // Setter via Set-AppBranding so external tools see the
                // same values the user picked.
                await invoke('run_backend_script', {
                    command: 'Set-AppBranding',
                    params: {
                        CompanyName: company || 'ServaLabs',
                        ProductName: product || 'WinCommander',
                    },
                }).catch(() => {});
            } catch { /* best-effort sync; settings.json remains authoritative */ }
        }
    }, [getAppBranding]);

    // Guard: prevent double-execution of the heavy system probe on React re-mount
    const probeRanRef = useRef(false);

    // Unified Settings: Load on init, run system probe, populate ideal+current
    const initSettings = useCallback(async (runProbe = true, cachedSettings?: AppSettings, signal?: AbortSignal): Promise<AppSettings | null> => {
        try {
            // Phase 1: Fast cache read (~1-5ms) — seeds state for instant score
            const readGeneration = settingsMutationGenerationRef.current;
            let settings = appSettingsRef.current ?? cachedSettings ?? await settingsReadStoreRef.current.refresh(
                () => invoke<AppSettings>('get_settings'), signal ?? new AbortController().signal,
            );
            if (signal?.aborted || isDecoyMode()) return null;
            if (readGeneration !== settingsMutationGenerationRef.current && appSettingsRef.current) settings = appSettingsRef.current;
            settingsRecoveryMessageRef.current = null;
            settingsFailureMessageRef.current = null;
            setPersonalSettingsStatus(previous => readPersonalSettingsStatus(settings, previous));

            // Actual module edits persist their complete map through patchAppSettings.
            settings = normalizeStartupSettings(settings);
            setAppSettings(settings);
            appSettingsRef.current = settings;
            seedFromCachedSettings(settings);
            setStartupDataState('cached');

            // Phase 2: System probe runs after the cache hydration so startup is
            // responsive on both first and subsequent launches.
            // Guard: skip if already running (React strict mode / dep-change re-fire)
            if (runProbe && !probeRanRef.current) {
                probeRanRef.current = true;

                if (!settings.app.firstRunComplete) {
                    // First launch: the Dashboard and the auto-started first-run tour
                    // data asynchronously. The shell is safe with its explicit
                    // loading state while this slow PowerShell work completes.
                    await (async () => {
                        const probeGeneration = settingsMutationGenerationRef.current;
                        let probeRes: unknown = null;
                        try {
                            probeRes = await invoke<unknown>('run_backend_script', {
                                command: 'Get-WCSystemProbe',
                                params: {},
                            });
                        } catch {
                            return;
                        }
                        if (signal?.aborted || isDecoyMode() || probeGeneration !== settingsMutationGenerationRef.current) return;

                        if (probeRes && typeof probeRes === 'object') {
                            // Admission and genuine write-failure fallback both belong
                            // to the serialized slot; an obsolete seed must do neither.
                            const admitted = await settingsSeedRef.current!({ ideal: probeRes, current: probeRes } as SettingsPatch,
                                probeGeneration, signal, true).catch(() => false);
                            if (!admitted) return;

                            // Overlay migration data on ideal (catches branding, etc.)
                            try {
                                const migrationGeneration = settingsMutationGenerationRef.current;
                                const migrationRes = await invoke<unknown>('run_backend_script', {
                                    command: 'Get-WCMigrationData',
                                    params: {},
                                });
                                if (migrationRes && typeof migrationRes === 'object') {
                                    await settingsSeedRef.current!({ ideal: migrationRes } as SettingsPatch, migrationGeneration, signal, false);
                                }
                            } catch {
                                // Migration is best-effort
                            }
                        }
                    })();
                } else {
                    // Subsequent runs: fire-and-forget — UI renders from cached current.* immediately
                    await invoke<unknown>('run_backend_script', {
                        command: 'Get-WCSystemProbe',
                        params: {},
                    })
                        .then(async (probeRes) => {
                            if (signal?.aborted) return;
                            if (probeRes && typeof probeRes === 'object') {
                                await settingsWriterRef.current!.updateCurrent(probeRes as Record<string, unknown>);
                            }
                        })
                        .catch(() => {}); // best-effort
                }
            }
            return settings;
        } catch (error) {
            // Settings engine not available
            settingsRecoveryMessageRef.current = getStartupSettingsRecoveryMessage(error);
            settingsFailureMessageRef.current = getStartupSettingsFailureMessage(error);
            setStartupDataState('stale');
            return null;
        }
    }, [seedFromCachedSettings, isDecoyMode]);

    const writeSettings = useCallback(async (prepare: (latest: AppSettings | null) => {
        command: 'patch_settings_cmd' | 'adopt_current_state' | 'set_settings' | 'update_current_state' | 'import_settings_cmd';
        args: Record<string, unknown>;
    }, options?: {
        admit?: (latest: AppSettings | null) => boolean;
        fallback?: (latest: AppSettings | null) => AppSettings | null;
    }): Promise<AppSettings> => {
        const assertWritable = () => {
            if (isDecoyMode()) throw new Error('Decoy mode blocks settings changes');
        };
        if (isDecoyMode() && !options?.admit) {
            return recoverSettingsWrite<AppSettings>(async () => { throw new Error('Decoy mode blocks settings changes'); },
                async () => appSettingsRef.current ?? DECOY_APP_SETTINGS, () => {});
        }
        const run = enqueueSettingsWrite(patchChainRef, async () => {
            try {
            return await recoverSettingsWrite(async () => {
                assertWritable();
                const operation = prepare(appSettingsRef.current);
                settingsMutationGenerationRef.current += 1;
                // Unchanged subtrees keep their identity, so a write re-renders
                // only what reads the values it changed.
                const updated = keepUnchanged(appSettingsRef.current, await invoke<AppSettings>(operation.command, operation.args));
                appSettingsRef.current = updated;
                setAppSettings(updated);
                queryClient.setQueryData(settingsKeys.detail(), updated);
                if (!isDecoyMode()) seedFromCachedSettings(updated);
                return updated;
            },
            async () => isDecoyMode()
                ? appSettingsRef.current ?? DECOY_APP_SETTINGS
                : invoke<AppSettings>('get_settings'),
            (restored) => {
                if (isDecoyMode()) return;
                setPersonalSettingsStatus(previous => readPersonalSettingsStatus(restored, previous));
                appSettingsRef.current = restored;
                setAppSettings(restored);
                queryClient.setQueryData(settingsKeys.detail(), restored);
                seedFromCachedSettings(restored);
            });
            } catch (error) {
                // First-run shared-write refusal retains the old session-only
                // baseline behavior, before a later preference can start.
                const fallback = options?.fallback?.(appSettingsRef.current);
                if (!fallback) throw error;
                appSettingsRef.current = fallback;
                setAppSettings(fallback);
                queryClient.setQueryData(settingsKeys.detail(), fallback);
                seedFromCachedSettings(fallback);
                return fallback;
            }
        }, options?.admit ? {
            admit: () => options.admit!(appSettingsRef.current),
            skipped: () => appSettingsRef.current ?? DECOY_APP_SETTINGS,
        } : undefined);
        return run;
    }, [seedFromCachedSettings, queryClient, isDecoyMode]);

    const seedSettingsIfCurrent = useCallback(async (patch: SettingsPatch, generation: number, signal: AbortSignal | undefined, sessionFallback: boolean): Promise<boolean> => {
        let admitted = false;
        await writeSettings(() => ({ command: 'patch_settings_cmd', args: { patch } }), {
            admit: latest => {
                admitted = !isDecoyMode() && !signal?.aborted && latest !== null
                    && !latest.app.firstRunComplete && generation === settingsMutationGenerationRef.current;
                return admitted;
            },
            fallback: sessionFallback ? latest => !isDecoyMode() && !signal?.aborted && latest !== null && !latest.app.firstRunComplete
                ? { ...latest, ...patch } as AppSettings : null : undefined,
        });
        return admitted;
    }, [writeSettings, isDecoyMode]);
    settingsSeedRef.current = seedSettingsIfCurrent;

    const patchSettingsSnapshot = useCallback((patch: SettingsUpdater) => writeSettings((latest) => {
        let normalizedPatch: SettingsPatch = typeof patch === 'function' ? patch(latest) : patch;
        if (normalizedPatch.app?.modules) {
            const level = normalizedPatch.app?.experienceLevel ?? latest?.app?.experienceLevel ?? 'standard';
            const currentModules = normalizeModulesConfig(latest?.app?.modules, level, latest?.app?.firstRunComplete);
            normalizedPatch = {
                ...normalizedPatch,
                app: { ...normalizedPatch.app, modules: { ...currentModules, ...normalizedPatch.app.modules } },
            };
        }
        return { command: 'patch_settings_cmd', args: { patch: normalizedPatch } };
    }), [writeSettings]);
    const patchAppSettings = useCallback(async (patch: SettingsUpdater): Promise<void> => {
        await patchSettingsSnapshot(patch);
    }, [patchSettingsSnapshot]);
    const readSettingsSnapshot = useCallback(async (): Promise<AppSettings> => {
        if (isDecoyMode()) return DECOY_APP_SETTINGS;
        await patchChainRef.current;
        if (isDecoyMode()) return DECOY_APP_SETTINGS;
        const generation = settingsMutationGenerationRef.current;
        const snapshot = await invoke<AppSettings>('get_settings');
        if (generation !== settingsMutationGenerationRef.current) {
            await patchChainRef.current;
            return appSettingsRef.current ?? snapshot;
        }
        return snapshot;
    }, [isDecoyMode]);
    const settingsWriter = useMemo(() => ({
        read: readSettingsSnapshot,
        patch: patchSettingsSnapshot,
        adopt: (patch: SettingsPatch) => writeSettings(() => ({ command: 'adopt_current_state', args: { patch } })),
        replace: (settings: AppSettings) => writeSettings(() => ({ command: 'set_settings', args: { settings } })),
        updateCurrent: (probe: Record<string, unknown>) => writeSettings(() => ({ command: 'update_current_state', args: { probe } })),
        import: (json: string) => writeSettings(() => ({ command: 'import_settings_cmd', args: { json } })),
    }), [patchSettingsSnapshot, writeSettings, readSettingsSnapshot]);
    settingsWriterRef.current = settingsWriter;
    const startupEligibility = useMemo<StartupEligibility>(() => ({
        hasVerifiedPaidEntitlement: (startupLicense?.licensed === true && startupLicense.valid === true)
            || startupLicense?.trial_active === true,
        isProInstalled: false,
        isProConfigured: !import.meta.env.DEV,
        autoUpdateEnabled: appSettings?.app?.autoUpdate ?? true,
        meshEnabled: appSettings?.app?.fleet?.enabled === true,
        dependenciesEnabled: true,
        hasIdleWindow: false,
    }), [appSettings?.app?.autoUpdate, appSettings?.app?.fleet?.enabled, startupLicense]);
    const startupEligibilityRef = useRef(startupEligibility);
    useEffect(() => { startupEligibilityRef.current = startupEligibility; }, [startupEligibility]);

    // Initial Load
    // KT: Run startup as an explicit sequence instead of clock-based phases.
    // That keeps the app from advancing to the next step before the previous
    // step has actually finished on slower machines.
    useEffect(() => {
        let cancelled = false;
        const timers: ReturnType<typeof setTimeout>[] = [];
        const idleCallbacks: number[] = [];

        const scheduleAfter = (delayMs: number, task: () => void) => {
            const timer = setTimeout(() => {
                if (!cancelled) task();
            }, delayMs);
            timers.push(timer);
        };

        const scheduleWhenIdle = (delayMs: number, task: () => void) => {
            scheduleAfter(delayMs, () => {
                if (cancelled) return;
                const win = window as Window & {
                    requestIdleCallback?: (callback: () => void, options?: { timeout: number }) => number;
                    cancelIdleCallback?: (handle: number) => void;
                };
                if (typeof win.requestIdleCallback === 'function') {
                    const handle = win.requestIdleCallback(() => {
                        if (!cancelled) task();
                    }, { timeout: 15_000 });
                    idleCallbacks.push(handle);
                } else {
                    scheduleAfter(2_000, task);
                }
            });
        };

        const runStartupSequence = async () => {
            // Emit a startup phase. Also stash the latest on a window global so the
            // SplashScreen (which mounts AFTER the StartupAuthGate PIN check resolves,
            // i.e. potentially after these fire) can seed its phase text on mount
            // instead of missing early events.
            const emitProgress = (pct: number, phase: string) => {
                (window as Window & { __wcStartupProgress?: { pct: number; phase: string } }).__wcStartupProgress = { pct, phase };
                window.dispatchEvent(new CustomEvent('startup-progress', { detail: { pct, phase } }));
            };

            emitProgress(10, 'reading configuration');
            const cached = await runStartupJob({
                id: 'settings-cache', priority: 'critical', cost: 'light', timeoutMs: 1_500,
                run: (signal) => initSettings(false, undefined, signal),
            });
            if (cancelled) return;
            if (settingsRecoveryMessageRef.current) {
                setStartupError(settingsRecoveryMessageRef.current);
                return;
            }
            let hydratedSettings = cached.outcome === 'completed' ? cached.value : null;
            if (cached.outcome !== 'completed' || !cached.value) {
                // Reuse the native read if it is still pending; retry only the
                // consumer with a bounded budget. Failure stays on the splash,
                // with an explicit retry instead of an empty dashboard.
                setStartupDataState('stale');
                const continuedHydration = await continueStartupSettingsHydration(
                    signal => initSettings(false, undefined, signal),
                    () => {
                        if (cancelled) return false;
                        setStartupDataState('waiting');
                    },
                );
                hydratedSettings = continuedHydration.outcome === 'ready'
                    ? continuedHydration.value
                    : null;
                if (cancelled || continuedHydration.outcome === 'cancelled') return;
                if (settingsRecoveryMessageRef.current) {
                    setStartupError(settingsRecoveryMessageRef.current);
                    return;
                }
                if (!hydratedSettings) {
                    setStartupError(settingsFailureMessageRef.current ?? getStartupSettingsFailureMessage(null));
                    return;
                }
            }

            const cachedInventoryAt = appSettingsRef.current?.current?.apps?.inventory?.lastScanAt;
            setPackageUpdateCatalogInventoryFresh(!isAppInventoryRefreshDue(cachedInventoryAt));

            // Cached settings are enough to begin the native readiness check,
            // but not enough to reveal the shell. Otherwise a cached launch
            // shows a half-initialised dashboard while startup services and
            // current state are still loading.
            emitProgress(70, 'checking system readiness');
            reportStartupPhase('settings_cache_hydrated');
            setStartupDataState('refreshing');
            void runStartupJob({
                id: 'startup-status', priority: 'background', cost: 'expensive', timeoutMs: 20_000,
                run: (signal) => initializeApp(signal),
            }).then((result) => {
                if (cancelled) return;
                // The coordinator's bounded result is the readiness gate. A
                // failed or timed-out probe still releases the splash after its
                // safety limit, using the already-hydrated settings instead of
                // trapping the person behind a permanent loading screen.
                setStartupDataState(result.outcome === 'completed' && result.value === true ? 'ready' : 'stale');
                setStartupComplete(true);

                // Once the dashboard is usable, start the combined update
                // check at the first browser idle window. The startup
                // coordinator serializes this expensive scan behind the
                // readiness/system probes, while the shell remains interactive.
                if (
                    authMode !== 'decoy' &&
                    !packageUpdateStartupRequestedRef.current &&
                    getPackageUpdateInventorySnapshot().lastCheckedAt === null
                ) {
                    packageUpdateStartupRequestedRef.current = true;
                    scheduleWhenIdle(0, () => {
                        void runStartupJob({
                            id: 'package-updates',
                            priority: 'idle',
                            cost: 'expensive',
                            timeoutMs: 120_000,
                            run: async () => {
                                await waitForPackageOperation();
                                try {
                                    const existingPackageInventory = getPackageUpdateInventorySnapshot();
                                    if (existingPackageInventory.status === 'ready' && existingPackageInventory.inventory) {
                                        return existingPackageInventory.inventory;
                                    }
                                    const inventoryAtStart = appSettingsRef.current?.current?.apps?.inventory?.lastScanAt;
                                    if (isAppInventoryRefreshDue(inventoryAtStart)) {
                                        setPackageUpdateCatalogInventoryFresh(false);
                                        await runAppInventoryScan(true);
                                        // The public refresh has a UI timeout;
                                        // wait for native work to finish before
                                        // probing Winget and other managers.
                                        await waitForAppInventoryScan();
                                    }
                                    return await runPackageUpdateInventoryCheck(() => packageUpdatesInventory());
                                } finally {
                                    releasePackageOperation();
                                }
                            },
                        }).then((packageResult) => {
                            if (packageResult.outcome === 'failed') {
                                console.warn('Startup package update check failed.');
                            }
                        });
                    });
                }
            });

            emitProgress(95, 'refreshing system data');

            const dependencyStep = getStartupStaggerStep("dependencies");
            scheduleAfter(dependencyStep.delayMs, () => {
                void refreshBranding();
                if (canRunStartupJob('dependencies', startupEligibilityRef.current)) {
                    void runStartupJob({ id: 'dependencies', priority: 'background', cost: 'expensive', timeoutMs: 20_000, run: () => refreshDependencies(true) });
                }
            });

            // Pre-warm mesh status in background so the Private Mesh panel
            // has a cached value ready when the user first opens it.
            const meshStep = getStartupStaggerStep("mesh");
            scheduleAfter(meshStep.delayMs, () => {
                if (canRunStartupJob('mesh-status', startupEligibilityRef.current)) {
                    void runStartupJob({ id: 'mesh-status', priority: 'background', cost: 'light', timeoutMs: 8_000, run: () => refreshMesh(true) });
                }
            });

            // Keep the settings and hardware probes in the same expensive lane.
            // Previously Get-SystemInfo bypassed the coordinator, then ran again
            // on dashboard entry while the startup probes were still busy.
            const sysInfoDelay = deviceCacheWarm ? 15_000 : 1_500;
            scheduleAfter(sysInfoDelay, () => {
                void runStartupJob({
                    id: 'system-probe', priority: 'background', cost: 'expensive', timeoutMs: 30_000,
                    run: async (signal) => {
                        await systemProbeStoreRef.current.refresh(
                            () => initSettings(true, hydratedSettings ?? undefined, signal), signal,
                        );
                        if (cancelled || signal.aborted) return;
                        const res = await getSystemInfo();
                        if (cancelled || signal.aborted || !res.success || !res.data) return;
                        const incoming = res.data;
                        setSystemInfo(prev => ({
                            ...incoming,
                            cpuUsage: prev?.cpuUsage ?? incoming.cpuUsage ?? 0,
                            cpuTemp: prev?.cpuTemp ?? incoming.cpuTemp ?? 0,
                            ramUsage: prev?.ramUsage ?? incoming.ramUsage ?? 0,
                            disks: mergeDiskHealth(incoming.disks ?? [], smartHealthCache),
                        }));
                        await persistProbeToSettings({ systemInfo: incoming });
                    },
                }).then((result) => {
                    if (!cancelled && result.outcome === 'completed') reportStartupPhase('fresh_system_probe_complete');
                });
            });

            // Do not block startup completion on winget inventory. It is the
            // heaviest startup probe, so wait for an idle window after the
            // dashboard has rendered and lighter checks have had their turn.
            const inventoryStep = getStartupStaggerStep("inventory");
            scheduleWhenIdle(inventoryStep.delayMs, () => {
                const cachedInventoryAt = appSettingsRef.current?.current?.apps?.inventory?.lastScanAt;
                const inventoryRefreshDue = isAppInventoryRefreshDue(cachedInventoryAt);
                if (
                    inventoryRefreshDue &&
                    canRunStartupJob('app-inventory', { ...startupEligibilityRef.current, hasIdleWindow: true })
                ) {
                    void runStartupJob({ id: 'app-inventory', priority: 'idle', cost: 'expensive', timeoutMs: APP_INVENTORY_SOFT_TIMEOUT_MS, run: async () => {
                        await waitForPackageOperation();
                        try {
                            const latestCachedInventoryAt = appSettingsRef.current?.current?.apps?.inventory?.lastScanAt;
                            if (isAppInventoryRefreshDue(latestCachedInventoryAt)) {
                                await runAppInventoryScan(true);
                                // The public refresh returns after its UI timeout. Keep
                                // the coordinator occupied until native scanning drains.
                                await appInventoryBackendInFlightRef.current;
                            }
                        } finally {
                            releasePackageOperation();
                        }
                    } })
                        .then((result) => {
                            // A frontend timeout cannot kill winget/native work.
                            // Do not claim idle while that underlying operation drains.
                            if (result.outcome === 'completed' || result.outcome === 'failed') {
                                reportStartupPhase('background_idle');
                            }
                        });
                } else {
                    reportStartupPhase('background_idle');
                }
            });
        };

        runStartupSequence().catch((err) => {
            console.error('Startup sequence failed:', err);
            if (!cancelled) {
                setStartupDataState('stale');
                setStartupError('WinCommander could not finish loading. Retry to continue.');
            }
        });

        return () => {
            cancelled = true;
            timers.forEach((timer) => clearTimeout(timer));
            const win = window as Window & { cancelIdleCallback?: (handle: number) => void };
            if (typeof win.cancelIdleCallback === 'function') {
                idleCallbacks.forEach((handle) => win.cancelIdleCallback!(handle));
            }
        };
    }, [authMode, initializeApp, initSettings, packageUpdatesInventory, refreshMesh, runAppInventoryScan, waitForAppInventoryScan, refreshDependencies, refreshBranding, getSystemInfo, mergeDiskHealth, persistProbeToSettings, runStartupJob, startupAttempt]);

    const ctx = useMemo(() => ({
        systemInfo,
        meshInstalled,
        meshStatus,
        defenderStatus,
        updateStatus,
        networkBlocklistStatus,
        networkDnsStatus,
        encryptionStatus: authMode === "decoy" ? null : encryptionStatus,
        vaultStatusError: authMode === "decoy" ? null : vaultStatusError,
        vaultManualRefreshing,
        productivityStatus,
        // KT: in decoy mode return inert fake data so panels show a plausible PC, not a blank install
        appInventory: authMode === "decoy" ? DECOY_INVENTORY : appInventory,
        appSettings: authMode === "decoy" ? DECOY_APP_SETTINGS : staffSettings,
        personalSettingsStatus: authMode === "decoy" ? null : personalSettingsStatus,
        patchAppSettings,
        refreshSettings,
        retryPersonalSettingsRecovery,
        dependencyStatus,
        depCacheAge,
        forceRefreshDeps,
        loading,
        startupComplete,
        startupError,
        retryStartup,
        startupDataState,
        refreshAll,
        refreshSystem,
        refreshHardening,
        refreshPrivacy,
        refreshDashboard,
        refreshNetwork,
        refreshMesh,
        markMeshInstalled,
        refreshBranding,
        refreshVault,
        refreshProductivity,
        runAppInventoryScan,
        waitForAppInventoryScan,
        refreshDependencies,
        refreshDriveHealth,
        runStartupJob,
    }), [
        systemInfo,
        meshInstalled,
        meshStatus,
        defenderStatus,
        updateStatus,
        networkBlocklistStatus,
        networkDnsStatus,
        encryptionStatus,
        vaultStatusError,
        vaultManualRefreshing,
        productivityStatus,
        appInventory,
        authMode,
        staffSettings,
        personalSettingsStatus,
        patchAppSettings,
        refreshSettings,
        retryPersonalSettingsRecovery,
        dependencyStatus,
        depCacheAge,
        forceRefreshDeps,
        loading,
        startupComplete,
        startupError,
        retryStartup,
        startupDataState,
        refreshAll,
        refreshSystem,
        refreshHardening,
        refreshPrivacy,
        refreshDashboard,
        refreshNetwork,
        refreshMesh,
        markMeshInstalled,
        refreshBranding,
        refreshVault,
        refreshProductivity,
        runAppInventoryScan,
        waitForAppInventoryScan,
        refreshDependencies,
        refreshDriveHealth,
        runStartupJob,
    ]);

    return (
        <AppContext.Provider value={ctx}>
            <SettingsWriteContext.Provider value={settingsWriter}>{children}</SettingsWriteContext.Provider>
        </AppContext.Provider>
    );
};

export const useAppState = () => {
    const context = useContext(AppContext);
    if (!context) {
        throw new Error('useAppState must be used within an AppProvider');
    }
    return context;
};

// Providers which only enhance presentation may be refreshed independently by
// Vite.  They must not turn a temporary provider-boundary mismatch into a
// full-window crash; callers that require application state should continue to
// use useAppState above.
export const useOptionalAppState = () => useContext(AppContext);
