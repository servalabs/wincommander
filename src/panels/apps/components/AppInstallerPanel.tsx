import { Card, Button, Checkbox, InputGroup, Icon, Spinner } from "@/components/ui/bp";
import { useMemo, useState, useEffect, useCallback, useRef, useSyncExternalStore, type ReactNode } from "react";
import { motion } from "framer-motion";
import useBackend from "../../../hooks/useBackend";
import { useAppState } from "../../../context/AppContext";
import { reportSettingsWriteFailure } from "../../../lib/settingsWriteRecovery";
import { isPrivilegedWriteBlocked, MACHINE_SCOPE_ELEVATION_MESSAGE } from "../../../lib/machineScopeElevation";
import { beginOperation, runOperation } from "../../../context/OperationContext";
import { claimFreeAppUpdates, clearAppUpdatesQueued, isAppUpdateQueued } from "../../../lib/appUpdateQueue";
import { releasePackageOperation, runQueuedPackageOperation, tryAcquirePackageOperation, waitForPackageOperation } from "../../../lib/packageOperationLock";
import { recordPackageActivity, setPackageActivityStatus, usePackageActivities } from "../../../lib/packageActivityStore";
import { showWarning, showError, showSuccess, showInfo } from "../../../utils/toast";
import AppIcon from "./AppIcon";
import EnginesSection from "./EnginesSection";
import { cn } from "../../../lib/utils";
import { Tabs, TabsContent, TabsList, TabsTrigger } from "../../../components/ui/tabs";
// staggerDelay caps per-item delay so large lists never animate for seconds.
import { staggerDelay } from "../../../components/shared/AnimatedList";
import { DURATION_S, EASE } from "../../../components/shared/motion";
import SuccessFill from "../../../components/shared/SuccessFill";
import { collectUnifiedPackageUpdates } from "../packageUpdateDisplay";
import { formatInstallSummary, readInstallResultStatus, startInstallPool, type InstallPool } from "../installQueue";
import { resolveRemovalOutcome } from "../removalOutcome";
import { getPackageUpdateInventorySnapshot, subscribeToPackageUpdateInventory } from "../../../lib/packageUpdateInventoryStore";
import './AppInstallerPanel.css';


declare global {
  interface Window {
    __pendingAppInstall?: string[];
    __pendingAppsInstallView?: "updates";
  }
}

interface AppItem {
  id: string;
  name: string;
  description: string;
  category: string;
  installed?: boolean;
  updateAvailable?: boolean;
  version?: string;
  availableVersion?: string;
  iconData?: string | null;
}

// LEARNING: UpgradeItem is the local UI shape for "other updates" (non-manifest apps with
// pending upgrades). Derived from AppInventorySnapshot.pendingUpdates.
interface UpgradeItem {
  id: string;
  name?: string;
  version?: string;
  availableVersion?: string;
  source?: string;
  iconData?: string | null;
}

export type AppInstallerStatus = {
  wingetStatus: "checking" | "installed" | "not-installed" | "installing" | "failed";
  vulnerabilityTone: string;
  vulnerabilityText: string;
};

// Navigation unmounts this panel; package work must not disappear with it.
const coveredInstallIds = new Set<string>();
type PendingInstall = {
  packageId: string;
  activityId: string;
  /** Index of the already-visible Processes row; null until the operation exists. */
  operationStepIndex: number | null;
};

const pendingInstallIds: PendingInstall[] = [];
const activeInstallActivityIds = new Set<string>();
let installWorkerRunning = false;
let activeInstallOperation: ReturnType<typeof beginOperation> | null = null;
let activeInstallPool: InstallPool | null = null;

const CATEGORY_TABS = [
  { id: "all", label: "All" },
  { id: "engines", label: "Engines" },
  { id: "basic", label: "Basic" },
  { id: "power-user", label: "Advanced" },
  { id: "privacy", label: "Privacy" },
  { id: "developer", label: "Developer" },
  { id: "system-info", label: "System" },
] as const;

function mapCategoryToTab(category: string): string {
  const normalized = category.trim().toLowerCase();

  if (["bench-mon", "bench", "monitor", "monitoring", "system-info", "system", "repair"].includes(normalized)) {
    return "system-info";
  }
  if (["privacy"].includes(normalized)) {
    return "privacy";
  }
  if (["dev", "developer"].includes(normalized)) {
    return "developer";
  }
  if (["power"].includes(normalized)) {
    return "power-user";
  }
  if (["base", "kid", "misc", "teams"].includes(normalized)) {
    return "basic";
  }

  if (normalized.includes("privacy")) return "privacy";
  if (normalized.includes("dev")) return "developer";
  if (normalized.includes("power")) return "power-user";
  if (normalized.includes("bench") || normalized.includes("monitor") || normalized.includes("repair") || normalized.includes("system")) {
    return "system-info";
  }

  return "basic";
}

function AppInstallerPanel({
  updatesTools,
  refreshControls,
  onStatusChange,
}: {
  updatesTools?: ReactNode;
  refreshControls?: ReactNode;
  onStatusChange?: (status: AppInstallerStatus) => void;
}) {
  const { appInventory, runAppInventoryScan, waitForAppInventoryScan, patchAppSettings, forceRefreshDeps, systemInfo } = useAppState();
  const packageSnapshot = useSyncExternalStore(subscribeToPackageUpdateInventory, getPackageUpdateInventorySnapshot, getPackageUpdateInventorySnapshot);
  const needsElevation = isPrivilegedWriteBlocked(true, systemInfo?.isAdmin);
  const [selectedCategory, setSelectedCategory] = useState("all");
  const [searchQuery, setSearchQuery] = useState("");
  const appsGridRef = useRef<HTMLDivElement>(null);
  const [selectedApps, setSelectedApps] = useState<Set<string>>(new Set());
  const [installedApps, setInstalledApps] = useState<Set<string>>(new Set());
  const [updateAvailableApps, setUpdateAvailableApps] = useState<Set<string>>(new Set());
  const [otherUpgrades, setOtherUpgrades] = useState<UpgradeItem[]>([]);
  // KT: Per-id install state. The previous single boolean toggled `loading` on
  // every install button at once — clicking download on one card put every
  // other card's button into the loading state too (and BlueprintJS's
  // .bp5-loading overlay rendered as a visible dark box in dark mode).
  // Keep the durable activity journal as the source of truth for cards and
  // queue recovery, but do not repeat it as a large page-level history. The
  // operation/progress notification is the place users follow a running job.
  const activePackageActivities = usePackageActivities().filter(item => item.status === "queued" || item.status === "running");
  const installing = activePackageActivities.some(item => item.kind === "install");
  // Ids that finished installing THIS session — drives a one-shot wc-app-pop
  // on the row. Cleared shortly after so the pop fires exactly once.
  const [justInstalledIds, setJustInstalledIds] = useState<Set<string>>(new Set());
  const [apps, setApps] = useState<AppItem[]>([]);
  const [appsLoading, setAppsLoading] = useState(!appInventory);
  const inventoryScanRequestedRef = useRef(false);
  const wingetCheckRequestedRef = useRef(false);
  const [wingetStatus, setWingetStatus] = useState<"checking" | "installed" | "not-installed" | "installing" | "failed">("checking");
  const [upgradingApp, setUpgradingApp] = useState<string | null>(null);
  const [localLoadingMap, setLocalLoadingMap] = useState<Record<string, boolean>>({});
  // Inner sub-tabs for the catalog grid — replaces the old collapsible
  // "UPDATES AVAILABLE" / "INSTALLED (N)" dividers now that each state is its
  // own tab (Radix mount/unmount stands in for expand/collapse).
  const [installerView, setInstallerView] = useState<"not-installed" | "updates" | "installed">("not-installed");
  // Default to false so the REMOVE buttons stay hidden until detection
  // confirms the app is actually installed. Defaulting to true caused a
  // visible flicker on first paint where the buttons appeared, then
  // disappeared when the testEdgeInstalled / testOneDriveInstalled
  // probes came back negative.
  const [edgeInstalled, setEdgeInstalled] = useState(false);
  const [oneDriveInstalled, setOneDriveInstalled] = useState(false);
  const [teamsInstalled, setTeamsInstalled] = useState(false);

  const {
    installWingetApps,
    upgradeApp,
    // LEGACY (commented for visibility/collaboration): bulk updater replaced by per-package sequential queue.
    // upgradeAllApps,
    getAppInventory,
    testWingetInstalled,
    installWinget,
    removeEdge,
    removeOneDrive,
    removeTeams,
    testEdgeInstalled,
    testOneDriveInstalled,
    getTeamsStatus,
    error
  } = useBackend();

  useEffect(() => {
    const checkRemovalStatus = async () => {
      // KT: Parallelized — Edge, OneDrive, and Teams checks are independent.
      const [edge, oneDrive, teams] = await Promise.all([testEdgeInstalled(), testOneDriveInstalled(), getTeamsStatus()]);
      // Unknown / probe failure -> stay hidden. Showing a removal button
      // for an app that may not be installed is worse than missing one
      // for an app that is.
      if (edge.success) setEdgeInstalled(edge.data?.installed ?? false);
      if (oneDrive.success) setOneDriveInstalled(oneDrive.data?.installed ?? false);
      if (teams.success) setTeamsInstalled(teams.data?.installed ?? false);
    };
    checkRemovalStatus();
  }, [testEdgeInstalled, testOneDriveInstalled, getTeamsStatus]);

  const handleUpdateAll = async () => {
    if (needsElevation) { showError(MACHINE_SCOPE_ELEVATION_MESSAGE); return; }
    // LEGACY IMPLEMENTATION (commented for visibility/collaboration):
    // setLocalLoadingMap(prev => ({ ...prev, "updateAll": true }));
    // try {
    //   await runOperation("Update All Apps", [
    //     {
    //       label: "Checking package manager...",
    //       fn: async () => {
    //         const winget = await testWingetInstalled();
    //         if (!winget.success || winget.data?.status !== "installed") {
    //           await installWinget();
    //         }
    //       }
    //     },
    //     {
    //       label: "Upgrading all applications...",
    //       fn: async () => {
    //         const res = await upgradeAllApps();
    //         if (!res.success) throw new Error(res.error || "Upgrade all apps failed.");
    //       }
    //     },
    //     {
    //       label: "Refreshing app inventory...",
    //       fn: async () => {
    //         await runAppInventoryScan(true);
    //       }
    //     }
    //   ], { mode: 'sequential', failFast: false, accent: 'blue' });
    // } catch {
    //   // error shown in status bar by runOperation
    // } finally {
    //   setLocalLoadingMap(prev => ({ ...prev, "updateAll": false }));
    // }

    setLocalLoadingMap(prev => ({ ...prev, "updateAll": true }));
    // Claim the currently-known pending ids synchronously so the dashboard's
    // Fix All / Needs Attention drops them immediately.
    const mine = claimFreeAppUpdates((appInventory?.pendingUpdates ?? []).map((u) => u.id || ""));
    try {
      await runQueuedPackageOperation(async (wasQueued) => {
        if (wasQueued) showSuccess("Queued Update All; it will start after the current package operation finishes.");
      // ── Pre-flight (sequential) — package manager must be present
      // and inventory must be enumerated before we can spawn workers.
      const winget = await testWingetInstalled();
      if (!winget.success || winget.data?.status !== "installed") {
        const installRes = await installWinget();
        if (!installRes.success) {
          throw new Error(installRes.error || "Package manager is not available.");
        }
      }

      const inventoryRes = await getAppInventory();
      if (!inventoryRes.success || !inventoryRes.data) {
        throw new Error(inventoryRes.error || "Failed to build package upgrade queue.");
      }

      const packageQueue = new Map<string, string>();
      (inventoryRes.data.pendingUpdates ?? []).forEach((item) => {
        const id = (item.id || "").trim();
        if (!id || packageQueue.has(id)) return;
        // Skip ids already claimed by ANOTHER in-flight upgrade.
        if (isAppUpdateQueued(id) && !mine.includes(id)) return;
        packageQueue.set(id, (item.name || "").trim() || id);
      });

      const queueEntries = Array.from(packageQueue.entries());
      mine.push(...claimFreeAppUpdates(queueEntries.map(([id]) => id)));

      if (queueEntries.length === 0) {
        await runOperation("Update packages", [
          { label: "No pending package upgrades found", fn: async () => { } }
        ], { mode: 'sequential', accent: 'blue' });
        return;
      }

      // ── Upgrade steps run in PARALLEL. winget's internal store lock
      // still serializes on the OS side, but concurrent `winget upgrade`
      // invocations queue cooperatively and the operation bar shows all
      // rows progressing instead of one-at-a-time.
      const activities = new Map(queueEntries.map(([appId, name]) => [appId, recordPackageActivity({ packageId: appId, label: name, kind: "update" })]));
      const steps = queueEntries.map(([appId, name]) => ({
        label: `Upgrading ${name}`,
        fn: async () => {
          const activityId = activities.get(appId)!;
          setPackageActivityStatus(activityId, "running");
          const res = await upgradeApp(appId);
          if (!res.success) {
            const message = res.error || `Upgrade failed for ${name}.`;
            setPackageActivityStatus(activityId, "failed", message);
            throw new Error(message);
          }
          setPackageActivityStatus(activityId, "completed");
        }
      }));

      await runOperation(
        `Update ${queueEntries.length} Package${queueEntries.length === 1 ? "" : "s"}`,
        steps,
        { mode: 'parallel', failFast: false, accent: 'blue' }
      );

      // Single inventory refresh after all parallel upgrades finish.
      await runAppInventoryScan(true);
      }, undefined, () => clearAppUpdatesQueued(mine));
    } catch {
      // error shown in status bar by runOperation
    } finally {
      setLocalLoadingMap(prev => ({ ...prev, "updateAll": false }));
    }
  };

  const updatePackageQueue = useCallback(async (
    entries: Array<[string, string]>,
    title: string,
    loadingKey: string,
    afterDone?: () => void
  ) => {
    setLocalLoadingMap(prev => ({ ...prev, [loadingKey]: true }));
    const mine = claimFreeAppUpdates(entries.map(([id]) => id));
    // Only upgrade packages this call actually claimed — any id already in
    // flight from another update job (Update All / per-card) is skipped so the
    // same package can't be upgraded twice concurrently.
    const myEntries = entries.filter(([id]) => mine.includes(id));
    if (myEntries.length === 0) {
      showWarning("Those packages are already being updated.");
      setLocalLoadingMap(prev => ({ ...prev, [loadingKey]: false }));
      return;
    }
    try {
      await runQueuedPackageOperation(async (wasQueued) => {
        if (wasQueued) showSuccess(`Queued ${title}; it will start after the current package operation finishes.`);
      // Pre-flight outside the operation panel — package manager must be
      // present before any upgrade workers run.
      const winget = await testWingetInstalled();
      if (!winget.success || winget.data?.status !== "installed") {
        const installRes = await installWinget();
        if (!installRes.success) {
          throw new Error(installRes.error || "Package manager is not available.");
        }
      }

      // Upgrade steps run in parallel — one row per package in the
      // operation panel, all progressing concurrently.
      const activities = new Map(myEntries.map(([appId, name]) => [appId, recordPackageActivity({ packageId: appId, label: name, kind: "update" })]));
      const steps = myEntries.map(([appId, name]) => ({
        label: `Upgrading ${name}`,
        fn: async () => {
          const activityId = activities.get(appId)!;
          setPackageActivityStatus(activityId, "running");
          const res = await upgradeApp(appId);
          if (!res.success) {
            const message = res.error || `Upgrade failed for ${name}.`;
            setPackageActivityStatus(activityId, "failed", message);
            throw new Error(message);
          }
          setPackageActivityStatus(activityId, "completed");
        }
      }));

      await runOperation(title, steps, { mode: 'parallel', failFast: false, accent: 'blue' });

      // Single inventory refresh after all parallel upgrades finish.
      await runAppInventoryScan(true);
      afterDone?.();
      }, undefined, () => clearAppUpdatesQueued(mine));
    } catch {
      // error shown in status bar by runOperation
    } finally {
      setLocalLoadingMap(prev => ({ ...prev, [loadingKey]: false }));
    }
  }, [installWinget, runAppInventoryScan, testWingetInstalled, upgradeApp]);

  const runRemoval = async (key: string, fn: () => Promise<any>) => {
    if (needsElevation) { showError(MACHINE_SCOPE_ELEVATION_MESSAGE); return; }
    const name = key === "removeEdge" ? "Edge" : key === "removeTeams" ? "Teams" : "OneDrive";
    setLocalLoadingMap(prev => ({ ...prev, [key]: true }));
    const request: { error: string | null } = { error: null };
    try {
      // runOperation resolves (it never rejects) when a step fails, so the
      // outcome is read from `request` and the presence probe below.
      await runOperation(`Remove ${name}`, [
        {
          label: `Removing ${name}...`,
          fn: async () => {
            const res = await fn();
            if (!res.success) {
              const message: string = res.error || `Failed to remove ${name}.`;
              request.error = message;
              throw new Error(message);
            }
          }
        }
      ], { mode: 'sequential', accent: 'neutral' });
      // Only Edge's probe tracks the removed payload (msedge.exe); the
      // OneDrive probe sees the System32 setup stub that outlives an uninstall.
      const probe = key === "removeEdge" ? await testEdgeInstalled() : null;
      const outcome = resolveRemovalOutcome(name, request.error, probe?.success ? (probe.data?.installed ?? false) : null);
      if (key === "removeEdge") setEdgeInstalled(outcome.stillInstalled);
      if (key === "removeOneDrive") setOneDriveInstalled(outcome.stillInstalled);
      if (key === "removeTeams") setTeamsInstalled(outcome.stillInstalled);
      if (outcome.failureMessage) {
        void showError(outcome.failureMessage);
        return;
      }
      const removedFlag = key === "removeEdge" ? { edgeRemoved: true }
        : key === "removeTeams" ? { teamsRemoved: true }
        : { onedriveRemoved: true };
      patchAppSettings({ ideal: { apps: removedFlag } }).catch(reportSettingsWriteFailure);
      void showSuccess(`${name} removed.`, 4000, { kind: "notification" });
      // Reconcile the catalog with Windows after a successful removal. This
      // moves a removed curated package back to Not Installed without
      // touching the durable package activity queue/history. A failed
      // refresh is not a failed removal.
      await runAppInventoryScan(true).catch(() => undefined);
    } catch (err) {
      void showError(`Could not remove ${name}: ${err instanceof Error ? err.message : String(err)}`);
    } finally {
      setLocalLoadingMap(prev => ({ ...prev, [key]: false }));
    }
  };

  const installedManifestCount = installedApps.size;
  // Count every pending update, not just manifest apps — non-manifest ("other")
  // packages returned by the inventory scan are also visible in the list below.
  const outdatedInstalledCount = useMemo(() => collectUnifiedPackageUpdates([], appInventory).length, [appInventory]);
  const displayedUpdateCount = useMemo(() => collectUnifiedPackageUpdates(packageSnapshot.inventory?.managers ?? [], packageSnapshot.catalogInventoryFresh ? appInventory : null).length, [packageSnapshot, appInventory]);
  const vulnerabilityBadge = useMemo(() => {
    if (!packageSnapshot.inventory || !packageSnapshot.catalogInventoryFresh || packageSnapshot.error || packageSnapshot.inventory.cancelled || packageSnapshot.inventory.managers?.some(manager => manager.available && manager.error)) {
      return {
        tone: "is-neutral",
        text: "UPDATE CHECK INCOMPLETE",
        detail: "Refresh inventory to assess updates",
      };
    }

    // outdatedInstalledCount also counts pending updates for non-manifest
    // ("other") packages, which aren't part of installedManifestCount, so the
    // raw ratio can exceed 100% — clamp it to a sane percentage.
    const vulnerabilityScore = Math.min(100, Math.round((displayedUpdateCount / Math.max(1, installedManifestCount)) * 100));
    if (displayedUpdateCount === 0) {
      return {
        tone: "is-safe",
        text: "ALL APPS UP TO DATE",
        detail: "0 apps need updates",
      };
    }

    return {
      tone: vulnerabilityScore > 30 ? "is-risk" : "is-warning",
      text: `${displayedUpdateCount} UPDATE${displayedUpdateCount === 1 ? "" : "S"} AVAILABLE`,
      detail: "Includes updates from the package managers shown in Updates",
    };
  }, [installedManifestCount, displayedUpdateCount, packageSnapshot]);

  useEffect(() => {
    onStatusChange?.({
      wingetStatus,
      vulnerabilityTone: vulnerabilityBadge.tone,
      vulnerabilityText: vulnerabilityBadge.text,
    });
  }, [onStatusChange, vulnerabilityBadge.text, vulnerabilityBadge.tone, wingetStatus]);

  // Derive local state from appInventory (context) whenever it changes
  // LEARNING: appInventory is the single source of truth from Get-AppInventory.
  // It replaces the old contextAppStatus / contextUpgradeList / appManifest / installedApps.
  useEffect(() => {
    if (!appInventory) return;

    // Manifest apps → AppItem[]
    const manifestApps: AppItem[] = (appInventory.manifestApps || []).map(app => ({
      id: app.id,
      name: app.name,
      description: app.description || '',
      category: app.category || '',
      installed: app.installed,
      updateAvailable: app.updateAvailable,
      version: app.installedVersion ?? undefined,
      availableVersion: app.latestVersion ?? undefined,
      iconData: app.iconData ?? null,
    }));
    setApps(manifestApps);
    setInstalledApps(new Set(manifestApps.filter(a => a.installed).map(a => a.id)));
    setUpdateAvailableApps(new Set(manifestApps.filter(a => a.updateAvailable).map(a => a.id)));

    // Other upgrades = pending updates for non-manifest apps.
    // winget can report the same package id more than once (e.g. multiple
    // installed versions of a runtime), so dedupe by id to keep React keys
    // unique and avoid "two children with the same key" warnings.
    const manifestIds = new Set(manifestApps.map(a => a.id));
    const seenOther = new Set<string>();
    const other = (appInventory.pendingUpdates || [])
      .filter(u => u.id && !manifestIds.has(u.id))
      .filter(u => {
        if (seenOther.has(u.id)) return false;
        seenOther.add(u.id);
        return true;
      })
      .map(u => ({
        id: u.id,
        name: u.name ?? undefined,
        version: u.installedVersion ?? undefined,
        availableVersion: u.latestVersion ?? undefined,
        source: u.source ?? undefined,
        iconData: u.iconData ?? null,
      }));
    setOtherUpgrades(other);

    setAppsLoading(false);
  }, [appInventory]);

  useEffect(() => {
    // Check winget status on mount
    const checkWinget = async () => {
      const response = await testWingetInstalled();
      if (response.success && response.data) {
        setWingetStatus(response.data.status);
      } else {
        setWingetStatus("failed");
      }
    };

    // Entering Packages & Apps is an explicit request for the current machine
    // inventory. Keep the cached cards visible while the scan runs, but always
    // re-check after package work has drained: an app can be installed or
    // removed outside WinCommander moments after the last scan.
    if (!inventoryScanRequestedRef.current) {
      inventoryScanRequestedRef.current = true;
      void waitForPackageOperation().then(async () => {
        try {
          await waitForAppInventoryScan();
          await runAppInventoryScan(true);
          await waitForAppInventoryScan();
        }
        finally { releasePackageOperation(); }
      });
    }
    if (!wingetCheckRequestedRef.current) {
      wingetCheckRequestedRef.current = true;
      checkWinget();
    }
  }, [testWingetInstalled, appInventory, runAppInventoryScan, waitForAppInventoryScan]);

  useEffect(() => {
    const openUpdates = () => {
      if (window.__pendingAppsInstallView !== "updates") return;
      window.__pendingAppsInstallView = undefined;
      setInstallerView("updates");
    };
    openUpdates();
    window.addEventListener("apps-open-updates-tab", openUpdates);
    return () => window.removeEventListener("apps-open-updates-tab", openUpdates);
  }, []);

  // Toast notifications for winget status and backend errors (replaces inline callouts)
  useEffect(() => {
    if (wingetStatus === 'not-installed') {
      showWarning('Package manager not found — will be installed automatically on first run.');
    } else if (wingetStatus === 'failed') {
      showError('Package manager install failed. Run as Administrator and try again.');
    }
  }, [wingetStatus]);

  useEffect(() => {
    if (error) showError(error);
  }, [error]);

  // Auto-scroll to results grid when user types a search query
  useEffect(() => {
    if (searchQuery.trim() && appsGridRef.current) {
      appsGridRef.current.scrollIntoView({ behavior: 'smooth', block: 'start' });
    }
  }, [searchQuery]);

  const filteredApps = useMemo(() => {
    return apps
      .filter(app => {
        const isSearching = searchQuery.trim() !== "";
        const mappedCategory = mapCategoryToTab(app.category);
        const categoryMatches = isSearching
          || selectedCategory === "all"
          || mappedCategory === selectedCategory;
        const matchesSearch = !isSearching ||
          app.name.toLowerCase().includes(searchQuery.toLowerCase()) ||
          app.description.toLowerCase().includes(searchQuery.toLowerCase()) ||
          app.id.toLowerCase().includes(searchQuery.toLowerCase());
        return categoryMatches && matchesSearch;
      })
      .sort((a, b) => {
        // Priority: not installed (0) > updates (1) > installed (2)
        const aInstalled = installedApps.has(a.id);
        const bInstalled = installedApps.has(b.id);
        const aUpdate = updateAvailableApps.has(a.id);
        const bUpdate = updateAvailableApps.has(b.id);
        const aPriority = !aInstalled ? 0 : aUpdate ? 1 : 2;
        const bPriority = !bInstalled ? 0 : bUpdate ? 1 : 2;
        if (aPriority !== bPriority) return aPriority - bPriority;

        // In 'all' view, move developer/system utility apps lower within each group.
        if (selectedCategory === "all") {
          const aMapped = mapCategoryToTab(a.category);
          const bMapped = mapCategoryToTab(b.category);
          const aSpecial = aMapped === "developer" || aMapped === "system-info";
          const bSpecial = bMapped === "developer" || bMapped === "system-info";
          if (aSpecial && !bSpecial) return 1;
          if (!aSpecial && bSpecial) return -1;
        }

        return a.name.localeCompare(b.name);
      });
  }, [apps, selectedCategory, searchQuery, updateAvailableApps, installedApps]);

  const filteredOtherUpgrades = useMemo(() => {
    const query = searchQuery.trim().toLowerCase();
    if (!query) return otherUpgrades;
    return otherUpgrades.filter(u =>
      (u.name || u.id).toLowerCase().includes(query) ||
      u.id.toLowerCase().includes(query)
    );
  }, [otherUpgrades, searchQuery]);

  const toggleApp = useCallback((appId: string) => {
    setSelectedApps((prev) => {
      const next = new Set(prev);
      if (next.has(appId)) {
        next.delete(appId);
      } else {
        next.add(appId);
      }
      return next;
    });
  }, []);

  const selectAllInCategory = () => {
    setSelectedApps((prev) => {
      const next = new Set(prev);
      filteredApps.forEach(app => {
        if (!installedApps.has(app.id) || updateAvailableApps.has(app.id)) {
          next.add(app.id);
        }
      });
      filteredOtherUpgrades.forEach(item => next.add(item.id));
      return next;
    });
  };

  const clearSelection = () => {
    setSelectedApps(new Set());
  };

  const ensureWinget = useCallback(async () => {
    if (wingetStatus === "installed") {
      return true;
    }
    setWingetStatus("installing");
    const response = await installWinget();
    if (response.success) {
      setWingetStatus("installed");
      return true;
    }
    setWingetStatus("failed");
    return false;
  }, [installWinget, wingetStatus]);

  // ── Install queue ─────────────────────────────────────────────────
  // One worker owns the package lock for as long as anything is left to
  // install, and drains a shared pending list. Asking to install more while a
  // run is in flight APPENDS to that same run and the same task row — there is
  // no separate "schedule" step to press (2026-07-26 fix: the old FIFO batch
  // queue needed an explicit SCHEDULE click, and a single-card install during a
  // run was refused outright by the package lock, so the second app silently
  // never installed).
  //
  // coveredIds is the SYNCHRONOUS source of truth for "the running worker
  // already has this id". installingIds is state and two clicks landing in the
  // same tick would both read its pre-click value, enqueueing the app twice.
  const installApps = useCallback(async (appIds: string[]) => {
    if (needsElevation) { showError(MACHINE_SCOPE_ELEVATION_MESSAGE); return; }
    const uniqueIds = Array.from(new Set(appIds))
      .filter(id => !installedApps.has(id) && !coveredInstallIds.has(id));
    if (uniqueIds.length === 0) {
      showWarning("Those apps are already installed, or already in the running install.");
      return;
    }

    const queued: PendingInstall[] = uniqueIds.map(packageId => ({
      packageId,
      activityId: recordPackageActivity({ packageId, label: apps.find(app => app.id === packageId)?.name || packageId, kind: "install" }),
      operationStepIndex: null,
    }));
    const packageName = (packageId: string) => apps.find(app => app.id === packageId)?.name || packageId;
    const requestedNames = uniqueIds.map(packageName);
    queued.forEach(item => coveredInstallIds.add(item.packageId));
    queued.forEach(item => activeInstallActivityIds.add(item.activityId));
    pendingInstallIds.push(...queued);
    setSelectedApps(new Set());

    // A run is already in flight — its drain loop picks these up next.
    if (installWorkerRunning) {
      // Make the new requests visible immediately as queued rows in the
      // global Processes menu. They stay idle until the worker reaches them.
      if (activeInstallOperation) {
        const base = activeInstallOperation.reserve(queued.map(({ packageId }) => `Installing ${apps.find(app => app.id === packageId)?.name || packageId}`));
        if (base >= 0) queued.forEach((item, index) => { item.operationStepIndex = base + index; });
      }
      // Use free worker slots now instead of waiting for a busy one.
      activeInstallPool?.topUp();
      void showInfo(`Added ${requestedNames.join(", ")} to the running install queue.`, 4000, { kind: "notification" });
      return;
    }

    // A different package operation owns the manager (Update All, selected
    // updates, or a package scan). Keep this install job in the global FIFO
    // instead of rejecting it: its worker will begin as soon as that operation
    // releases the shared lock.
    const startsImmediately = tryAcquirePackageOperation();
    installWorkerRunning = true;
    if (!startsImmediately) {
      void showInfo(`Queued installation for ${requestedNames.join(", ")}. It will start after the current package operation finishes.`, 4000, { kind: "notification" });
      await waitForPackageOperation();
    } else {
      void showInfo(`Preparing to install ${requestedNames.join(", ")}…`, 4000, { kind: "notification" });
    }
    const operationTitle = uniqueIds.length === 1 ? `Installing ${requestedNames[0]}` : "Installing apps";
    const op = beginOperation(operationTitle, { accent: 'blue' });
    activeInstallOperation = op;
    // Reserve every app already in the FIFO before package-manager setup. The
    // Processes menu can therefore show the complete queue from the first
    // moment, while each row remains visibly queued until its install starts.
    const initialBase = op.reserve(pendingInstallIds.map(({ packageId }) => `Installing ${apps.find(app => app.id === packageId)?.name || packageId}`));
    if (initialBase >= 0) {
      pendingInstallIds.forEach((item, index) => { item.operationStepIndex = initialBase + index; });
    }
    // installedIds: every app that ended up present (moves its card).
    // The summary counts fresh installs and already-present apps separately.
    const installedIds = new Set<string>();
    const freshlyInstalledIds: string[] = [];
    let alreadyInstalledCount = 0;
    let rebootRequiredCount = 0;
    const installErrors: Array<{ name: string; message: string }> = [];
    let installBatchFinished = false;
    try {
      // ── Pre-flight (sequential) — package manager must be present
      // before any install step starts.
      const ready = await ensureWinget();
      if (!ready) throw new Error("Package manager is not available.");

      // ── Install steps run in PARALLEL through a bounded pool (see
      // installQueue.ts). Each app is its own backend call, so one app's
      // failure or timeout only fails its own row. The pool drains the live
      // pending list, so apps added mid-run join the running workers; the
      // outer loop catches any added after the last worker finished.
      while (pendingInstallIds.length > 0) {
        if (pendingInstallIds.length === 1) {
          void showInfo(`Installing ${packageName(pendingInstallIds[0].packageId)}…`, 4000, { kind: "notification" });
        } else if (installedIds.size === 0) {
          void showInfo(`Installing ${pendingInstallIds.length} apps…`, 4000, { kind: "notification" });
        }
        const pool = startInstallPool(pendingInstallIds, ({ packageId, activityId, operationStepIndex }) => op.runReserved([{
          index: operationStepIndex ?? -1,
          fn: async () => {
            setPackageActivityStatus(activityId, "running");
            const response = await installWingetApps([packageId]);
            if (!response.success) {
              const message = response.error || "Install failed.";
              installErrors.push({ name: packageName(packageId), message });
              setPackageActivityStatus(activityId, "failed", message);
              activeInstallActivityIds.delete(activityId);
              throw new Error(message);
            }
            const resultStatus = readInstallResultStatus(response.data, packageId);
            if (resultStatus === "already-installed") alreadyInstalledCount += 1;
            else freshlyInstalledIds.push(packageId);
            if (resultStatus === "installed-reboot-required") rebootRequiredCount += 1;
            setPackageActivityStatus(activityId, "completed");
            activeInstallActivityIds.delete(activityId);
            installedIds.add(packageId);
            // Move a successful install immediately. Waiting for the full
            // inventory refresh made the same app remain in the install grid
            // long enough to invite duplicate clicks and look duplicated.
            const id = packageId;
            setInstalledApps(prev => new Set(prev).add(id));
            setUpdateAvailableApps(prev => {
              const next = new Set(prev);
              next.delete(packageId);
              return next;
            });
            setSelectedApps(prev => {
              const next = new Set(prev);
              next.delete(packageId);
              return next;
            });
            setApps(prev => prev.map(app => app.id === packageId
              ? { ...app, installed: true, updateAvailable: false }
              : app));
            if (uniqueIds.length === 1) setInstallerView("installed");
            // One-shot "just installed" pop on this row. Cleared after the
            // animation window so re-renders don't replay it.
            setJustInstalledIds(prev => new Set(prev).add(packageId));
            setTimeout(() => {
              setJustInstalledIds(prev => {
                if (!prev.has(packageId)) return prev;
                const next = new Set(prev);
                next.delete(packageId);
                return next;
              });
            }, 600);
          },
        }]));
        activeInstallPool = pool;
        await pool.done;
        activeInstallPool = null;
      }
      installBatchFinished = true;

      // Refresh both the packages list and the engine dependency status so the
      // Engines section reflects newly installed CLI tools (e.g. es.exe for search).
      await Promise.all([runAppInventoryScan(true), forceRefreshDeps()]);
      const summary = formatInstallSummary(
        { installed: freshlyInstalledIds.length, alreadyInstalled: alreadyInstalledCount, rebootRequired: rebootRequiredCount },
        freshlyInstalledIds.length === 1 ? packageName(freshlyInstalledIds[0]) : undefined,
      );
      if (summary) void showSuccess(summary, 4000, { kind: "notification" });
      if (installErrors.length === 1) {
        void showError(`Could not install ${installErrors[0].name}: ${installErrors[0].message}`);
      } else if (installErrors.length > 1) {
        void showError(`${installErrors.length} app installations failed. ${installErrors[0].name}: ${installErrors[0].message}`);
      }
    } catch (err) {
      // Pre-flight failures happen before a per-package step is entered.
      // Finalize every remaining journal row so it cannot masquerade as a
      // live queue when the user returns to this panel.
      activeInstallActivityIds.forEach(activityId => setPackageActivityStatus(activityId, "failed", "Package operation did not start."));
      activeInstallActivityIds.clear();
      // Pre-flight failures never reached a task row under the old code, so
      // "winget is missing" failed completely silently before the operation
      // had a row. Per-package failures are reported after all reserved steps.
      const detail = err instanceof Error ? err.message : "Install failed.";
      if (installBatchFinished) {
        const installFailure = installErrors.length
          ? ` ${installErrors.length} install${installErrors.length === 1 ? "" : "s"} failed; ${installErrors[0].name}: ${installErrors[0].message}`
          : "";
        const outcome = installedIds.size
          ? `${installedIds.size} app${installedIds.size === 1 ? " was" : "s were"} installed,`
          : "No apps were installed;";
        const message = `${outcome} the follow-up app and engine refresh failed: ${detail}.${installFailure}`;
        if (installErrors.length || installedIds.size === 0) void showError(message);
        else void showWarning(message);
      } else if (installedIds.size > 0) {
        void showError(`${installedIds.size} app${installedIds.size === 1 ? " was" : "s were"} installed; another install failed: ${detail}`);
      } else {
        void showError(uniqueIds.length === 1
          ? `${requestedNames[0]} installation failed: ${detail}`
          : `App installation failed: ${detail}`);
      }
    } finally {
      op.finish();
      activeInstallOperation = null;
      activeInstallPool = null;
      installWorkerRunning = false;
      pendingInstallIds.length = 0;
      coveredInstallIds.clear();
      releasePackageOperation();
    }
  }, [ensureWinget, installWingetApps, installedApps, runAppInventoryScan, forceRefreshDeps, apps, needsElevation]);

  const handleInstall = async () => {
    await installApps(Array.from(selectedApps).filter(id => !installedApps.has(id)));
  };

  const handleUpgradeSingle = async (appId: string, e?: React.MouseEvent) => {
    if (e) e.stopPropagation();
    if (needsElevation) { showError(MACHINE_SCOPE_ELEVATION_MESSAGE); return; }
    const app = apps.find(a => a.id === appId);
    const other = otherUpgrades.find(u => u.id === appId);
    const friendlyName = app?.name || other?.name || appId;
    const mine = claimFreeAppUpdates([appId]);
    // Already being updated by another job (Update All / Update Selected) —
    // don't enqueue a duplicate upgrade for the same package.
    if (mine.length === 0) {
      showWarning(`${friendlyName} is already being updated.`);
      return;
    }
    const activityId = recordPackageActivity({ packageId: appId, label: friendlyName, kind: "update" });
    setUpgradingApp(appId);
    try {
      await runQueuedPackageOperation(async (wasQueued) => {
        if (wasQueued) showSuccess(`Queued ${friendlyName}; it will start after the current package operation finishes.`);
        await runOperation(`Upgrade ${friendlyName}`, [
        {
          label: "Checking package manager...",
          fn: async () => {
            const ready = await ensureWinget();
            if (!ready) throw new Error("Package manager is not available.");
          }
        },
        {
          label: `Upgrading ${friendlyName}...`,
          fn: async () => {
            setPackageActivityStatus(activityId, "running");
            const response = await upgradeApp(appId);
            if (!response.success) {
              const message = response.error || `Upgrade failed for ${friendlyName}.`;
              setPackageActivityStatus(activityId, "failed", message);
              throw new Error(message);
            }
            setPackageActivityStatus(activityId, "completed");
          }
        },
        {
          label: "Refreshing app inventory...",
          fn: async () => {
            await runAppInventoryScan(true);
          }
        }
        ], { mode: 'sequential', failFast: false, accent: 'blue' });
      }, undefined, () => clearAppUpdatesQueued(mine));
    } catch {
      // error shown in status bar by runOperation
    } finally {
      setUpgradingApp(null);
    }
  };

  const selectedUpdateIds = Array.from(selectedApps).filter(id =>
    updateAvailableApps.has(id) || otherUpgrades.some(item => item.id === id)
  );
  const otherUpgradeIds = new Set(otherUpgrades.map(u => u.id));
  const selectedInstallIds = Array.from(selectedApps).filter(id => !installedApps.has(id) && !otherUpgradeIds.has(id));
  const handleUpdateSelected = () => {
    if (needsElevation) { showError(MACHINE_SCOPE_ELEVATION_MESSAGE); return; }
    const entries = selectedUpdateIds.map(id => {
      const app = apps.find(item => item.id === id);
      const other = otherUpgrades.find(item => item.id === id);
      return [id, app?.name || other?.name || id] as [string, string];
    });
    if (entries.length === 0) return;
    void updatePackageQueue(
      entries,
      `Update ${entries.length} Selected Package${entries.length === 1 ? "" : "s"}`,
      "updateSelected",
      () => {
        setSelectedApps(prev => {
          const next = new Set(prev);
          entries.forEach(([id]) => next.delete(id));
          return next;
        });
      }
    );
  };

  useEffect(() => {
    const pending = window.__pendingAppInstall;
    if (pending && pending.length > 0 && !appsLoading) {
      window.__pendingAppInstall = undefined;
      installApps(pending);
    }
  }, [appsLoading, installApps]);

  useEffect(() => {
    const handleAppsInstallMissing = (event: Event) => {
      const detail = (event as CustomEvent<{ appIds?: string[] }>).detail;
      const ids = detail?.appIds || window.__pendingAppInstall || [];
      if (ids.length > 0) {
        if (appsLoading) {
          window.__pendingAppInstall = ids;
          return;
        }
        window.__pendingAppInstall = undefined;
        installApps(ids);
      }
    };

    window.addEventListener("apps-install-missing", handleAppsInstallMissing as EventListener);
    return () => {
      window.removeEventListener("apps-install-missing", handleAppsInstallMissing as EventListener);
    };
  }, [appsLoading, installApps]);

  const notInstalledApps = filteredApps.filter(app => !installedApps.has(app.id));
  const noActionApps = filteredApps.filter(app => installedApps.has(app.id) && !updateAvailableApps.has(app.id));

  const renderApp = (app: AppItem, showCheckbox = true) => {
    const canSelect = showCheckbox && (!installedApps.has(app.id) || updateAvailableApps.has(app.id));
    const activeInstall = activePackageActivities.find(item => item.kind === "install" && item.packageId === app.id);
    return (
    <div
      key={app.id}
      className={cn(
        "app-card",
        selectedApps.has(app.id) && "selected",
        installedApps.has(app.id) && "installed",
        updateAvailableApps.has(app.id) && "update-available",
        justInstalledIds.has(app.id) && "wc-app-pop"
      )}
      onClick={() => canSelect && toggleApp(app.id)}
      role={canSelect ? "button" : undefined}
      tabIndex={canSelect ? 0 : undefined}
      aria-pressed={canSelect ? selectedApps.has(app.id) : undefined}
      onKeyDown={(e) => {
        if (!canSelect) return;
        if (e.key === "Enter" || e.key === " ") {
          e.preventDefault();
          toggleApp(app.id);
        }
      }}
    >
      {/* Green-sweep confirmation when an app finishes installing this
          session (justInstalledIds clears after 600ms). Non-erase
          completion — opt-in per SuccessFill's deniability contract. */}
      <SuccessFill active={justInstalledIds.has(app.id)} label={`${app.name} installed`} />
      {showCheckbox && (
        <span className="app-checkbox-wrap" onClick={(e) => e.stopPropagation()}>
          <Checkbox
            checked={selectedApps.has(app.id)}
            onChange={() => toggleApp(app.id)}
            className="app-checkbox"
            disabled={!canSelect}
            ariaLabel={`Select ${app.name}`}
          />
        </span>
      )}
      <AppIcon id={app.id} category={app.category} iconData={app.iconData} />
      <div className="app-info">
        <span className="app-name">
          {app.name}
          {installedApps.has(app.id) && !updateAvailableApps.has(app.id) && (
            <Icon icon="tick" size={12} className="installed-badge" title="Installed" />
          )}
        </span>
        <span className="app-description">{app.description}</span>
        {activeInstall && (
          <span className="app-install-status" role="status">
            {activeInstall.status === "queued" ? "Queued · waiting to start" : "Installing…"}
          </span>
        )}
        {updateAvailableApps.has(app.id) && app.version && app.availableVersion && (
          <span className="app-version mono">{app.version} → {app.availableVersion}</span>
        )}
      </div>
      {updateAvailableApps.has(app.id) && (
        <Button
          icon={upgradingApp === app.id ? undefined : "refresh"}
          small
          minimal
          intent="warning"
          className="app-update-btn app-card-action--update"
          onClick={(e) => handleUpgradeSingle(app.id, e)}
          disabled={upgradingApp !== null || installing || needsElevation}
          aria-label={`Update ${app.name}`}
          title={`Update ${app.name}`}
        >
          {upgradingApp === app.id && <Spinner size={12} />}
        </Button>
      )}
      {/* Inline single-app install button stays visible alongside the
          checkbox so users can either multi-select or one-click install.
          Loading/disabled is per-id so other cards don't show spinners. */}
      {!installedApps.has(app.id) && !updateAvailableApps.has(app.id) && (() => {
        const isThisInstalling = activeInstall !== undefined;
        const installLabel = isThisInstalling
          ? `${app.name} installation ${activeInstall.status === "queued" ? "queued" : "in progress"}`
          : `Install ${app.name}`;
        return (
          <Button
            icon={isThisInstalling ? undefined : "download"}
            small
            minimal
            intent="success"
            className="app-update-btn app-card-action--download"
            onClick={(e) => { e.stopPropagation(); void installApps([app.id]); }}
          disabled={isThisInstalling || wingetStatus === "failed" || needsElevation}
            loading={isThisInstalling}
            aria-label={installLabel}
            title={installLabel}
          />
        );
      })()}
    </div>
    );
  };

  return (
    <div className="app-installer-panel">
      {needsElevation && <p role="alert" className="text-xs text-[var(--warn)]">{MACHINE_SCOPE_ELEVATION_MESSAGE}</p>}
      <Card className="installer-card">
        <div className="installer-toolbar-layout">
          <div className="installer-toolbar-search">
            <div className="installer-search-box">
              <Icon icon="search" className="installer-search-icon" />
              <InputGroup
                placeholder="Search software catalog by name..."
                value={searchQuery}
                onChange={(e) => setSearchQuery(e.target.value)}
                className="search-input w-full installer-search-input"
                disabled={appsLoading}
              />
            </div>
            <div className="installer-search-actions">
              <Button
                icon="cross"
                minimal
                className="installer-icon-btn"
                onClick={() => setSearchQuery("")}
                disabled={appsLoading || searchQuery.length === 0}
                aria-label="Clear software search"
                title="Clear software search"
              />
            </div>
          </div>

          <div className="installer-filter-row">
            <div className="category-chips" role="group" aria-label="App categories">
              {CATEGORY_TABS.map((tab) => (
                <button
                  key={tab.id}
                  type="button"
                  className={`category-chip ${selectedCategory === tab.id ? "on" : ""}`}
                  onClick={() => setSelectedCategory(tab.id)}
                  disabled={appsLoading}
                >
                  {tab.label}
                </button>
              ))}
            </div>
            {selectedCategory !== "all" && (
              <Button
                icon="cross"
                minimal
                small
                text="CLEAR FILTER"
                className="category-clear-btn"
                onClick={() => setSelectedCategory("all")}
                disabled={appsLoading}
              />
            )}
          </div>

          <div className={selectedCategory === "engines" ? "hidden" : "installer-actions-row"}>
              <div className="installer-selection-count">
                <span className={`mono text-xl leading-none transition-all duration-300 font-bold ${selectedApps.size > 0 ? "text-[var(--color-accent)]" : "text-[var(--color-text-muted)] opacity-30"}`}>
                  {selectedApps.size}
                </span>
                <span className={`mono text-[10px] uppercase tracking-wider font-semibold ${selectedApps.size > 0 ? "text-[var(--color-accent)]" : "text-[var(--color-text-muted)] opacity-40"}`}>
                  Selected
                </span>
              </div>

              <div className="installer-action-buttons">
              <div className="installer-action-buttons-utility">
              {refreshControls}
              <Button
                icon="plus"
                text="SELECT ALL"
                minimal
                className="installer-toolbar-btn installer-toolbar-btn--accent font-mono text-[11px]!"
                onClick={selectAllInCategory}
                disabled={appsLoading}
              />
              <Button
                icon="trash"
                text="CLEAR"
                minimal
                className="installer-toolbar-btn installer-toolbar-btn--danger font-mono text-[11px]!"
                onClick={clearSelection}
                disabled={appsLoading || selectedApps.size === 0}
              />
              </div>
              <div className="installer-action-buttons-bulk">
              {/* Tour anchor: the pending-update COUNT itself is shown by the
                  vulnerability badge in the status row above the card (e.g.
                  "N APPS NEED UPDATES"), not inside this button group — so this
                  wrap stays tight around just the actionable Update controls
                  rather than reaching up to grab an unrelated sibling. */}
              <div className="installer-update-controls inline-flex items-center gap-2" data-tour="apps-update-section">
              {/* Always rendered (not gated on outdatedInstalledCount) so this
                  wrapper never collapses to zero size — the apps-tour-updates
                  tour step falls back to this anchor when there's nothing
                  pending in apps-updates-grid, and an empty wrapper measures
                  to nothing for the tour to highlight. Disabled instead of
                  hidden when there's nothing to update. */}
              {outdatedInstalledCount > 0 ? (
                <Button
                  icon="automatic-updates"
                  text={<span className="installer-batch-action-label">UPDATE<br />WINGET APPS</span>}
                  title="Update Winget app inventory. Other package managers are updated in the Updates list."
                  aria-label="Update all Winget app inventory updates"
                  minimal
                  className="app-update-all-btn font-mono text-[11px]!"
                  onClick={handleUpdateAll}
                  disabled={localLoadingMap["updateAll"] || appsLoading || needsElevation}
                  loading={localLoadingMap["updateAll"]}
                />
              ) : (
                <Button
                  icon="tick-circle"
                  text={<span className="installer-batch-action-label">NO WINGET<br />APP UPDATES</span>}
                  aria-label="No Winget app inventory updates"
                  minimal
                  disabled
                  className="app-update-all-btn font-mono text-[11px]!"
                />
              )}
              {selectedUpdateIds.length > 0 && (
                <Button
                  icon={localLoadingMap["updateSelected"] ? undefined : "automatic-updates"}
                  text={<span className="installer-batch-action-label">UPDATE<br />SELECTED <small>({selectedUpdateIds.length})</small></span>}
                  minimal
                  small
                  className="app-update-selected-btn font-mono text-[10px]! tracking-wide"
                  onClick={handleUpdateSelected}
                  loading={localLoadingMap["updateSelected"]}
                  disabled={localLoadingMap["updateSelected"] || localLoadingMap["updateAll"] || appsLoading || needsElevation}
                />
              )}
              </div>
              {edgeInstalled && (
                <Button
                icon="trash"
                text="REMOVE EDGE"
                minimal
                className="installer-toolbar-btn installer-toolbar-btn--danger font-mono text-[11px]!"
                onClick={() => runRemoval("removeEdge", removeEdge)}
                disabled={localLoadingMap["removeEdge"] || appsLoading || needsElevation}
                loading={localLoadingMap["removeEdge"]}
                />
              )}
              {oneDriveInstalled && (
                <Button
                icon="cloud-download"
                text="REMOVE ONEDRIVE"
                minimal
                className="installer-toolbar-btn installer-toolbar-btn--danger font-mono text-[11px]!"
                onClick={() => runRemoval("removeOneDrive", removeOneDrive)}
                disabled={localLoadingMap["removeOneDrive"] || appsLoading || needsElevation}
                loading={localLoadingMap["removeOneDrive"]}
                />
              )}
              {teamsInstalled && (
                <Button
                icon="people"
                text="REMOVE TEAMS"
                minimal
                className="installer-toolbar-btn installer-toolbar-btn--danger font-mono text-[11px]!"
                onClick={() => runRemoval("removeTeams", removeTeams)}
                disabled={localLoadingMap["removeTeams"] || appsLoading || needsElevation}
                loading={localLoadingMap["removeTeams"]}
                />
              )}
              {/* Stays enabled during a run: the label switches to ADD TO
                  INSTALL because that is what a click now does — the apps join
                  the in-flight install instead of being refused or needing a
                  separate SCHEDULE press. Deliberately NOT `loading`, which
                  would disable it and take that away; the per-card spinners and
                  the Processes row already show the run. */}
              {selectedInstallIds.length > 0 && (
                <Button
                  icon="download"
                  text={<span className="installer-batch-action-label">{installing ? <>ADD TO<br />INSTALL</> : <>INSTALL<br />APPS</>} <small>({selectedInstallIds.length})</small></span>}
                  intent="success"
                  minimal
                  small
                  className="app-install-btn font-mono text-[10px]! tracking-wide"
                  onClick={handleInstall}
                  disabled={wingetStatus === "failed" || appsLoading || needsElevation}
                />
              )}
              </div>
              </div>
          </div>
        </div>
        {/* Inner sub-tabs for the catalog grid, mirroring Browser Hardening's
            per-item Tabs pattern (Privacy). "Updates" combines what were
            previously two stacked groups — the collapsible "Updates
            Available" and the always-shown "Other Updates" — into one tab. */}
        {selectedCategory === "engines" ? (
          <div ref={appsGridRef} className="apps-engines-section">
            <EnginesSection />
          </div>
        ) : (
        <div ref={appsGridRef}>
          <Tabs value={installerView} onValueChange={(value) => setInstallerView(value as typeof installerView)}>
            <TabsList className="w-full flex-wrap justify-start">
              <TabsTrigger value="not-installed">Not Installed ({notInstalledApps.length})</TabsTrigger>
              <TabsTrigger value="updates">Updates</TabsTrigger>
              <TabsTrigger value="installed">Installed ({noActionApps.length})</TabsTrigger>
            </TabsList>

            {/* Tour anchor: wraps only the curated/installable catalog so the
                highlight targets this tab's grid specifically. */}
            <TabsContent value="not-installed">
              <div className="apps-grid" data-tour="apps-utility-section">
                {appsLoading ? (
                  <div className="empty-state">
                    <Icon icon="time" size={32} className="scanning-icon" />
                    <p>Loading app catalog...</p>
                  </div>
                ) : notInstalledApps.length === 0 ? (
                  <div className="empty-state">
                    <Icon icon="search" size={32} className="empty-icon" />
                    <p>No apps found in this category</p>
                  </div>
                ) : (
                  notInstalledApps.map(app => renderApp(app, true))
                )}
              </div>
            </TabsContent>

            <TabsContent value="updates">
              <div className="w-full" data-tour="apps-updates-grid">
                {updatesTools || <div className="empty-state"><Icon icon="time" size={32} className="scanning-icon" /><p>Loading package updates…</p></div>}
              </div>
            </TabsContent>

            <TabsContent value="installed">
              <div className="apps-grid">
                {appsLoading ? (
                  <div className="empty-state">
                    <Icon icon="time" size={32} className="scanning-icon" />
                    <p>Loading app catalog...</p>
                  </div>
                ) : noActionApps.length === 0 ? (
                  <div className="empty-state">
                    <Icon icon="search" size={32} className="empty-icon" />
                    <p>No apps installed in this category</p>
                  </div>
                ) : (
                  noActionApps.map((app, idx) => (
                    // Staggered fade+rise: items enter in sequence, capped
                    // by staggerDelay so long lists never drag.
                    <motion.div
                      key={app.id}
                      initial={{ opacity: 0, y: 6 }}
                      animate={{ opacity: 1, y: 0 }}
                      transition={{
                        delay: staggerDelay(idx),
                        duration: DURATION_S.normal,
                        ease: EASE.enter,
                      }}
                    >
                      {renderApp(app)}
                    </motion.div>
                  ))
                )}
              </div>
            </TabsContent>
          </Tabs>
        </div>
        )}

      </Card >
    </div >
  );
}

export default AppInstallerPanel;
