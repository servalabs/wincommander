import { useEffect, useMemo } from "react";
import { useSearchQuery } from "../../context/SearchContext";
import { useAppState } from "../../context/AppContext";
import { reportSettingsWriteFailure } from "../../lib/settingsWriteRecovery";
import useVisibility from "../../hooks/useVisibility";
import { useTourActive } from "../../lib/tourActive";
import ToggleSection from "../../components/shared/ToggleSection";
import SectionCard from "../../components/shared/SectionCard";
import { Tabs, TabsContent, TabsList, TabsTrigger } from "../../components/ui/tabs";
import { PRIVACY_SECTIONS, PRIVACY_TOGGLES } from "../../registry/privacy.toggles";
import { CAPABILITY_SECTIONS, CAPABILITY_TOGGLES } from "../../registry/capabilities.toggles";
import GlobalSearchNoResults from "../../components/shared/GlobalSearchNoResults";
import { resolveToggleText, getByPath } from "../../types/toggles";
import { usePrivacySessionState } from "./privacySessionState";
import BrowserHardeningSection from "./BrowserHardeningSection";
import PrivacyShieldCard from "./PrivacyShieldCard";
import ScreenCaptureSection from "./ScreenCaptureSection";
import PasteMonitorSection from "./PasteMonitorSection";
import DeceptionTripwiresSection from "./DeceptionTripwiresSection";
import RansomwareMonitorSection from "./RansomwareMonitorSection";
import RemoteAccessMonitorSection from "./RemoteAccessMonitorSection";
import GlassesMonitorSection from "./GlassesMonitorSection";
import AuthAnomalySection from "./AuthAnomalySection";
import ArgusDlpSection from "./ArgusDlpSection";
import ArgusTamperSection from "./ArgusTamperSection";
import UsbDevicesSection from "./UsbDevicesSection";
import AdditionalAppPermissions, { additionalPermissionMatches } from "./AdditionalAppPermissions";
import PrintMonitoringSection from "./PrintMonitoringSection";
import RdpIdleCard from "./RdpIdleCard";
import PanelHeader from "../../components/shared/PanelHeader";
import { useSettingsQuery } from "../../hooks/queries/useSettingsQuery";
import {
    DEFAULT_RANSOMWARE_THRESHOLD,
    DEFAULT_RANSOMWARE_WINDOW_SECONDS,
    DEFAULT_RANSOMWARE_ALERT_COOLDOWN_SECONDS,
    DEFAULT_RANSOMWARE_ATTRIBUTION_MIN_FILES,
    DEFAULT_RANSOMWARE_ACTION,
} from "../../hooks/useRansomwareMonitor";
import {
    DEFAULT_AUTH_ALERT_DEBOUNCE_SECS,
    DEFAULT_AUTH_FAILED_BURST_THRESHOLD,
    DEFAULT_AUTH_FAILED_BURST_WINDOW_SECS,
    DEFAULT_AUTH_WORK_END_HOUR,
    DEFAULT_AUTH_WORK_DAYS,
    DEFAULT_AUTH_WORK_START_HOUR,
} from "../../hooks/useAuthAnomalyMonitor";
import type { AuthAnomalyTimeBasis, RansomwareAction } from "../../types/settings";
import useClipboardGuardRules from "../../hooks/useClipboardGuardRules";
import { executeBackendCommand } from "../../hooks/useBackend";
import { getBrowserInventory } from "../../lib/onboardingExperience";
import { isToggleRowVisible } from "../../lib/toggleAudience";
import { isPanelSurfaceVisible } from "../../lib/panelSurfaces";
import { isFleetReportControlLocked } from "../../lib/fleetReportingPolicyLock";
import { isToggleApplicable } from "../../lib/toggleAudience";
import './index.css';

export default function PrivacyPanel() {
    const { appSettings, patchAppSettings } = useAppState();
    const { data: settingsData } = useSettingsQuery();
    const { searchQuery } = useSearchQuery();
    const visibility = useVisibility();
    const { density } = visibility;

    const isAdvanced = density === "expert";
    const tourActive = useTourActive();

    const showPrivacyControls = isPanelSurfaceVisible("privacyControls", visibility);
    // Revealed during a tour as well as in Expert: the walkthrough anchors a
    // step to Browser Hardening (and, via showMonitoring below, to Privacy
    // Shield and RDP Idle), and a Guided user got a broken step where the
    // anchor never mounted (2026-07-26 fix). `isAdvanced` stays density-only,
    // so the section keeps its Guided wording — only its presence changes.
    const showExpertPrivacy = isPanelSurfaceVisible("browserHardening", visibility) || tourActive;
    const showMonitoring = isPanelSurfaceVisible("privacyMonitor", visibility) || tourActive;
    const showClipboardGuard = showMonitoring && isPanelSurfaceVisible("clipboardGuard", visibility);

    const [activeTab, setActiveTab] = usePrivacySessionState("privacy.active-tab", "tracking");

    useEffect(() => {
        if (searchQuery.trim() && showPrivacyControls && additionalPermissionMatches(searchQuery)) setActiveTab("capabilities");
    }, [searchQuery, setActiveTab, showPrivacyControls]);

    // The guide tour anchors three in-panel steps (Browser Hardening, Privacy
    // Shield, RDP Idle) inside the Monitor tab. Tabs unmount inactive content,
    // so without forcing the tab here the anchors never mount and the tour
    // silently stalls on whichever tab the user last had open.
    useEffect(() => {
        if (tourActive) setActiveTab("monitor");
    }, [tourActive, setActiveTab]);

    // Start the physical-privacy probes together as soon as Monitor is opened.
    // Browser inventory shares the startup/card cache; Privacy Shield keeps its
    // own card-level loading and error UI.
    useEffect(() => {
        if (!showMonitoring || activeTab !== "monitor") return;
        void Promise.allSettled([
            getBrowserInventory(),
            executeBackendCommand("Get-PrivacyShieldStatus"),
        ]);
    }, [activeTab, showMonitoring]);

    const privacyToggles = useMemo(
        () => PRIVACY_TOGGLES.filter((t) => isToggleApplicable(appSettings, t)),
        [appSettings],
    );

    const pasteMonitorEnabled = appSettings?.ideal?.privacy?.clipboard?.pasteMonitorEnabled ?? false;
    const pasteMonitorCategories = appSettings?.ideal?.privacy?.clipboard?.pasteMonitorCategories ?? null;
    const pasteCryptoSwapEnabled = appSettings?.ideal?.privacy?.clipboard?.pasteMonitorCryptoSwapEnabled ?? null;
    const pasteAutoClearEnabled = appSettings?.ideal?.privacy?.clipboard?.pasteMonitorAutoClearEnabled ?? null;
    const pasteAutoClearSeconds = appSettings?.ideal?.privacy?.clipboard?.pasteMonitorAutoClearSeconds ?? null;
    const pasteAutoClearOnLock = appSettings?.ideal?.privacy?.clipboard?.pasteMonitorAutoClearOnLock ?? null;
    const { localRules, fleetRules, localRuleLoadState, saveLocalRules } = useClipboardGuardRules();
    const patchClipboard = (patch: Record<string, unknown>) =>
        patchAppSettings({ ideal: { privacy: { clipboard: patch } } } as any).catch(reportSettingsWriteFailure);

    const decoyEnabled = appSettings?.ideal?.privacy?.decoyMonitor?.enabled ?? false;
    const decoyEnrolledPaths = appSettings?.ideal?.privacy?.decoyMonitor?.enrolledPaths ?? [];
    // File-change watching does not report a read-only open. Default an
    // unconfigured decoy monitor to Windows read auditing; an explicitly
    // saved off choice remains off.
    const decoyReadAuditEnabled = appSettings?.ideal?.privacy?.decoyMonitor?.readAuditEnabled ?? true;
    const decoyFleetAlertEnabled = appSettings?.ideal?.privacy?.decoyMonitor?.fleetAlertEnabled ?? false;
    const patchDecoy = async (patch: { enabled?: boolean; enrolledPaths?: string[]; readAuditEnabled?: boolean; fleetAlertEnabled?: boolean }) => {
        try {
            await patchAppSettings({ ideal: { privacy: { decoyMonitor: patch } } } as any);
        } catch (error) {
            reportSettingsWriteFailure(error);
            throw error;
        }
    };

    const allDeviceAlertsRequired = appSettings?.ideal?.security?.requireAllDeviceAlertsInFleet === true;
    const fleetLockedPaths = appSettings?.policy?.lockedPaths ?? [];
    const isFleetReportLocked = (reportPath: string) => isFleetReportControlLocked({
        lockedPaths: fleetLockedPaths,
        reportPath,
        requireAllDeviceAlertsInFleet: allDeviceAlertsRequired,
    });
    const ransomwareEnabled = appSettings?.ideal?.privacy?.ransomwareMonitor?.enabled ?? false;
    const ransomwareThreshold = appSettings?.ideal?.privacy?.ransomwareMonitor?.threshold ?? DEFAULT_RANSOMWARE_THRESHOLD;
    const ransomwareWindowSeconds = appSettings?.ideal?.privacy?.ransomwareMonitor?.windowSeconds ?? DEFAULT_RANSOMWARE_WINDOW_SECONDS;
    const ransomwareAlertCooldownSeconds = appSettings?.ideal?.privacy?.ransomwareMonitor?.alertCooldownSeconds ?? DEFAULT_RANSOMWARE_ALERT_COOLDOWN_SECONDS;
    const ransomwareAttributionMinFiles = appSettings?.ideal?.privacy?.ransomwareMonitor?.attributionMinFiles ?? DEFAULT_RANSOMWARE_ATTRIBUTION_MIN_FILES;
    const ransomwareCustomDirs = appSettings?.ideal?.privacy?.ransomwareMonitor?.customWatchDirs ?? [];
    const ransomwareAction = appSettings?.ideal?.privacy?.ransomwareMonitor?.action ?? DEFAULT_RANSOMWARE_ACTION;
    const ransomwareReportToFleet = allDeviceAlertsRequired
        || appSettings?.ideal?.privacy?.ransomwareMonitor?.reportToFleet === true;
    const patchRansomware = (patch: {
        enabled?: boolean;
        threshold?: number;
        windowSeconds?: number;
        alertCooldownSeconds?: number;
        attributionMinFiles?: number;
        customWatchDirs?: string[];
        action?: RansomwareAction;
        reportToFleet?: boolean;
    }) =>
        patchAppSettings({ ideal: { privacy: { ransomwareMonitor: patch } } } as any).catch(reportSettingsWriteFailure);

    const remoteAccessEnabled = appSettings?.ideal?.privacy?.remoteAccessMonitor?.enabled ?? false;
    const remoteAccessTools = appSettings?.ideal?.privacy?.remoteAccessMonitor?.tools ?? null;
    const patchRemoteAccess = (patch: { enabled?: boolean; tools?: Record<string, boolean> }) =>
        patchAppSettings({ ideal: { privacy: { remoteAccessMonitor: patch } } } as any).catch(reportSettingsWriteFailure);

    const glassesEnabled = appSettings?.ideal?.privacy?.glassesMonitor?.enabled === true;
    const patchGlasses = (patch: { enabled: boolean }) =>
        patchAppSettings({ ideal: { privacy: { glassesMonitor: patch } } } as any).catch(reportSettingsWriteFailure);

    const authAnomaly = appSettings?.ideal?.privacy?.authAnomalyMonitor;
    const authAnomalyEnabled = authAnomaly?.enabled ?? false;
    const authAnomalyPolicy = {
        failedBurstThreshold: authAnomaly?.failedBurstThreshold ?? DEFAULT_AUTH_FAILED_BURST_THRESHOLD,
        failedBurstWindowSecs: authAnomaly?.failedBurstWindowSecs ?? DEFAULT_AUTH_FAILED_BURST_WINDOW_SECS,
        workStartHour: authAnomaly?.workStartHour ?? DEFAULT_AUTH_WORK_START_HOUR,
        workEndHour: authAnomaly?.workEndHour ?? DEFAULT_AUTH_WORK_END_HOUR,
        workDays: authAnomaly?.workDays ?? [...DEFAULT_AUTH_WORK_DAYS],
        timeBasis: (authAnomaly?.timeBasis ?? "local") as AuthAnomalyTimeBasis,
        detectRdp: authAnomaly?.detectRdp ?? true,
        detectNewAccounts: authAnomaly?.detectNewAccounts ?? true,
        detectOffHours: authAnomaly?.detectOffHours ?? true,
        alertDebounceSecs: authAnomaly?.alertDebounceSecs ?? DEFAULT_AUTH_ALERT_DEBOUNCE_SECS,
        reportToFleet: allDeviceAlertsRequired || authAnomaly?.reportToFleet !== false,
    };
    const patchAuthAnomaly = (patch: Partial<typeof authAnomalyPolicy> & { enabled?: boolean }) =>
        patchAppSettings({ ideal: { privacy: { authAnomalyMonitor: patch } } } as any).catch(reportSettingsWriteFailure);

    const screenCaptureDetectionEnabled = appSettings?.ideal?.privacy?.screenCapture?.detectionEnabled ?? false;
    const screenCaptureProtectWindow = appSettings?.ideal?.privacy?.screenCapture?.protectWindow ?? false;
    const screenCaptureReportToFleet = allDeviceAlertsRequired
        || appSettings?.ideal?.privacy?.screenCapture?.reportToFleet === true;
    const patchScreenCapture = (patch: { detectionEnabled?: boolean; protectWindow?: boolean; reportToFleet?: boolean }) =>
        patchAppSettings({ ideal: { privacy: { screenCapture: patch } } } as any).catch(reportSettingsWriteFailure);
    const fleetEnabled = appSettings?.app?.fleet?.enabled === true;
    const screenCaptureReportLocked = isFleetReportLocked("privacy.screenCapture.reportToFleet")
        || isFleetReportLocked("notifications.screenCapture.reportToFleet");
    const ransomwareReportLocked = isFleetReportLocked("privacy.ransomwareMonitor.reportToFleet");
    const authAnomalyReportLocked = isFleetReportLocked("privacy.authAnomalyMonitor.reportToFleet");
    const decoyReportLocked = isFleetReportLocked("privacy.decoyMonitor.fleetAlertEnabled");

    // Stats strip — counts active privacy controls and armed monitors.
    // Only rows this user can see count, so "x/y" can reach y.
    const statToggles = useMemo(
        () => [...privacyToggles, ...CAPABILITY_TOGGLES].filter(t => isToggleRowVisible(t, visibility)),
        [privacyToggles, visibility],
    );
    const activePrivacyCount = useMemo(() => {
        if (!settingsData) return 0;
        return statToggles.filter(t => {
            const val = getByPath(settingsData as any, t.currentPath);
            if (t.checkedWhen !== undefined) return val === t.checkedWhen;
            return Boolean(val);
        }).length;
    }, [settingsData, statToggles]);

    const totalPrivacyCount = statToggles.length;

    const configuredMonitorCount = useMemo(() => {
        let c = 0;
        if (showClipboardGuard && pasteMonitorEnabled) c++;
        if (decoyEnabled) c++;
        if (ransomwareEnabled) c++;
        if (screenCaptureDetectionEnabled) c++;
        if (remoteAccessEnabled) c++;
        return c;
    }, [showClipboardGuard, pasteMonitorEnabled, decoyEnabled, ransomwareEnabled, screenCaptureDetectionEnabled, remoteAccessEnabled]);

    const monitorCount = configuredMonitorCount;

    const warningCount = useMemo(() => {
        if (!settingsData) return 0;
        return privacyToggles.filter(t => {
            if (!t.defaultOn || !isToggleRowVisible(t, visibility)) return false;
            const val = getByPath(settingsData as any, t.currentPath);
            if (t.checkedWhen !== undefined) return val !== t.checkedWhen;
            return !Boolean(val);
        }).length;
    }, [settingsData, privacyToggles, visibility]);

    const monitoringMatchesSearch = useMemo(() => {
        if (!searchQuery.trim()) return true;
        const q = searchQuery.toLowerCase().trim();
        const terms = [
            "alerts",
            "monitoring",
            ...(showClipboardGuard ? ["paste", "clipboard"] : []),
            "decoy",
            "honeypot",
            "ransomware",
            "screen capture",
            "screen privacy",
            "remote access",
            "remote control",
            "shield",
            "gaze",
            "camera",
        ];
        return terms.some((term) => term.includes(q));
    }, [searchQuery, showClipboardGuard]);

    // Results counting for empty state
    const hasResults = useMemo(() => {
        if (!searchQuery.trim()) return true;
        const q = searchQuery.toLowerCase().trim();
        const browserTerms = ["browser", "browsers", "browser hardening", "secure browsers", "extensions", "firefox", "chrome", "edge", "brave"];
        const checkMatch = (t: any) => {
            if (!isToggleRowVisible(t, visibility)) return false;
            const wording = resolveToggleText(t, 'simple');
            return wording.label.toLowerCase().includes(q) ||
                   wording.description.toLowerCase().includes(q) ||
                   t.label.toLowerCase().includes(q) ||
                   t.description.toLowerCase().includes(q) ||
                   (t.keywords && t.keywords.some((k: string) => k.toLowerCase().includes(q)));
        };
        const matchesBrowserHardening = showExpertPrivacy && browserTerms.some((term) => term.includes(q));
        return privacyToggles.some(checkMatch) || CAPABILITY_TOGGLES.some(checkMatch) || matchesBrowserHardening || (showPrivacyControls && additionalPermissionMatches(q)) || (showMonitoring && monitoringMatchesSearch);
    }, [monitoringMatchesSearch, privacyToggles, searchQuery, showExpertPrivacy, showMonitoring, showPrivacyControls, visibility]);

    const noSearch = !searchQuery.trim();

    return (
        <>
            <div className="panel-container">
                <PanelHeader
                    panelId="privacy"
                    title="Privacy Settings"
                    description="Stop Windows from watching you — telemetry, tracking, app permissions, camera & mic, and one-tap privacy cleanup."
                />

                {/* Stats strip — quick at-a-glance summary */}
                {noSearch && showPrivacyControls && (
                    <div className="privacy-stats-strip">
                        <div className="privacy-stat">
                            <span className="privacy-stat-n" style={{ color: warningCount === 0 ? 'var(--color-success)' : 'var(--color-warning)' }}>
                                {activePrivacyCount}<span className="privacy-stat-total">/{totalPrivacyCount}</span>
                            </span>
                            <span className="privacy-stat-l">Controls on</span>
                        </div>
                        {warningCount > 0 && (
                            <div className="privacy-stat">
                                <span className="privacy-stat-n" style={{ color: 'var(--color-warning)' }}>{warningCount}</span>
                                <span className="privacy-stat-l">Warnings</span>
                            </div>
                        )}
                        {showMonitoring && (
                            <div className="privacy-stat">
                                <span className="privacy-stat-n" style={{ color: monitorCount > 0 ? 'var(--color-info)' : 'var(--color-text-muted)' }}>
                                    {monitorCount}
                                </span>
                                <span className="privacy-stat-l">Monitors armed</span>
                            </div>
                        )}
                        <div className="privacy-stat-divider" />
                        <div className="privacy-stat-pills">
                            {warningCount === 0 && activePrivacyCount > 0 && (
                                <span className="privacy-pill privacy-pill-ok">All safe</span>
                            )}
                            {warningCount > 0 && (
                                <span className="privacy-pill privacy-pill-warn">{warningCount} setting{warningCount > 1 ? 's' : ''} exposed</span>
                            )}
                            {monitorCount === 0 && showMonitoring && (
                                <span className="privacy-pill privacy-pill-mute">No monitors active</span>
                            )}
                        </div>
                    </div>
                )}

                <Tabs value={activeTab} onValueChange={setActiveTab}>
                    <TabsList className="w-full flex-wrap justify-start">
                        {showPrivacyControls && <TabsTrigger value="tracking">Privacy &amp; Tracking</TabsTrigger>}
                        {showPrivacyControls && <TabsTrigger value="capabilities">App Capabilities</TabsTrigger>}
                        {showMonitoring && <TabsTrigger value="monitor">Monitor</TabsTrigger>}
                    </TabsList>

                    {showPrivacyControls && (
                        <TabsContent value="tracking">
                            <ToggleSection
                                section={{
                                    ...PRIVACY_SECTIONS[0],
                                    title: isAdvanced ? PRIVACY_SECTIONS[0].title : "Privacy basics",
                                }}
                                toggles={privacyToggles}
                                gridClassName="privacy-3col-grid privacy-compact-grid"
                                searchQuery={searchQuery}
                            />
                        </TabsContent>
                    )}

                    {showPrivacyControls && (
                        <TabsContent value="capabilities">
                            <ToggleSection
                                section={{
                                    ...CAPABILITY_SECTIONS[0],
                                    title: isAdvanced ? CAPABILITY_SECTIONS[0].title : "App permissions",
                                }}
                                toggles={CAPABILITY_TOGGLES}
                                gridClassName="privacy-compact-grid capability-grid"
                                searchQuery={searchQuery}
                            />
                            {additionalPermissionMatches(searchQuery) && <AdditionalAppPermissions searchQuery={searchQuery} />}
                        </TabsContent>
                    )}

                    {showMonitoring && (
                        <TabsContent value="monitor" className="flex flex-col gap-4">
                            {/* Browser discovery has its own loading state. The preflight above starts it
                              * alongside Privacy Shield status, so this card never delays Shield controls. */}
                            {showExpertPrivacy && (
                                <BrowserHardeningSection
                                    isAdvanced={isAdvanced}
                                    searchQuery={searchQuery}
                                />
                            )}
                            {monitoringMatchesSearch && (
                                <SectionCard title="Alerts & Monitoring">
                                    {/* Two STATIC columns, not a CSS grid and not CSS multi-column.
                                      * A grid's row track is sized to its tallest cell, so a short
                                      * card next to a tall one leaves a fixed gap that never closes.
                                      * CSS multi-column (tried previously) has the opposite problem:
                                      * the browser recomputes which cells belong to which column on
                                      * every height change, so expanding one card could shuffle
                                      * OTHER cards into a different column entirely — cards visibly
                                      * jumping around, which is exactly the "moved away from their
                                      * original position" bug this panel's own history already
                                      * flagged once. A card's column membership must never change:
                                      * each cell below is permanently assigned to the left or right
                                      * column at author-time (interleaved so Privacy Shield's much
                                      * larger footprint doesn't stack against another large card).
                                      * Each column is plain block/flex flow, so when a card in that
                                      * column expands, only the cards BELOW IT IN THAT SAME COLUMN
                                      * move down by exactly that amount — normal document flow,
                                      * no dead space, and the other column never moves at all. */}
                                    <div className="privacy-monitoring-shell">
                                    <div className="privacy-monitoring-columns">
                                        <div className="privacy-monitor-col">
                                            <div className="privacy-monitor-cell"><PrivacyShieldCard /></div>
                                            <div className="privacy-monitor-cell">
                                                <ScreenCaptureSection
                                                    detectionEnabled={screenCaptureDetectionEnabled}
                                                    protectWindow={screenCaptureProtectWindow}
                                                    reportToFleet={screenCaptureReportToFleet}
                                                    reportToFleetLocked={screenCaptureReportLocked}
                                                    fleetEnabled={fleetEnabled}
                                                    onPatch={patchScreenCapture}
                                                />
                                            </div>
                                            <div className="privacy-monitor-cell">
                                                <AuthAnomalySection
                                                    enabled={authAnomalyEnabled}
                                                    {...authAnomalyPolicy}
                                                    fleetReportingRequired={allDeviceAlertsRequired}
                                                    fleetReportingLocked={authAnomalyReportLocked}
                                                    onPatch={patchAuthAnomaly}
                                                />
                                            </div>
                                            <div className="privacy-monitor-cell">
                                                <GlassesMonitorSection enabled={glassesEnabled} onPatch={patchGlasses} />
                                            </div>
                                            <div className="privacy-monitor-cell"><ArgusDlpSection /></div>
                                            <div className="privacy-monitor-cell"><UsbDevicesSection /></div>
                                        </div>
                                        <div className="privacy-monitor-col">
                                            <div className="privacy-monitor-cell">
                                                <RemoteAccessMonitorSection
                                                    isAdvanced={isAdvanced}
                                                    searchQuery=""
                                                    enabled={remoteAccessEnabled}
                                                    toolOverrides={remoteAccessTools}
                                                    onPatch={patchRemoteAccess}
                                                    rdpProtection={<RdpIdleCard embedded />}
                                                />
                                            </div>
                                            <div className="privacy-monitor-cell">
                                                <RansomwareMonitorSection
                                                    isAdvanced={isAdvanced}
                                                    searchQuery=""
                                                    enabled={ransomwareEnabled}
                                                    threshold={ransomwareThreshold}
                                                    windowSeconds={ransomwareWindowSeconds}
                                                    alertCooldownSeconds={ransomwareAlertCooldownSeconds}
                                                    attributionMinFiles={ransomwareAttributionMinFiles}
                                                    customWatchDirs={ransomwareCustomDirs}
                                                    action={ransomwareAction}
                                                    reportToFleet={ransomwareReportToFleet}
                                                    fleetReportingLocked={ransomwareReportLocked}
                                                    onPatchRansomware={patchRansomware}
                                                />
                                            </div>
                                            <div className="privacy-monitor-cell">
                                                <DeceptionTripwiresSection
                                                    decoy={{
                                                        isAdvanced,
                                                        searchQuery: "",
                                                        enabled: decoyEnabled,
                                                        enrolledPaths: decoyEnrolledPaths,
                                                        readAuditEnabled: decoyReadAuditEnabled,
                                                        fleetAlertEnabled: decoyFleetAlertEnabled,
                                                        fleetAlertLocked: decoyReportLocked,
                                                        onPatchDecoy: patchDecoy,
                                                    }}
                                                />
                                            </div>
                                            <div className="privacy-monitor-cell"><ArgusTamperSection /></div>
                                            {showClipboardGuard && (
                                                <div className="privacy-monitor-cell">
                                                    <PasteMonitorSection
                                                        isAdvanced={isAdvanced}
                                                        searchQuery=""
                                                        enabled={pasteMonitorEnabled}
                                                        categories={pasteMonitorCategories}
                                                        cryptoSwapEnabled={pasteCryptoSwapEnabled}
                                                        autoClearEnabled={pasteAutoClearEnabled}
                                                        autoClearSeconds={pasteAutoClearSeconds}
                                                        autoClearOnLock={pasteAutoClearOnLock}
                                                        customRules={localRules}
                                                        fleetRules={fleetRules}
                                                        localRuleLoadState={localRuleLoadState}
                                                        onChangeLocalRules={saveLocalRules}
                                                        onPatchClipboard={patchClipboard}
                                                    />
                                                </div>
                                            )}
                                            <div className="privacy-monitor-cell"><PrintMonitoringSection /></div>
                                        </div>
                                    </div>
                                    </div>
                                </SectionCard>
                            )}

                        </TabsContent>
                    )}
                </Tabs>

                {/* Calculator Mode moved to the Secret Settings panel (2026-06-12). */}

                {!hasResults && (
                    <GlobalSearchNoResults searchQuery={searchQuery} currentPanelId="privacy" />
                )}
            </div>
        </>
    );
}
