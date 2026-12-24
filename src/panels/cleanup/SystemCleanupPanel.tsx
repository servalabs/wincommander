import { useRolloutAccess } from "../../lib/rolloutStore";
import { canShowCleanupScheduleForSelection } from "./cleanupScheduleReadback";
import { OTHER_ACCOUNT_READ_ONLY_IDS } from "./cleanupOtherAccountScheduleOnly";
// Recreated System Cleanup panel: one panel-owned scroller, preserved layout,
// and the existing backend hook contracts.
import { Button, Icon } from "@/components/ui/bp";
import { useEffect, useState } from "react";
import useEntitlements from "../../hooks/useEntitlements";
import useProInstall from "../../hooks/useProInstall";
import SectionCard from "../../components/shared/SectionCard";
import UniversalCallout from "../../components/shared/UniversalCallout";
import TraceDetailDialog from "../../components/shared/TraceDetailDialog";
import PanelHeader from "../../components/shared/PanelHeader";
import { Tabs, TabsContent, TabsList, TabsTrigger } from "../../components/ui/tabs";
import DriveWipeDialog from "./DriveWipeDialog";
import CleanupCategoryGrid from "./CleanupCategoryGrid";
import CleanupActionsMonitoring from "./CleanupActionsMonitoring";
import OsRepairCard from "../maintenance/OsRepairCard";
import { useCleanupScan } from "./useCleanupScan";
import { useCleanupLegacyDialogs } from "./useCleanupLegacyDialogs";
import { useCleanupSessionState } from "./cleanupSessionState";
import { VIEW_ONLY_CATEGORIES, type CleanupUsabilityTier } from "./cleanupCategories";
import { useAppState } from "../../context/AppContext";
import { getPersona } from "../../types/settings";
import { CleanupDisplayProvider } from "./cleanupDisplay";
import { summarizeCleanupGroups, summarizeCleanupResult, type CleanupVerification } from "./cleanupDisplayModel";
import "./cleanupDisplay.css";

export default function SystemCleanupPanel() {
    const hasSafeguards = true;
    const { appSettings } = useAppState();
    // A1-d — Investigator mode UI flip.
    //   When isInvestigator is true, render a top-banner explaining the
    //   mode, and the backend (A1-c) refuses every Clear-*/Erase-*/Remove-*
    //   command at the dispatch layer. The toast handler in useBackend
    //   surfaces the refusal so the user sees a clear error if they
    //   manage to click a Clear button anyway.
    //
    //   KT: the active card/detail path passes `clearDisabled` into
    //   CleanupTraceCard and omits TraceDetailDialog.onClear in review
    //   mode. The remaining bespoke Wi-Fi and Browser Audit viewers
    //   retain their existing command handlers and native review-mode gate.
    const { hasPaid, isLoading: entitlementsLoading, isInvestigator } = useEntitlements();
    const { isInstalled: proInstalled } = useProInstall({
        status: hasPaid,
        manifest: false,
        defender: false,
    });

    const [driveWipeOpen, setDriveWipeOpen] = useState(false);
    const [otherDetail, setOtherDetail] = useState<{ catId: string; label: string; icon: string; color: string } | null>(null);
    const [traceDetailCatId, setTraceDetailCatId] = useState<string | null>(null);
    const [combinedDetail, setCombinedDetail] = useState<{ catId: string } | null>(null);

    const rolloutAccess = useRolloutAccess();
    const scan = useCleanupScan({
        schedulesEnabled: hasPaid && proInstalled && !isInvestigator,
        entitlementsReady: !entitlementsLoading,
        migrationEnabled: hasPaid && proInstalled && !isInvestigator,
        rolloutAccess,
    });
    const { cardDataMap, allTraceCategories, handleCardLoad, handleCardClear, handleOtherUserClear, handleCardClearAllUsers, otherUserDataMap, combinedDataMap, allUsersRaw, selectedDisplay, canSwitchUsers } = scan;
    const { scheduleState } = scan;

    const { dialogs: legacyDialogs } = useCleanupLegacyDialogs(cardDataMap);

    const [activeTab, setActiveTab] = useCleanupSessionState<CleanupUsabilityTier | "actions-monitoring">("cleanup.active-tab", "low-impact");
    const onRequestScheduleAccess = isInvestigator
        ? undefined
        : () => {
            if (entitlementsLoading) return;
            window.dispatchEvent(new CustomEvent("license-gate-open", {
                detail: { tab: "buy", featureLabel: "Scheduled Auto-Clean" },
            }));
        };

    // The display views use the same privacy-safe summary for every category.
    const openSharedDetails = (catId: string) => setTraceDetailCatId(catId);
    const detailOpenerMap: Record<string, (() => void) | undefined> = Object.fromEntries(
        allTraceCategories
            .filter((category) => !category.actionOnly && !!category.getDataKey)
            .map((category) => [category.id, () => openSharedDetails(category.id)]),
    );
    Object.assign(detailOpenerMap, {
        shellBags: () => openSharedDetails('shellBags'),
        usbHistory: () => openSharedDetails('usbHistory'),
        dnsCache: () => openSharedDetails('dnsCache'),
        execCache: () => openSharedDetails('execCache'),
        clipboardHistory: () => openSharedDetails('clipboardHistory'),
        wlanProfiles: () => openSharedDetails('wlanProfiles'),
        btDevices: () => openSharedDetails('btDevices'),
        netDrives: () => openSharedDetails('netDrives'),
        processIntel: () => openSharedDetails('processIntel'),
        eventLogs: () => openSharedDetails('eventLogs'),
        srumData: () => openSharedDetails('srumData'),
        psHistory: () => openSharedDetails('psHistory'),
        recentFiles: () => openSharedDetails('recentFiles'),
        rdpHistory: () => openSharedDetails('rdpHistory'),
        connectivityHistory: () => openSharedDetails('connectivityHistory'),
        jumpLists: () => openSharedDetails('jumpLists'),
        browserFootprints: () => openSharedDetails('browserFootprints'),
        prefetchFiles: () => openSharedDetails('prefetchFiles'),
        shadowCopies: () => openSharedDetails('shadowCopies'),
        ntfsJournals: () => openSharedDetails('ntfsJournals'),
        amcache: () => openSharedDetails('amcache'),
        ntUserTraces: () => openSharedDetails('ntUserTraces'),
        notepadState: () => openSharedDetails('notepadState'),
        pcaDatabase: () => openSharedDetails('pcaDatabase'),
        crashDumps: () => openSharedDetails('crashDumps'),
        searchIndex: () => openSharedDetails('searchIndex'),
        printSpooler: () => openSharedDetails('printSpooler'),
        walFiles: () => openSharedDetails('walFiles'),
        recallDb: () => openSharedDetails('recallDb'),
        recycleBin: () => openSharedDetails('recycleBin'),
        webCache: () => openSharedDetails('webCache'),
        thumbnailDb: () => openSharedDetails('thumbnailDb'),
        notificationDb: () => openSharedDetails('notificationDb'),
        branchCache: () => openSharedDetails('branchCache'),
        eventTranscript: () => openSharedDetails('eventTranscript'),
        activitiesTimeline: () => openSharedDetails('activitiesTimeline'),
        rdpBitmapCache: () => openSharedDetails('rdpBitmapCache'),
        servicingLogs: () => openSharedDetails('servicingLogs'),
        deviceInstallLogs: () => openSharedDetails('deviceInstallLogs'),
        usageTraceLogs: () => openSharedDetails('usageTraceLogs'),
        defenderHistory: () => openSharedDetails('defenderHistory'),
    });
    const traceDetailCategory = traceDetailCatId ? allTraceCategories.find((cat) => cat.id === traceDetailCatId) : undefined;
    const traceDetailData = traceDetailCatId ? cardDataMap[traceDetailCatId] : undefined;
    const traceScheduleRecord = traceDetailCatId ? scan.scheduleRecordsById[traceDetailCatId] : undefined;
    const traceScheduleMatchesScope = !!traceDetailCategory && canShowCleanupScheduleForSelection(
        scan.isViewingCurrentUser || (!traceDetailCategory.scopeAware && !traceDetailCategory.systemWide),
        !!traceDetailCategory.systemWide,
        traceScheduleRecord,
    );
    const otherDetailCategory = otherDetail
        ? allTraceCategories.find((cat) => cat.id === otherDetail.catId)
        : undefined;

    // Close every open dialog when the Pro activation celebration fires so the
    // confetti overlay isn't buried under a trace-detail or legacy dialog.
    // (The legacy dialogs' own instance of this listener lives in
    // useCleanupLegacyDialogs.tsx — both fire off the same event.)
    useEffect(() => {
        const closeAll = () => {
            setTraceDetailCatId(null); setOtherDetail(null); setCombinedDetail(null);
        };
        window.addEventListener("commander-dismiss-dialogs", closeAll);
        return () => window.removeEventListener("commander-dismiss-dialogs", closeAll);
    }, []);

    // Guide-tour anchors for Process Review and One-Time Actions live inside
    // the "One-time actions & monitoring" tab, which Radix unmounts when it
    // isn't active — this openEvent (dispatched by useTour.ts when the anchor
    // isn't found yet) switches to that tab before the tour resolver retries.
    useEffect(() => {
        const openActionsMonitoring = () => setActiveTab("actions-monitoring");
        window.addEventListener("open-cleanup-actions-monitoring", openActionsMonitoring);
        return () => window.removeEventListener("open-cleanup-actions-monitoring", openActionsMonitoring);
    }, [setActiveTab]);

    return (
        <CleanupDisplayProvider persona={getPersona(appSettings)}>
        <div data-cleanup-panel-root="true" className="relative h-full min-h-0 overflow-hidden">
        <div
            data-cleanup-scroll-root="true"
            className="custom-scrollbar h-full min-h-0 overflow-x-hidden overflow-y-auto"
            style={{
                // Async scan counts must not make Chromium counter-scroll while
                // the user is moving through this independently owned scroller.
                overflowAnchor: 'none',
                overscrollBehavior: 'contain',
                scrollbarGutter: 'stable',
                paddingBottom: 56,
            }}
        >
        <div className="panel-container cleanup-panel">
            <button type="button" className="cleanup-narrow-back" onClick={() => window.dispatchEvent(new CustomEvent("navigate-panel", { detail: "dashboard" }))}>← Back to dashboard</button>
            <PanelHeader
                panelId="cleanup"
                title="System Cleanup"
                description="Find and clear the traces Windows keeps about you — then schedule recurring cleanups."
            />
            {isInvestigator && (
                <div
                    style={{
                        margin: '0 16px 12px 16px',
                        padding: '10px 14px',
                        borderRadius: 8,
                        background: 'var(--color-warning-dim)',
                        border: '1px solid var(--color-warning)',
                        color: 'var(--color-warning)',
                        fontSize: 12,
                        fontWeight: 600,
                        letterSpacing: '0.3px',
                        display: 'flex',
                        alignItems: 'center',
                        gap: 10,
                    }}
                >
                    <Icon icon="shield" size={16} />
                    <span>
                        REVIEW MODE — cleanup operations are disabled while this mode is active.
                    </span>
                </div>
            )}
            {/* Full-width stack: this panel's sections (Privacy Clean with its
                4-col card grid, one-time actions, user profiles, safeguards)
                each want the full content width. Using a 2-col/masonry
                container here crammed them into half width and broke the
                inner grids (fix 2026-06-09). */}
            <div className="flex flex-col gap-3">
                <div className="col-span-2 flex flex-col gap-4">
                        {!hasSafeguards && (
                            <SectionCard title="System Cleanup">
                                <UniversalCallout
                                    intent="primary"
                                    message="Cleanup keeps routine disk and temporary-file maintenance in one place. Privacy Clean tools only appear after the safeguards profile is enabled and unlocked."
                                />
                            </SectionCard>
                        )}

                        {/* Space reclamation lives in Maintenance → Storage &
                            files ("Reclaim disk space"). This panel owns privacy
                            and forensic trace erasure only. The old
                            `<DiskCleanupGranular />` render used to be here. */}

                        {hasSafeguards && (
                            <Tabs value={activeTab} onValueChange={(value) => setActiveTab(value as CleanupUsabilityTier | "actions-monitoring")}>
                                <CleanupTabNavigation
                                    scan={scan}
                                    isInvestigator={isInvestigator}
                                    schedulesEnabled={hasPaid && proInstalled && !isInvestigator}
                                    onRequestScheduleAccess={onRequestScheduleAccess}
                                />
                                <CleanupSummaryStats scan={scan} />
                                <TabsContent value="low-impact">
                                    <CleanupCategoryGrid
                                        scan={scan}
                                        tier="low-impact"
                                        isInvestigator={isInvestigator}
                                        schedulesEnabled={hasPaid && proInstalled && !isInvestigator}
                                        onRequestScheduleAccess={onRequestScheduleAccess}
                                        detailOpenerMap={detailOpenerMap}
                                        onDriveWipe={() => setDriveWipeOpen(true)}
                                        onOpenCombinedDetail={(catId) => setCombinedDetail({ catId })}
                                        onOpenOtherDetail={(detail) => setOtherDetail(detail)}
                                    />
                                </TabsContent>
                                <TabsContent value="history-cache">
                                    <CleanupCategoryGrid
                                        scan={scan}
                                        tier="history-cache"
                                        isInvestigator={isInvestigator}
                                        schedulesEnabled={hasPaid && proInstalled && !isInvestigator}
                                        onRequestScheduleAccess={onRequestScheduleAccess}
                                        detailOpenerMap={detailOpenerMap}
                                        onDriveWipe={() => setDriveWipeOpen(true)}
                                        onOpenCombinedDetail={(catId) => setCombinedDetail({ catId })}
                                        onOpenOtherDetail={(detail) => setOtherDetail(detail)}
                                    />
                                </TabsContent>
                                <TabsContent value="rebuilds-apps-connectivity">
                                    <CleanupCategoryGrid
                                        scan={scan}
                                        tier="rebuilds-apps-connectivity"
                                        isInvestigator={isInvestigator}
                                        schedulesEnabled={hasPaid && proInstalled && !isInvestigator}
                                        onRequestScheduleAccess={onRequestScheduleAccess}
                                        detailOpenerMap={detailOpenerMap}
                                        onDriveWipe={() => setDriveWipeOpen(true)}
                                        onOpenCombinedDetail={(catId) => setCombinedDetail({ catId })}
                                        onOpenOtherDetail={(detail) => setOtherDetail(detail)}
                                    />
                                </TabsContent>
                                <TabsContent value="data-accounts-recovery">
                                    <CleanupCategoryGrid
                                        scan={scan}
                                        tier="data-accounts-recovery"
                                        isInvestigator={isInvestigator}
                                        schedulesEnabled={hasPaid && proInstalled && !isInvestigator}
                                        onRequestScheduleAccess={onRequestScheduleAccess}
                                        detailOpenerMap={detailOpenerMap}
                                        onDriveWipe={() => setDriveWipeOpen(true)}
                                        onOpenCombinedDetail={(catId) => setCombinedDetail({ catId })}
                                        onOpenOtherDetail={(detail) => setOtherDetail(detail)}
                                    />
                                </TabsContent>
                                <TabsContent value="actions-monitoring">
                                    {/* Disk maintenance shares the one-time actions grid; Windows repair
                                        stays grouped below it. */}
                                    <div className="flex flex-col gap-4">
                                        <CleanupActionsMonitoring
                                            cardDataMap={cardDataMap}
                                            isInvestigator={isInvestigator}
                                            detailOpenerMap={detailOpenerMap}
                                            handleCardLoad={handleCardLoad}
                                            handleCardClear={handleCardClear}
                                            onDriveWipe={() => setDriveWipeOpen(true)}
                                            diskActions={<OsRepairCard embedded group="disk" />}
                                            repairActions={<OsRepairCard embedded group="repair" />}
                                        />
                                    </div>
                                </TabsContent>
                            </Tabs>
                        )}

                </div>
            </div>
            {/* Dialogs */}

            {traceDetailCategory && (
                <TraceDetailDialog
                    category={traceDetailCategory}
                    isOpen={!!traceDetailCategory}
                    count={traceDetailData?.count ?? -1}
                    items={traceDetailData?.items ?? []}
                    rawData={traceDetailData?.raw}
                    error={traceDetailData?.error}
                    verification={(traceDetailData as typeof traceDetailData & { verification?: CleanupVerification })?.verification}
                    scheduleState={traceScheduleMatchesScope ? scheduleState : "unavailable"}
                    scheduleMinutes={traceScheduleMatchesScope ? (scan.schedulesById[traceDetailCategory.id] ?? null) : null}
                    scheduleRecord={scheduleState === "verified" && traceScheduleMatchesScope ? traceScheduleRecord : undefined}
                    scheduleDisabled={scheduleState === "verified" && traceScheduleMatchesScope && !!scan.disabledSchedulesById[traceDetailCategory.id]}
                    excludedFromBulk={scan.clearAllExcludes.has(traceDetailCategory.id)}
                    scopeLabel={traceDetailCategory.systemWide ? "This device" : traceDetailCategory.scopeAware ? selectedDisplay || "Current Windows user" : "Current Windows user"}
                    accountName={traceDetailCategory.id === "developerCaches" && scan.isViewingCurrentUser ? scan.currentUser || undefined : undefined}
                    clearing={traceDetailData?.clearing ?? false}
                    onClose={() => setTraceDetailCatId(null)}
                    onClear={traceDetailCategory.clearDataKey && !isInvestigator
                        ? () => {
                            setTraceDetailCatId(null);
                            void handleCardClear(traceDetailCategory);
                        }
                        : undefined}
                    clearDisabled={(traceDetailData?.count ?? 0) <= 0}
                    clearLabel="Clear"
                />
            )}

            {otherDetail && otherDetailCategory && (
                <TraceDetailDialog
                    category={{
                        ...otherDetailCategory,
                        label: `${otherDetailCategory.label} — ${selectedDisplay}`,
                    }}
                    isOpen={!!otherDetailCategory}
                    count={otherUserDataMap[otherDetail.catId]?.count ?? -1}
                    items={otherUserDataMap[otherDetail.catId]?.items ?? []}
                    rawData={otherUserDataMap[otherDetail.catId]?.raw}
                    error={otherUserDataMap[otherDetail.catId]?.error}
                    verification={(otherUserDataMap[otherDetail.catId] as typeof traceDetailData & { verification?: CleanupVerification })?.verification}
                    excludedFromBulk={scan.clearAllExcludes.has(otherDetail.catId)}
                    scopeLabel={selectedDisplay || "Selected Windows user"}
                    accountLabel={selectedDisplay || "Selected Windows user"}
                    accountName={scan.selectedUser}
                    scheduleState={scan.otherScheduleState}
                    scheduleMinutes={scan.otherScheduleState === "verified" ? scan.otherScheduleSnapshot?.schedules[otherDetail.catId] ?? null : undefined}
                    scheduleRecord={scan.otherScheduleState === "verified" ? scan.otherScheduleSnapshot?.records[otherDetail.catId] : undefined}
                    scheduleDisabled={scan.otherScheduleState === "verified" && !!scan.otherScheduleSnapshot?.disabledSchedules[otherDetail.catId]}
                    clearing={otherUserDataMap[otherDetail.catId]?.clearing ?? false}
                    onClose={() => setOtherDetail(null)}
                    onClear={!!otherDetailCategory.clearDataKey && !isInvestigator && canSwitchUsers && !OTHER_ACCOUNT_READ_ONLY_IDS.has(otherDetail.catId)
                        ? () => {
                            const cat = allTraceCategories.find(c => c.id === otherDetail.catId);
                            setOtherDetail(null);
                            if (cat) void handleOtherUserClear(cat);
                        }
                        : undefined}
                    clearDisabled={(otherUserDataMap[otherDetail.catId]?.count ?? 0) <= 0}
                    clearLabel={`Clear for ${selectedDisplay}`}
                />
            )}

            {/* Combined "All users" detail — total count + per-user breakdown (#7). */}
            {combinedDetail && (() => {
                const cat = allTraceCategories.find(c => c.id === combinedDetail.catId);
                if (!cat) return null;
                const d = combinedDataMap[combinedDetail.catId];
                const groupedItems = allUsersRaw
                    .map(u => {
                        const userData = u.categories[combinedDetail.catId];
                        return {
                            title: u.displayName || u.username,
                            username: u.username,
                            count: userData?.count ?? -1,
                            items: userData?.items ?? [],
                            rawData: userData?.raw,
                            error: userData?.error,
                        };
                    });
                return (
                    <TraceDetailDialog
                        category={{ ...cat, label: `${cat.label} — All users` }}
                        isOpen={true}
                        count={d?.count ?? -1}
                        items={[]}
                        groupedItems={groupedItems}
                        error={d?.error}
                        excludedFromBulk={scan.clearAllExcludes.has(combinedDetail.catId)}
                        scopeLabel="Detected Windows profiles"
                        clearing={false}
                        onClose={() => setCombinedDetail(null)}
                        onClear={!!cat.clearDataKey && !isInvestigator && canSwitchUsers && !OTHER_ACCOUNT_READ_ONLY_IDS.has(cat.id)
                            ? () => { setCombinedDetail(null); void handleCardClearAllUsers(cat); }
                            : undefined}
                        clearDisabled={(d?.count ?? 0) <= 0}
                        clearLabel="Clear for all users"
                    />
                );
            })()}

            <DriveWipeDialog open={driveWipeOpen} onClose={() => setDriveWipeOpen(false)} />

            {legacyDialogs}
        </div>
        </div>
        <div data-cleanup-overlay-root="true" className="pointer-events-none absolute inset-0" />
        </div>
        </CleanupDisplayProvider>
    );
}
/**
 * Keeps the two global cleanup actions physically with the tab navigation.
 * Scanning and cleaning always operate over the whole cleanup catalogue so
 * operators have one obvious action for each operation.
 */
function CleanupTabNavigation({
    scan,
    isInvestigator,
    schedulesEnabled,
    onRequestScheduleAccess,
}: {
    scan: ReturnType<typeof useCleanupScan>;
    isInvestigator: boolean;
    schedulesEnabled: boolean;
    onRequestScheduleAccess?: () => void;
}) {
    const {
        orderedScanCategories,
        loadCategoryBatch,
        cardDataMap,
        isCategoryBatchScanning,
        handleClearAllCategories,
        handleAutoSetSchedules,
        autoSetSchedulesBusy,
        scheduleBusyId,
        hasScheduledWipes,
        scheduleState,
        refreshSchedules,
    } = scan;
    const allScanCategories = [...orderedScanCategories, ...VIEW_ONLY_CATEGORIES];
    const isScanningAll = isCategoryBatchScanning(allScanCategories);
    const canClearAll = orderedScanCategories.some(category =>
        !!category.clearDataKey && (cardDataMap[category.id]?.count ?? 0) > 0,
    );
    const scanAllTourState = isScanningAll
        ? "scanning"
        : allScanCategories.some((category) => cardDataMap[category.id]?.count !== -1)
            ? "done"
            : undefined;

    return (
        <div className="flex flex-wrap items-center gap-2">
            <TabsList className="min-w-0 flex-1 flex-wrap justify-start">
                <TabsTrigger value="low-impact">Low impact</TabsTrigger>
                <TabsTrigger value="history-cache">History &amp; cache</TabsTrigger>
                <TabsTrigger value="rebuilds-apps-connectivity">Rebuilds apps or connectivity</TabsTrigger>
                <TabsTrigger value="data-accounts-recovery">Data, accounts &amp; recovery</TabsTrigger>
                <TabsTrigger value="actions-monitoring">One-time actions &amp; monitoring</TabsTrigger>
            </TabsList>
            <div className="flex items-center gap-2">
                <Button
                    small
                    intent="primary"
                    icon={isScanningAll ? undefined : "refresh"}
                    aria-label={isScanningAll ? "Scanning all cleanup categories" : "Scan all cleanup categories"}
                    loading={isScanningAll}
                    disabled={isScanningAll}
                    onClick={() => loadCategoryBatch(allScanCategories, "standard")}
                    className="cleanup-scan-all-btn"
                    data-tour-state={scanAllTourState}
                    style={{
                        fontSize: 11,
                        fontWeight: 800,
                        letterSpacing: "0.6px",
                        padding: "6px 8px",
                    }}
                />
                <Button
                    small
                    intent="primary"
                    icon={autoSetSchedulesBusy ? undefined : "time"}
                    text={autoSetSchedulesBusy ? "Updating scheduled wipes…" : schedulesEnabled && scheduleState === "checking" ? "Checking scheduled wipes…" : schedulesEnabled && scheduleState === "unavailable" ? "Retry schedule status" : hasScheduledWipes ? "Turn off Auto-set wipes" : "Auto-set scheduled wipes"}
                    aria-label={scheduleState === "unavailable" ? "Retry schedule status" : hasScheduledWipes ? "Turn off Auto-set wipes" : "Auto-set scheduled wipes"}
                    title={isInvestigator
                        ? "Scheduled wipes are unavailable in review mode"
                        : schedulesEnabled
                            ? hasScheduledWipes
                                ? "Turn off Auto-set wipes after confirmation; individually configured schedules stay on"
                                : "Set safe default intervals without changing existing schedules"
                            : "Unlock scheduled wipes"}
                    loading={autoSetSchedulesBusy}
                    disabled={isInvestigator || autoSetSchedulesBusy || !!scheduleBusyId || (schedulesEnabled && scheduleState === "checking")}
                    onClick={() => {
                        if (!schedulesEnabled) {
                            onRequestScheduleAccess?.();
                            return;
                        }
                        if (scheduleState === "unavailable") { void refreshSchedules(); return; }
                        void handleAutoSetSchedules();
                    }}
                    data-cleanup-auto-set-schedules="true"
                    style={{ fontSize: 10, fontWeight: 700, letterSpacing: "0.25px" }}
                />
                <Button
                    small
                    intent="danger"
                    icon="trash"
                    aria-label="Clear every scanned cleanup category with findings"
                    disabled={isInvestigator || !canClearAll || isScanningAll}
                    onClick={() => void handleClearAllCategories()}
                    style={{ fontSize: 10, fontWeight: 700, letterSpacing: "0.4px" }}
                />
            </div>
        </div>
    );
}
// Cross-tab summary counts (needs cleaning / clean / excluded / scanning).
// Rendered immediately below the tab navigation so it remains visible on
// every tab without competing with the tab-row action.
function CleanupSummaryStats({ scan }: { scan: ReturnType<typeof useCleanupScan> }) {
    const { clearAllExcludes, orderedScanCategories, cardDataMap, isViewingCurrentUser, isViewingAllUsers, otherUserDataMap, combinedDataMap, allUsersRaw } = scan;
    const states = orderedScanCategories.map(cat => {
        const data = !cat.scopeAware || isViewingCurrentUser ? cardDataMap[cat.id] : isViewingAllUsers ? combinedDataMap[cat.id] : otherUserDataMap[cat.id];
        if (cat.scopeAware && isViewingAllUsers && allUsersRaw.length) {
            return summarizeCleanupGroups(data?.count ?? -1, allUsersRaw.map(user => ({ count: user.categories[cat.id]?.count ?? -1, items: user.categories[cat.id]?.items ?? [], rawData: user.categories[cat.id]?.raw })), cat.id).state;
        }
        return summarizeCleanupResult({ id: cat.id, count: data?.count ?? -1, items: data?.items, raw: data?.raw, error: data?.error, loading: data?.loading }).state;
    });
    const scanningCount = states.filter(state => state === "scanning").length;
    const findingsCount = states.filter(state => state === "found").length;
    const emptyCount = states.filter(state => state === "empty").length;
    const attentionCount = states.filter(state => ["error", "partial", "limited", "inconsistent", "unavailable"].includes(state)).length;
    return (
        <dl
            className="flex items-center gap-5 flex-wrap px-3 py-2.5 rounded-lg"
            style={{ background: 'var(--color-bg-tertiary)', border: '1px solid var(--color-border)' }}
            data-cleanup-summary-stats="true"
            aria-label="Cleanup scan summary"
        >
            <div className="flex min-w-[84px] flex-col items-center gap-0.5">
                <dt className="order-2 text-[9px] uppercase tracking-widest text-[var(--color-text-muted)]">
                    Findings to review
                </dt>
                <dd className="order-1 font-mono text-[20px] font-bold leading-none" style={{ color: 'var(--color-warning)' }}>
                    {findingsCount}
                </dd>
            </div>
            <div className="flex min-w-[84px] flex-col items-center gap-0.5">
                <dt className="order-2 text-[9px] uppercase tracking-widest text-[var(--color-text-muted)]">
                    No items found
                </dt>
                <dd className="order-1 font-mono text-[20px] font-bold leading-none" style={{ color: 'var(--color-success)' }}>
                    {emptyCount}
                </dd>
            </div>
            <div className="flex min-w-[72px] flex-col items-center gap-0.5">
                <dt className="order-2 text-[9px] uppercase tracking-widest text-[var(--color-text-muted)]">Needs review</dt>
                <dd className="order-1 font-mono text-[20px] font-bold leading-none text-[var(--color-warning)]">{attentionCount}</dd>
            </div>
            <div className="flex min-w-[72px] flex-col items-center gap-0.5">
                <dt className="order-2 text-[9px] uppercase tracking-widest text-[var(--color-text-muted)]">
                    Excluded
                </dt>
                <dd className="order-1 font-mono text-[20px] font-bold leading-none text-[var(--color-text-muted)]">
                    {clearAllExcludes.size}
                </dd>
            </div>
            <div className="flex min-w-[72px] flex-col items-center gap-0.5">
                <dt className="order-2 text-[9px] uppercase tracking-widest text-[var(--color-text-muted)]">
                    Scanning
                </dt>
                <dd className="order-1 font-mono text-[20px] font-bold leading-none text-[var(--color-text-muted)]">
                    {scanningCount}
                </dd>
            </div>
        </dl>
    );
}
