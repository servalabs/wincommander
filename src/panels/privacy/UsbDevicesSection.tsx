import { useCallback, useEffect, useId, useMemo, useRef, useState } from 'react';
import type { ReactNode } from 'react';
import { invoke } from '@tauri-apps/api/core';
import { listen } from '@tauri-apps/api/event';
import { Button, Spinner, Switch, Tag } from '@/components/ui/bp';
import type { Intent } from '@/components/ui/bp';
import SectionCard from '../../components/shared/SectionCard';
import PrivacyEventTable from './PrivacyEventTable';
import TierGate from '../../components/shared/TierGate';
import useEntitlements from '../../hooks/useEntitlements';
import useVisiblePolling from '../../hooks/useVisiblePolling';
import { useAppConfirm } from '../../components/shared/AppConfirmDialog';
import { useAppState } from '../../context/AppContext';
import { reportSettingsWriteFailure } from '../../lib/settingsWriteRecovery';
import { formatTrustScore, trustScoreTone } from '../../lib/usbTrust';
import { showError, showSuccess } from '../../utils/toast';
import { useUsbHidApproval } from '../../context/UsbHidApprovalContext';
import { DEFAULT_USB_HID_APPROVAL_TTL_SECS, isUsbHidApprovalGateOn } from '../../lib/usbHidApproval';
import UsbHidApprovalGateSettings from './UsbHidApprovalGateSettings';
import UsbPolicyBlockSetting from './UsbPolicyBlockSetting';
import { liftUsbPolicyBlock } from '../../hooks/useUsbPolicyBlock';
import { newDiagnosticOperationId, recordDiagnostic } from '../../lib/diagnostics';
import { changeUsbPreference, compareUsbTimelineEvents, isCurrentUsbSession, matchUsbVolume, usbEventState, usbMonitorPresentation, usbPolicyReceiptVerified, usbPolicyTimelineRows, usbReadOnlyPolicyReceiptVerified, usbVolumeAccessState, usbWindowsDeviceState } from '../../lib/usbTimeline';
import type { UsbObservedEvent } from '../../lib/usbTimeline';

interface UsbMonitorFailure {
  code: string;
  message: string;
  recoveryAction: string;
}

interface UsbMonitorStatus {
  running: boolean;
  notify: boolean;
  connected?: number;
  monitorStartedAt?: number | null;
  lastPollAt?: number | null;
  lastError?: UsbMonitorFailure | null;
  historyCoverage?: 'monitorOnly' | string;
  windowsHistoryAvailable?: boolean;
}

interface UsbDeviceIdentity {
  key: string;
  vid: string;
  pid: string;
  friendlyName: string;
  isHid: boolean;
  isMassStorage: boolean;
  instanceId?: string;
  pnpStatus?: string | null;
  problemCode?: number | null;
}

interface UsbDeviceRecord {
  identity: UsbDeviceIdentity;
  firstSeen?: number;
  lastSeen: number;
  totalPluggedSecs: number;
  sessionCount: number;
}

interface UsbSessionRow {
  deviceKey: string;
  attachedAt: number;
  detachedAt: number | null;
  durationSecs?: number | null;
  volumeLetter?: string | null;
  attachedAtEstimated?: boolean;
  endedUnobservedAt?: number | null;
}

interface UsbTimeline {
  records: Record<string, UsbDeviceRecord>;
  sessions: UsbSessionRow[];
  events?: UsbObservedEvent[];
  currentKeys?: string[];
  monitorStartedAt?: number | null;
  lastPollAt?: number | null;
  historyCoverage?: 'monitorOnly' | string;
  windowsHistoryAvailable?: boolean;
}

type DeviceCategory = 'Keyboard / HID' | 'Storage' | 'USB device';

interface UsbTimelineEntry {
  key: string;
  instanceId: string;
  friendlyName: string;
  category: DeviceCategory;
  pnpStatus?: string | null;
  problemCode?: number | null;
  lastSeen: number;
  totalPluggedSecs: number;
  sessionCount: number;
  attached: boolean;
  driveLetter: string | null;
  openSinceEpoch: number | null;
}

type TimelineState = string;
type TimelineSource = 'Current monitor run' | 'Persisted monitor record' | 'Pro policy record';

interface TimelineEvent {
  id: string;
  deviceKey: string;
  name: string;
  category: DeviceCategory;
  state: TimelineState;
  at: number;
  sortOrder?: number;
  durationSecs: number | null;
  source: TimelineSource;
  detail?: string;
}

interface UsbTrustScore {
  deviceKey: string;
  score: number;
  signals: {
    serialStable: boolean;
    isHid: boolean;
    isMassStorage: boolean;
    knownVendor: boolean;
    hidAlerts: number;
    quarantineActions: number;
    transferBytes: number;
  };
}

interface UsbTransferStat {
  deviceKey: string;
  friendlyName: string;
  readBytes: number;
  writeBytes: number;
  lastSampleEpoch: number;
}

interface UsbVolume {
  driveLetter: string;
  instanceId: string;
  label: string;
  model: string;
  serial: string;
  readOnly?: boolean | null;
}

interface UsbPolicyStatus {
  deviceKey: string;
  instanceId: string;
  problemCode?: number | null;
  status?: string | null;
  volumes?: Array<{
    driveLetter?: string | null;
    readOnly?: boolean | null;
  }>;
}

interface HidInjectionAlert {
  deviceKey: string;
  friendlyName: string;
  detectedAt: string;
  gapsSampled: number;
  medianGapMs: number;
  recentHidDevice: string | null;
  redFlag: 'hidOnly' | 'composite' | 'unknown';
  severity: 'danger' | 'warning';
}

type AutoSandboxMode = 'off' | 'observe' | 'enforce';

interface AutoSandboxStatus {
  running: boolean;
  mode: AutoSandboxMode;
  recentCount: number;
  allowKeys: string[];
  allowVids: string[];
  actOnHid: boolean;
}

interface AutoActionRecord {
  time: string;
  deviceKey: string;
  friendlyName: string;
  action: 'ignore' | 'alert' | 'quarantine';
  enforced: boolean;
  detail: string;
}

function InfoButton({ label, children }: { label: string; children: ReactNode }) {
  const id = useId();
  const [open, setOpen] = useState(false);
  const [pinned, setPinned] = useState(false);

  const close = useCallback(() => {
    setOpen(false);
    setPinned(false);
  }, []);

  return (
    <span className="relative inline-flex items-center">
      <button
        type="button"
        className="inline-flex h-5 w-5 items-center justify-center rounded-full border border-white/15 text-[11px] opacity-70 hover:opacity-100 focus-visible:outline focus-visible:outline-2 focus-visible:outline-offset-2"
        aria-label={label}
        aria-expanded={open}
        aria-describedby={open ? id : undefined}
        onMouseEnter={() => setOpen(true)}
        onMouseLeave={() => { if (!pinned) setOpen(false); }}
        onFocus={() => setOpen(true)}
        onBlur={() => { if (!pinned) setOpen(false); }}
        onClick={() => {
          const next = !open;
          setPinned(next);
          setOpen(next);
        }}
        onKeyDown={(event) => {
          if (event.key === 'Escape') {
            event.preventDefault();
            close();
            event.currentTarget.blur();
          }
        }}
      >
        i
      </button>
      {open && (
        <span
          id={id}
          role="tooltip"
          className="absolute left-6 top-0 z-30 w-72 rounded-md border border-white/15 bg-[var(--surface)] p-2 text-xs leading-relaxed shadow-xl"
        >
          {children}
        </span>
      )}
    </span>
  );
}

function formatBytes(value: number): string {
  if (value < 1024) return `${value} B`;
  if (value < 1024 ** 2) return `${(value / 1024).toFixed(1)} KB`;
  if (value < 1024 ** 3) return `${(value / 1024 ** 2).toFixed(1)} MB`;
  return `${(value / 1024 ** 3).toFixed(2)} GB`;
}

function formatDuration(secs: number | null): string {
  if (secs == null) return 'Unavailable';
  if (secs < 60) return `${Math.max(0, secs)}s`;
  if (secs < 3600) return `${Math.floor(secs / 60)}m ${secs % 60}s`;
  return `${Math.floor(secs / 3600)}h ${Math.floor((secs % 3600) / 60)}m`;
}

function safeDate(epochSeconds: number): string {
  if (!Number.isFinite(epochSeconds) || epochSeconds <= 0) return 'Unknown time';
  return new Date(epochSeconds * 1000).toLocaleString();
}

function safeFriendlyName(identity: UsbDeviceIdentity): string {
  const supplied = identity.friendlyName?.trim();
  if (supplied) return supplied;
  if (identity.isMassStorage) return 'USB storage device';
  if (identity.isHid) return 'USB input device';
  return 'USB device';
}

function categoryFor(identity: UsbDeviceIdentity): DeviceCategory {
  if (identity.isMassStorage) return 'Storage';
  if (identity.isHid) return 'Keyboard / HID';
  return 'USB device';
}

function isInternalUsbPlumbing(identity: UsbDeviceIdentity): boolean {
  if (identity.isMassStorage || identity.isHid) return false;
  const label = `${identity.friendlyName ?? ''} ${identity.instanceId ?? ''}`.toLowerCase();
  return /root hub|host controller|generic usb hub|usb composite device|usb hub|xhci|ehci|ohci|uhci/.test(label);
}

function humanizeUsbError(error: unknown): string {
  const value = String(error).replace(/^Error:\s*/i, '');
  if (value.includes('PRO_NOT_INSTALLED')) {
    return 'This action needs WinCommander Pro installed. Open Settings → Pro to install it.';
  }
  if (/access denied|permission/i.test(value)) {
    return 'Windows denied USB device access. Run WinCommander with the required administrator permissions, then retry.';
  }
  if (/timed out/i.test(value)) {
    return 'The Windows USB device query timed out. Refresh once; if it repeats, restart WinCommander and check the Plug and Play service.';
  }
  if (/usb timeline|machine-state|programdata/i.test(value)) {
    return 'Stored USB monitor data could not be read or saved. Check ProgramData permissions and free disk space, then refresh.';
  }
  return value;
}

function volumeForEntry(entry: UsbTimelineEntry, volumes: UsbVolume[]): UsbVolume | undefined {
  return matchUsbVolume(entry, volumes);
}

function volumesForEntry(entry: UsbTimelineEntry, volumes: UsbVolume[]): UsbVolume[] {
  if (entry.category !== 'Storage' || !entry.instanceId) return [];
  return volumes.filter((volume) => volume.instanceId?.toUpperCase() === entry.instanceId.toUpperCase());
}

function displayNameForEntry(entry: UsbTimelineEntry, volume: UsbVolume | undefined): string {
  if (!volume) return entry.friendlyName;
  const deviceName = volume.model?.trim() || entry.friendlyName;
  const label = volume.label?.trim();
  return `${deviceName}${label && label !== deviceName ? ` · ${label}` : ''} (${volume.driveLetter})`;
}

function physicalDisplayNameForEntry(entry: UsbTimelineEntry, volumes: UsbVolume[]): string {
  const mappedVolumes = volumesForEntry(entry, volumes);
  return mappedVolumes[0]?.model?.trim() || entry.friendlyName;
}

function policyForEntry(entry: UsbTimelineEntry, policies: Record<string, UsbPolicyStatus>): UsbPolicyStatus | undefined {
  return policies[entry.key] ?? Object.values(policies).find((policy) =>
    !!entry.instanceId && policy.instanceId?.toUpperCase() === entry.instanceId.toUpperCase());
}

function policyVolumeAccess(volume: UsbVolume | undefined, policy: UsbPolicyStatus | undefined) {
  const policyVolume = volume && policy?.volumes?.find((candidate) =>
    candidate.driveLetter?.toUpperCase() === volume.driveLetter.toUpperCase());
  return usbVolumeAccessState(policyVolume ?? volume);
}

function stateIntent(state: TimelineState): Intent | undefined {
  if (state === 'Connected now' || state === 'Block verified' || state === 'Allow verified') return 'success';
  if (state.endsWith('failed')) return 'danger';
  if (state === 'Detached') return undefined;
  if (state === 'State unknown') return 'warning';
  return 'primary';
}

function isToday(value: string): boolean {
  const parsed = new Date(value);
  if (Number.isNaN(parsed.getTime())) return false;
  const now = new Date();
  return parsed.getFullYear() === now.getFullYear()
    && parsed.getMonth() === now.getMonth()
    && parsed.getDate() === now.getDate();
}

export default function UsbDevicesSection() {
  const { hasPaid, isLoading: entitlementLoading } = useEntitlements();
  const advancedAvailable = hasPaid && !entitlementLoading;
  const { appSettings, patchAppSettings, refreshSettings } = useAppState();
  const requestConfirm = useAppConfirm();
  const {
    status: hidApprovalStatus,
    refreshStatus: refreshHidApprovalStatus,
    start: startHidApprovalGate,
    stop: stopHidApprovalGate,
  } = useUsbHidApproval();

  const [status, setStatus] = useState<UsbMonitorStatus>({ running: false, notify: true });
  const [entries, setEntries] = useState<UsbTimelineEntry[]>([]);
  const [sessions, setSessions] = useState<UsbSessionRow[]>([]);
  const [observedEvents, setObservedEvents] = useState<UsbObservedEvent[]>([]);
  const refreshInFlight = useRef<Promise<void> | null>(null);
  const [currentKeys, setCurrentKeys] = useState<Set<string>>(new Set());
  const [monitorStartedAt, setMonitorStartedAt] = useState<number | null>(null);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [volumes, setVolumes] = useState<UsbVolume[]>([]);
  const [policyStatuses, setPolicyStatuses] = useState<Record<string, UsbPolicyStatus>>({});
  const [trustScores, setTrustScores] = useState<Record<string, UsbTrustScore>>({});
  // A command acknowledgement is not proof that Windows disabled a device.
  // Keep only an explicitly non-authoritative requested state until the
  // service exposes a verified policy receipt.
  const [pendingBlockKeys, setPendingBlockKeys] = useState<Set<string>>(new Set());
  const [proInstalled, setProInstalled] = useState(true);
  const [nowSec, setNowSec] = useState(() => Math.floor(Date.now() / 1000));

  const [metering, setMetering] = useState(false);
  const [stats, setStats] = useState<UsbTransferStat[]>([]);
  const [hidGuardRunning, setHidGuardRunning] = useState(false);
  const [hidSensitivity, setHidSensitivity] = useState<'lenient' | 'balanced' | 'strict'>('balanced');
  const [hidThresholds, setHidThresholds] = useState({ humanFloorMs: 30, minBurstKeys: 12 });
  const [hidAlerts, setHidAlerts] = useState<HidInjectionAlert[]>([]);
  const [autoSandboxRunning, setAutoSandboxRunning] = useState(false);
  const [autoSandboxMode, setAutoSandboxMode] = useState<AutoSandboxMode>('observe');
  const [autoSandboxConfig, setAutoSandboxConfig] = useState({ allowKeys: [] as string[], allowVids: [] as string[], actOnHid: false });
  const [autoActions, setAutoActions] = useState<AutoActionRecord[]>([]);
  const [autoSandboxBusy, setAutoSandboxBusy] = useState(false);
  const [hidApprovalBusy, setHidApprovalBusy] = useState(false);

  const hidApprovalGateEnabled = isUsbHidApprovalGateOn(advancedAvailable, hidApprovalStatus);
  const masterEnabled = appSettings?.ideal?.privacy?.usbSecurity?.monitorEnabled === true;
  const policyBlockSaved = appSettings?.ideal?.privacy?.usbSecurity?.policyBlockEnabled === true;
  // The monitor can be running while its next-start preference is still off.
  // Runtime controls must follow the observed process state, not that saved preference.
  const protectionActive = status.running;
  const childControlsDisabled = busy || !protectionActive;
  const advancedPolicyUnavailableReason = busy
    ? 'A USB action is in progress. Windows state will refresh when it finishes.'
    : !protectionActive
      ? 'Arm USB Protection to use Windows device controls.'
      : !proInstalled
        ? 'Install WinCommander Pro to use Windows device controls.'
        : !advancedAvailable
          ? 'An active WinCommander Pro entitlement is required for Windows device controls.'
          : null;
  const hidApprovalTtlSecs = appSettings?.ideal?.privacy?.usbSecurity?.hidApprovalTtlSecs
    ?? DEFAULT_USB_HID_APPROVAL_TTL_SECS;

  const recordUsbFailure = useCallback((action: string, errorCode: string, attempted = true) => {
    recordDiagnostic({
      operationId: newDiagnosticOperationId('usb'), feature: 'usb', action, stage: attempted ? 'windows_apply' : 'validation',
      lifecycle: attempted ? 'applied' : 'acknowledged', outcome: 'failed', errorCode, severity: 'warn', retryability: 'manual',
      suggestedNextAction: 'retry', privacyClass: 'local_sensitive',
    });
  }, []);

  const refreshVolumes = useCallback(async () => {
    try {
      const result = await invoke<UsbVolume[]>('get_usb_storage_volumes');
      setVolumes(Array.isArray(result) ? result : []);
    } catch {
      setVolumes([]);
    }
  }, []);

  const refreshAdvanced = useCallback(async (visibleEntries: UsbTimelineEntry[]) => {
    if (!advancedAvailable) {
      setTrustScores({});
      setMetering(false);
      setStats([]);
      setHidGuardRunning(false);
      setHidAlerts([]);
      setAutoSandboxRunning(false);
      setAutoActions([]);
      setPolicyStatuses({});
      return;
    }

    const [meterStatus, transferStats, hidStatus, alerts, sandboxStatus, sandboxRecent, policyStatus] = await Promise.allSettled([
      invoke<boolean>('usb_metering_status'),
      invoke<UsbTransferStat[]>('get_usb_transfer_stats'),
      invoke<{ running: boolean; sensitivity?: 'lenient' | 'balanced' | 'strict'; humanFloorMs?: number; minBurstKeys?: number }>('usb_hid_guard_status'),
      invoke<HidInjectionAlert[]>('get_usb_hid_alerts'),
      invoke<AutoSandboxStatus>('usb_autosandbox_status'),
      invoke<AutoActionRecord[]>('get_usb_autosandbox_recent'),
      invoke<UsbPolicyStatus[]>('get_usb_policy_status'),
      refreshHidApprovalStatus(),
    ]);

    setMetering(meterStatus.status === 'fulfilled' && meterStatus.value === true);
    setStats(transferStats.status === 'fulfilled' && Array.isArray(transferStats.value) ? transferStats.value : []);
    if (hidStatus.status === 'fulfilled') {
      setHidGuardRunning(!!hidStatus.value?.running);
      setHidSensitivity(hidStatus.value?.sensitivity ?? 'balanced');
      setHidThresholds({
        humanFloorMs: hidStatus.value?.humanFloorMs ?? 30,
        minBurstKeys: hidStatus.value?.minBurstKeys ?? 12,
      });
    }
    if (alerts.status === 'fulfilled') setHidAlerts(Array.isArray(alerts.value) ? alerts.value : []);
    if (sandboxStatus.status === 'fulfilled') {
      setAutoSandboxRunning(!!sandboxStatus.value?.running);
      setAutoSandboxMode(sandboxStatus.value?.mode ?? 'observe');
      setAutoSandboxConfig({
        allowKeys: sandboxStatus.value?.allowKeys ?? [],
        allowVids: sandboxStatus.value?.allowVids ?? [],
        actOnHid: !!sandboxStatus.value?.actOnHid,
      });
    }
    if (sandboxRecent.status === 'fulfilled') setAutoActions(Array.isArray(sandboxRecent.value) ? sandboxRecent.value : []);
    if (policyStatus.status === 'fulfilled' && Array.isArray(policyStatus.value)) {
      const next: Record<string, UsbPolicyStatus> = {};
      for (const policy of policyStatus.value) {
        if (policy.deviceKey?.trim()) next[policy.deviceKey] = policy;
      }
      setPolicyStatuses(next);
    } else {
      setPolicyStatuses({});
    }

    const scorePairs = await Promise.all(visibleEntries.map(async (entry) => {
      try {
        const score = await invoke<UsbTrustScore>("usb_device_trust_score", { deviceKey: entry.key });
        return [entry.key, score] as const;
      } catch {
        return null;
      }
    }));
    const nextScores: Record<string, UsbTrustScore> = {};
    scorePairs.forEach((pair) => { if (pair) nextScores[pair[0]] = pair[1]; });
    setTrustScores(nextScores);
  }, [advancedAvailable, refreshHidApprovalStatus]);

  const refreshSnapshot = useCallback(async () => {
    setError(null);
    try {
      const [nextStatus, timeline] = await Promise.all([
        invoke<UsbMonitorStatus>('usb_monitor_status'),
        invoke<UsbTimeline>('get_usb_timeline'),
      ]);
      setStatus(nextStatus);
      const startedAt = nextStatus.monitorStartedAt ?? timeline.monitorStartedAt ?? null;
      setMonitorStartedAt(startedAt && startedAt > 0 ? startedAt : null);

      const explicitCurrentKeys = nextStatus.lastError ? new Set<string>() : Array.isArray(timeline.currentKeys)
        ? new Set(timeline.currentKeys)
        : new Set(
          nextStatus.running && startedAt != null
            ? (timeline.sessions ?? []).filter((row) => row.attachedAt >= startedAt && row.detachedAt == null && row.endedUnobservedAt == null).map((row) => row.deviceKey)
            : [],
        );
      setCurrentKeys(explicitCurrentKeys);
      setSessions(Array.isArray(timeline.sessions) ? timeline.sessions : []);
      setObservedEvents(Array.isArray(timeline.events) ? timeline.events : []);

      const openRows = new Map<string, UsbSessionRow>();
      for (const row of timeline.sessions ?? []) {
        if (isCurrentUsbSession(row, explicitCurrentKeys, startedAt)) {
          openRows.set(row.deviceKey, row);
        }
      }

      const visibleEntries = Object.values(timeline.records ?? {})
        .filter((record) => !isInternalUsbPlumbing(record.identity))
        .map((record): UsbTimelineEntry => {
          const open = openRows.get(record.identity.key);
          return {
            key: record.identity.key,
            instanceId: record.identity.instanceId ?? '',
            friendlyName: safeFriendlyName(record.identity),
            category: categoryFor(record.identity),
            pnpStatus: record.identity.pnpStatus,
            problemCode: record.identity.problemCode,
            lastSeen: record.lastSeen,
            totalPluggedSecs: record.totalPluggedSecs,
            sessionCount: record.sessionCount,
            attached: explicitCurrentKeys.has(record.identity.key),
            driveLetter: open?.volumeLetter ?? null,
            openSinceEpoch: open?.attachedAt ?? null,
          };
        })
        .sort((a, b) => b.lastSeen - a.lastSeen);
      setEntries(visibleEntries);
      await Promise.all([refreshVolumes(), refreshAdvanced(visibleEntries)]);
    } catch (reason) {
      const message = humanizeUsbError(reason);
      setError(message);
      setStatus((current) => ({ ...current, running: false }));
      setCurrentKeys(new Set());
      setEntries((current) => current.map((entry) => ({ ...entry, attached: false })));
      recordUsbFailure('refresh', 'USB.MONITOR.REFRESH_FAILED');
    }
  }, [recordUsbFailure, refreshAdvanced, refreshVolumes]);

  const refresh = useCallback((): Promise<void> => {
    if (refreshInFlight.current) return refreshInFlight.current;
    const pending = refreshSnapshot().finally(() => { refreshInFlight.current = null; });
    refreshInFlight.current = pending;
    return pending;
  }, [refreshSnapshot]);

  useVisiblePolling(refresh, 5000);

  useEffect(() => {
    invoke<{ installed?: boolean }>('get_pro_install_status')
      .then((result) => setProInstalled(!!result?.installed))
      .catch(() => setProInstalled(false));
  }, []);

  useEffect(() => {
    if (!status.running) return;
    const id = window.setInterval(() => setNowSec(Math.floor(Date.now() / 1000)), 1000);
    return () => window.clearInterval(id);
  }, [status.running]);

  useEffect(() => {
    let unmounted = false;
    const attachPromise = listen('usb-device-attached', () => { if (!unmounted) void refresh(); });
    const detachPromise = listen('usb-device-detached', () => { if (!unmounted) void refresh(); });
    return () => {
      unmounted = true;
      void attachPromise.then((unlisten) => unlisten());
      void detachPromise.then((unlisten) => unlisten());
    };
  }, [refresh]);

  useEffect(() => {
    if (!advancedAvailable) return;
    let unmounted = false;
    const alertPromise = listen<HidInjectionAlert>('usb-hid-injection', (event) => {
      if (!unmounted) setHidAlerts((current) => [event.payload, ...current].slice(0, 50));
    });
    const actionPromise = listen<AutoActionRecord>('usb-autosandbox-action', (event) => {
      if (!unmounted) setAutoActions((current) => [event.payload, ...current].slice(0, 50));
    });
    return () => {
      unmounted = true;
      void alertPromise.then((unlisten) => unlisten());
      void actionPromise.then((unlisten) => unlisten());
    };
  }, [advancedAvailable]);

  const timelineEvents = useMemo<TimelineEvent[]>(() => {
    const byKey = new Map(entries.map((entry) => [entry.key, entry]));
    const events: TimelineEvent[] = [];
    for (const session of sessions) {
      const entry = byKey.get(session.deviceKey);
      if (!entry) continue;
      const volume = volumeForEntry(entry, volumes);
      const name = displayNameForEntry(entry, volume);
      const sourceFor = (time: number): TimelineSource => monitorStartedAt != null && time >= monitorStartedAt
        ? 'Current monitor run'
        : 'Persisted monitor record';
      const connected = isCurrentUsbSession(session, currentKeys, monitorStartedAt);
      const attachState: TimelineState = session.detachedAt == null && !connected
        ? 'State unknown'
        : connected
          ? 'Connected now'
          : session.attachedAtEstimated
            ? 'Present when armed'
            : 'Attached';
      events.push({
        id: `${session.deviceKey}:attach:${session.attachedAt}`,
        deviceKey: session.deviceKey,
        name,
        category: entry.category,
        state: attachState,
        at: session.attachedAt,
        durationSecs: connected ? Math.max(0, nowSec - session.attachedAt) : null,
        source: sourceFor(session.attachedAt),
      });
      if (session.detachedAt != null) {
        events.push({
          id: `${session.deviceKey}:detach:${session.detachedAt}`,
          deviceKey: session.deviceKey,
          name,
          category: entry.category,
          state: 'Detached',
          at: session.detachedAt,
          durationSecs: session.durationSecs ?? Math.max(0, session.detachedAt - session.attachedAt),
          source: sourceFor(session.detachedAt),
        });
      } else if (session.endedUnobservedAt != null) {
        events.push({
          id: `${session.deviceKey}:unknown:${session.endedUnobservedAt}`,
          deviceKey: session.deviceKey,
          name,
          category: entry.category,
          state: 'State unknown',
          at: session.endedUnobservedAt,
          durationSecs: null,
          source: 'Persisted monitor record',
        });
      }
    }
    for (const event of observedEvents) {
      const entry = byKey.get(event.deviceKey);
      const eventVolume = entry && event.volumeLetter
        ? volumes.find((volume) => volume.driveLetter === event.volumeLetter
          && volume.instanceId?.toUpperCase() === entry.instanceId.toUpperCase())
        : entry ? volumeForEntry(entry, volumes) : undefined;
      events.push({
        id: event.id,
        deviceKey: event.deviceKey,
        name: entry ? displayNameForEntry(entry, eventVolume) : `USB device${event.volumeLetter ? ` (${event.volumeLetter})` : ''}`,
        category: entry?.category ?? 'USB device',
        state: usbEventState(event),
        at: event.at,
        sortOrder: event.observedOrder,
        durationSecs: null,
        source: monitorStartedAt != null && event.at >= monitorStartedAt ? 'Current monitor run' : 'Persisted monitor record',
      });
    }
    for (const event of usbPolicyTimelineRows(autoActions)) {
      events.push({ ...event, category: byKey.get(event.deviceKey)?.category ?? 'USB device',
        durationSecs: null, source: 'Pro policy record' });
    }
    return events.sort(compareUsbTimelineEvents);
  }, [autoActions, currentKeys, entries, monitorStartedAt, nowSec, observedEvents, sessions, volumes]);

  const toggleMonitor = useCallback(async (on: boolean) => {
    setBusy(true);
    setError(null);
    try {
      await changeUsbPreference(async () => {
        if (on) {
          await invoke('start_usb_monitor');
        } else {
          // Stop every child collector in the same interaction. App-level
          // reconciliation repeats this defensively after persisted settings
          // change, but the UI must not briefly report Off while they run.
          await Promise.allSettled([
            invoke('stop_usb_monitor'),
            invoke('stop_usb_metering'),
            invoke('stop_usb_hid_guard'),
            invoke('stop_usb_autosandbox'),
            invoke('stop_usb_hid_approval_gate'),
          ]);
          // Awaited on its own: a block that could not be lifted must be said.
          if (policyBlockSaved && await liftUsbPolicyBlock()) await refreshSettings();
        }
      }, () => patchAppSettings({ ideal: { privacy: { usbSecurity: { monitorEnabled: on } } } }), refresh);
    } catch (reason) {
      const message = humanizeUsbError(reason);
      setError(message);
      recordUsbFailure('monitor', 'USB.MONITOR.CONFIG_FAILED');
    } finally {
      setBusy(false);
    }
  }, [patchAppSettings, policyBlockSaved, recordUsbFailure, refresh, refreshSettings]);

  const toggleNotify = useCallback(async (on: boolean) => {
    setBusy(true);
    try {
      await invoke('set_usb_monitor_notify', { enabled: on });
      setStatus((current) => ({ ...current, notify: on }));
    } catch (reason) {
      setError(humanizeUsbError(reason));
      recordUsbFailure('set_notification', 'USB.NOTIFICATION.CONFIG_FAILED');
    } finally {
      setBusy(false);
    }
  }, [recordUsbFailure]);

  const clearTimeline = useCallback(async () => {
    const accepted = await requestConfirm({
      title: 'Clear the USB device timeline?',
      description: 'This permanently removes stored USB monitor records. It does not erase Windows system traces or prove that a device was never used.',
      confirmLabel: 'Clear USB history',
    });
    if (!accepted) return;
    setBusy(true);
    try {
      await invoke('clear_usb_timeline');
      await refresh();
    } catch (reason) {
      setError(humanizeUsbError(reason));
    } finally {
      setBusy(false);
    }
  }, [refresh, requestConfirm]);

  const toggleMetering = useCallback(async (on: boolean) => {
    if (!protectionActive) return;
    setBusy(true);
    setError(null);
    try {
      await changeUsbPreference(
        () => invoke(on ? 'start_usb_metering' : 'stop_usb_metering'),
        () => patchAppSettings({ ideal: { privacy: { usbSecurity: { meteringEnabled: on } } } }),
        refresh,
      );
    } catch (reason) {
      setError(humanizeUsbError(reason));
      recordUsbFailure('metering', 'USB.METERING.CONFIG_FAILED');
    } finally {
      setBusy(false);
    }
  }, [patchAppSettings, protectionActive, recordUsbFailure, refresh]);

  const toggleHidGuard = useCallback(async (on: boolean) => {
    if (!protectionActive) return;
    setBusy(true);
    setError(null);
    try {
      await invoke(on ? 'start_usb_hid_guard' : 'stop_usb_hid_guard');
      await patchAppSettings({ ideal: { privacy: { usbSecurity: { hidGuardEnabled: on } } } }).catch(reportSettingsWriteFailure);
      setHidGuardRunning(on);
      await refresh();
    } catch (reason) {
      setError(humanizeUsbError(reason));
      recordUsbFailure('hid_guard', 'USB.HID_GUARD.CONFIG_FAILED');
    } finally {
      setBusy(false);
    }
  }, [patchAppSettings, protectionActive, recordUsbFailure, refresh]);

  const clearHidAlerts = useCallback(async () => {
    const accepted = await requestConfirm({
      title: 'Clear recent USB HID alerts?',
      description: 'This removes only timing-anomaly metadata. WinCommander never stores the keys that were typed.',
      confirmLabel: 'Clear alerts',
    });
    if (!accepted) return;
    setBusy(true);
    try {
      await invoke('clear_usb_hid_alerts');
      setHidAlerts([]);
    } catch (reason) {
      setError(humanizeUsbError(reason));
    } finally {
      setBusy(false);
    }
  }, [requestConfirm]);

  const setHidSensitivityCmd = useCallback(async (sensitivity: 'lenient' | 'balanced' | 'strict') => {
    if (!protectionActive) return;
    setBusy(true);
    try {
      const next = await invoke<{ humanFloorMs: number; minBurstKeys: number }>('set_usb_hid_guard_sensitivity', { sensitivity });
      setHidSensitivity(sensitivity);
      setHidThresholds(next);
    } catch (reason) {
      setError(humanizeUsbError(reason));
    } finally {
      setBusy(false);
    }
  }, [protectionActive]);

  const blockDevice = useCallback(async (entry: UsbTimelineEntry) => {
    const name = displayNameForEntry(entry, volumeForEntry(entry, volumes));
    const accepted = await requestConfirm({
      title: `Disable “${name}”?`,
      description: 'The device will stop working in Windows until you allow it again. This requires WinCommander Pro and administrator rights.',
      confirmLabel: 'Disable device',
    });
    if (!accepted) return;
    setBusy(true);
    try {
      const receipt = await invoke('block_usb_device', { args: { instanceId: entry.instanceId || entry.key } });
      const verified = usbPolicyReceiptVerified(receipt);
      setPendingBlockKeys((current) => {
        const next = new Set(current);
        if (verified) next.delete(entry.key); else next.add(entry.key);
        return next;
      });
      await refresh();
      void showSuccess(verified
        ? `Windows verified that "${name}" is disabled.`
        : `Block requested for "${name}". Windows verification is pending.`);
    } catch (reason) {
      recordUsbFailure('block', 'USB.BLOCK.FAILED');
      const message = humanizeUsbError(reason);
      setError(message);
      void showError(`Block failed: ${message}`);
    } finally {
      setBusy(false);
    }
  }, [recordUsbFailure, refresh, requestConfirm, volumes]);

  const allowDevice = useCallback(async (entry: UsbTimelineEntry) => {
    const name = displayNameForEntry(entry, volumeForEntry(entry, volumes));
    if (hidApprovalGateEnabled && entry.category === 'Keyboard / HID') {
      recordUsbFailure('allow', 'USB.HID_APPROVAL.REQUIRED', false);
      void showError(`Use the New keyboard approval dialog for "${name}". Generic Allow is disabled while the approval gate is active.`);
      return;
    }
    setBusy(true);
    try {
      const receipt = await invoke('allow_usb_device', { args: { instanceId: entry.instanceId || entry.key } });
      setPendingBlockKeys((current) => {
        const next = new Set(current);
        next.delete(entry.key);
        return next;
      });
      await refresh();
      void showSuccess(usbPolicyReceiptVerified(receipt)
        ? `Windows verified that "${name}" is enabled.`
        : `Allow requested for "${name}". Windows verification is pending.`);
    } catch (reason) {
      recordUsbFailure('allow', 'USB.ALLOW.FAILED');
      const message = humanizeUsbError(reason);
      setError(message);
      void showError(`Allow failed: ${message}`);
    } finally {
      setBusy(false);
    }
  }, [recordUsbFailure, hidApprovalGateEnabled, refresh, volumes]);

  const setVolumeReadonly = useCallback(async (letter: string, readOnly: boolean) => {
    const displayLetter = letter.replace(/:$/, '');
    if (readOnly) {
      const accepted = await requestConfirm({
        title: `Make this USB device read-only from ${displayLetter}:?`,
        description: 'This Windows control applies to the physical USB device, including every partition on it. Writes will be blocked until read-only mode is cleared. Administrator rights are required.',
        confirmLabel: 'Make read-only',
      });
      if (!accepted) return;
    }
    setBusy(true);
    setError(null);
    try {
      const receipt = await invoke<unknown>('set_usb_volume_readonly', { args: { driveLetter: letter, readOnly } });
      if (!usbReadOnlyPolicyReceiptVerified(receipt, readOnly)) {
        throw new Error(`Windows did not verify that the physical USB device is ${readOnly ? 'read-only' : 'writable'}.`);
      }
      await refresh();
      void showSuccess(`Windows verified that the physical USB device is ${readOnly ? 'read-only' : 'writable'}.`);
    } catch (reason) {
      recordUsbFailure('storage_readonly', 'USB.STORAGE_READONLY.FAILED');
      const message = humanizeUsbError(reason);
      setError(message);
      void showError(`Read-only change failed: ${message}`);
    } finally {
      setBusy(false);
    }
  }, [recordUsbFailure, refresh, requestConfirm]);

  const setHidApprovalGateEnabled = useCallback(async (enabled: boolean) => {
    if (!protectionActive) return;
    setHidApprovalBusy(true);
    try {
      if (enabled) await startHidApprovalGate(hidApprovalTtlSecs);
      else await stopHidApprovalGate();
      await patchAppSettings({ ideal: { privacy: { usbSecurity: { hidApprovalGateEnabled: enabled } } } });
    } catch (reason) {
      setError(humanizeUsbError(reason));
    } finally {
      setHidApprovalBusy(false);
    }
  }, [hidApprovalTtlSecs, patchAppSettings, protectionActive, startHidApprovalGate, stopHidApprovalGate]);

  const setHidApprovalTtlSecs = useCallback(async (approvalTtlSecs: number) => {
    if (!protectionActive) return;
    setHidApprovalBusy(true);
    try {
      await startHidApprovalGate(approvalTtlSecs);
      await patchAppSettings({ ideal: { privacy: { usbSecurity: { hidApprovalTtlSecs: approvalTtlSecs } } } });
    } catch (reason) {
      setError(humanizeUsbError(reason));
    } finally {
      setHidApprovalBusy(false);
    }
  }, [patchAppSettings, protectionActive, startHidApprovalGate]);

  const toggleAutoSandbox = useCallback(async (on: boolean) => {
    if (!protectionActive) return;
    setAutoSandboxBusy(true);
    try {
      await invoke(on ? 'start_usb_autosandbox' : 'stop_usb_autosandbox');
      await patchAppSettings({ ideal: { privacy: { usbSecurity: { autoSandboxEnabled: on } } } }).catch(reportSettingsWriteFailure);
      setAutoSandboxRunning(on);
      await refresh();
    } catch (reason) {
      setError(humanizeUsbError(reason));
    } finally {
      setAutoSandboxBusy(false);
    }
  }, [patchAppSettings, protectionActive, refresh]);

  const setAutoSandboxModeCmd = useCallback(async (mode: AutoSandboxMode) => {
    if (!protectionActive) return;
    setAutoSandboxBusy(true);
    try {
      const current = await invoke<AutoSandboxStatus>('usb_autosandbox_status').catch(() => null);
      if (mode === 'enforce' && current?.actOnHid) {
        const accepted = await requestConfirm({
          title: 'Enforce automatic keyboard quarantine?',
          description: 'A newly attached untrusted keyboard can be disabled after detection. Continue only if you have tested a recovery path.',
          confirmLabel: 'Enforce with HID scope',
        });
        if (!accepted) return;
      }
      await invoke('set_usb_autosandbox_config', {
        config: {
          mode,
          allowKeys: current?.allowKeys ?? [],
          allowVids: current?.allowVids ?? [],
          actOnHid: current?.actOnHid ?? false,
        },
      });
      setAutoSandboxMode(mode);
      setAutoSandboxConfig({
        allowKeys: current?.allowKeys ?? [],
        allowVids: current?.allowVids ?? [],
        actOnHid: current?.actOnHid ?? false,
      });
    } catch (reason) {
      setError(humanizeUsbError(reason));
    } finally {
      setAutoSandboxBusy(false);
    }
  }, [protectionActive, requestConfirm]);

  const setAutoSandboxHidScope = useCallback(async (actOnHid: boolean) => {
    if (!protectionActive) return;
    if (actOnHid && autoSandboxMode === 'enforce') {
      const accepted = await requestConfirm({
        title: 'Also auto-quarantine newly attached keyboards?',
        description: 'In Enforce mode an untrusted keyboard can be disabled after it attaches. Keep this off unless you have tested recovery.',
        confirmLabel: 'Include HID devices',
      });
      if (!accepted) return;
    }
    setAutoSandboxBusy(true);
    try {
      await invoke('set_usb_autosandbox_config', { config: { mode: autoSandboxMode, ...autoSandboxConfig, actOnHid } });
      setAutoSandboxConfig((current) => ({ ...current, actOnHid }));
    } catch (reason) {
      setError(humanizeUsbError(reason));
    } finally {
      setAutoSandboxBusy(false);
    }
  }, [autoSandboxConfig, autoSandboxMode, protectionActive, requestConfirm]);

  const clearAutoActions = useCallback(async () => {
    const accepted = await requestConfirm({
      title: 'Clear recent USB auto-isolate actions?',
      description: 'This removes the recent automatic USB response records. It does not change the current protection policy.',
      confirmLabel: 'Clear actions',
    });
    if (!accepted) return;
    setAutoSandboxBusy(true);
    try {
      await invoke('clear_usb_autosandbox_recent');
      setAutoActions([]);
    } catch (reason) {
      setError(humanizeUsbError(reason));
    } finally {
      setAutoSandboxBusy(false);
    }
  }, [requestConfirm]);

  const connectedCount = entries.filter((entry) => entry.attached).length;
  const alertsToday = advancedAvailable
    ? hidAlerts.filter((alert) => isToday(alert.detectedAt)).length
      + autoActions.filter((action) => action.action !== 'ignore' && isToday(action.time)).length
    : null;
  const lastEvent = timelineEvents[0] ?? null;
  const monitorFailure = status.lastError ?? null;
  const monitorPresentation = usbMonitorPresentation(masterEnabled, status.running, monitorFailure != null);

  const headerRight = (
    <Tag minimal intent={monitorFailure || monitorPresentation.mismatch ? 'warning' : status.running ? 'success' : 'none'} className="font-mono">
      {monitorPresentation.label.toUpperCase()}
    </Tag>
  );

  return (
    <SectionCard title="USB Protection" icon="usb" headerRight={headerRight}>
      <div className="flex flex-col gap-4">
        <div className="grid grid-cols-2 gap-2 md:grid-cols-4">
          <div className="rounded-md border border-white/10 p-3">
            <div className="text-xs opacity-60">State</div>
            <div className="mt-1 font-mono text-sm font-semibold">{monitorPresentation.label}</div>
          </div>
          <div className="rounded-md border border-white/10 p-3">
            <div className="text-xs opacity-60">Devices currently connected</div>
            <div className="mt-1 font-mono text-sm font-semibold">{status.running ? (monitorFailure ? 'Unknown' : connectedCount) : '—'}</div>
          </div>
          <div className="rounded-md border border-white/10 p-3">
            <div className="text-xs opacity-60">Alerts today</div>
            <div className="mt-1 font-mono text-sm font-semibold">{alertsToday ?? 'N/A'}</div>
          </div>
          <div className="rounded-md border border-white/10 p-3">
            <div className="text-xs opacity-60">Last USB event</div>
            <div className="mt-1 text-sm font-medium">{lastEvent ? safeDate(lastEvent.at) : 'None observed'}</div>
          </div>
        </div>

        <div className="flex items-center gap-2 text-sm opacity-75">
          <span>Monitors USB attach/detach state and optional protection signals; it does not inspect files or typed content.</span>
          <InfoButton label="What USB Protection records">
            The basic monitor stores device presence, a safe Windows-supplied label, category, event time, and observed session duration. It does not log filenames, copied content, keystrokes, or claim activity from periods when monitoring was off.
          </InfoButton>
        </div>
        <div className="text-xs opacity-65">Monitoring reports device activity. It does not by itself block device access; policy results are shown separately.</div>
        {monitorPresentation.mismatch && (
          <div role="status" className="text-xs text-[var(--color-warning)]">
            {status.running
              ? 'Monitoring is running, but the saved startup preference is off. The arm switch can stop the running monitor.'
              : 'The saved startup preference is on, but the monitor is not running.'}
          </div>
        )}

        {monitorFailure && (
          <div role="alert" className="rounded-md border border-[var(--color-warning)]/35 p-3 text-sm">
            <div className="font-semibold">USB watcher needs attention</div>
            <div className="mt-1">{monitorFailure.message}</div>
            <div className="mt-1 text-xs opacity-70">Recovery: {monitorFailure.recoveryAction}</div>
          </div>
        )}
        {error && <div role="alert" className="font-mono text-sm text-[var(--color-danger)]">{error}</div>}

        <section aria-labelledby="usb-timeline-heading" className="flex flex-col gap-2">
          <div className="flex flex-wrap items-center justify-between gap-2">
            <div className="flex items-center gap-2">
              <h3 id="usb-timeline-heading" className="text-sm font-semibold">Timeline</h3>
              <InfoButton label="About USB timeline coverage">
                {status.windowsHistoryAvailable
                  ? 'Windows historical USB traces are available from the current event source and are labelled separately.'
                  : 'This monitor does not import complete Windows USB history. Stored rows are WinCommander monitor records only, so periods before it was armed remain unknown.'}
              </InfoButton>
            </div>
            <div className="flex flex-wrap gap-2 text-[11px]">
              <Tag minimal intent="success">Connected now</Tag>
              <Tag minimal>Persisted monitor records</Tag>
              <Tag minimal intent="warning">Unknown gaps stay unknown</Tag>
            </div>
          </div>

          {!status.running && (
            <div className="rounded-md border border-white/10 p-3 text-sm opacity-75">
              Monitoring is off. Stored records can be reviewed, but WinCommander cannot say what USB activity occurred while protection was off.
            </div>
          )}

          {status.running && !monitorFailure && timelineEvents.length === 0 && (
            <div className="rounded-md border border-white/10 p-3 text-sm opacity-75">
              No USB events have been observed since monitoring started. This does not prove that no USB devices were used before it was armed.
            </div>
          )}

          {timelineEvents.length > 0 && (
            <PrivacyEventTable
              title="USB activity timeline"
              columns={['Time', 'Device', 'Category', 'State', 'Duration', 'Record source']}
              rows={timelineEvents.map((event) => ({
                id: event.id,
                search: `${event.name} ${event.category} ${event.state} ${event.source} ${event.detail ?? ''}`,
                sort: [String(event.sortOrder ?? event.at * 1000), event.name, event.category, event.state, String(event.durationSecs ?? -1), event.source],
                cells: [
                  safeDate(event.at),
                  event.name,
                  event.category,
                  <span key={`${event.id}-state`}><Tag minimal intent={stateIntent(event.state)}>{event.state}</Tag>{event.detail && <span className="mt-1 block opacity-65">{event.detail}</span>}</span>,
                  formatDuration(event.durationSecs),
                  event.source,
                ],
              }))}
            />
          )}
        </section>

        <section aria-labelledby="usb-trusted-heading" className="flex flex-col gap-2 border-t border-white/10 pt-3">
          <div className="flex items-center gap-2">
            <h3 id="usb-trusted-heading" className="text-sm font-semibold">Trusted devices</h3>
            <InfoButton label="How trusted device status is determined">
              Basic monitoring does not assign trust. With Pro, a numeric trust signal and saved policy exceptions can be shown; these are decision aids, not proof that a device is safe.
            </InfoButton>
          </div>
          {entries.length === 0 ? (
            <div className="text-sm opacity-60">No monitored USB devices are available to review.</div>
          ) : (
            <div className="grid gap-2 md:grid-cols-2">
              {entries.map((entry) => {
                const score = trustScores[entry.key];
                const policyTrusted = autoSandboxConfig.allowKeys.includes(entry.key);
                const policy = policyForEntry(entry, policyStatuses);
                const windowsState = usbWindowsDeviceState(policy ? { problemCode: policy.problemCode, pnpStatus: policy.status } : entry);
                const volumeAccess = policyVolumeAccess(volumeForEntry(entry, volumes), policy);
                return (
                  <div key={entry.key} className="rounded-md border border-white/10 p-3">
                    <div className="flex items-start justify-between gap-2">
                      <div>
                        <div className="text-sm font-medium">{displayNameForEntry(entry, volumeForEntry(entry, volumes))}</div>
                        <div className="mt-1 text-xs opacity-60">{entry.category} · {entry.sessionCount} monitored session{entry.sessionCount === 1 ? '' : 's'}</div>
                      </div>
                      <div className="flex flex-wrap justify-end gap-1">
                        {entry.attached && <Tag minimal intent="success">CONNECTED</Tag>}
                        {windowsState === 'allowed' && <Tag minimal intent="success">AVAILABLE — WINDOWS ENABLED</Tag>}
                        {windowsState === 'blocked' && <Tag minimal intent="danger">BLOCKED</Tag>}
                        {windowsState === 'unknown' && <Tag minimal intent="warning">WINDOWS STATUS UNKNOWN</Tag>}
                        {volumeAccess === 'read-only' && <Tag minimal intent="warning">READ-ONLY</Tag>}
                        {volumeAccess === 'writable' && <Tag minimal>WRITABLE</Tag>}
                        {policyTrusted && <Tag minimal intent="success">TRUSTED BY POLICY</Tag>}
                        {score && (
                          <Tag minimal intent={trustScoreTone(score.score)} className="font-mono">
                            Trust score {formatTrustScore(score.score)}
                          </Tag>
                        )}
                      </div>
                    </div>
                  </div>
                );
              })}
            </div>
          )}
        </section>

        <section aria-labelledby="usb-actions-heading" className="flex flex-col gap-3 border-t border-white/10 pt-3">
          <div className="flex items-center gap-2">
            <h3 id="usb-actions-heading" className="text-sm font-semibold">Protection actions</h3>
            <InfoButton label="About USB protection actions">
              Arming starts observation from that point forward. Notifications report attach/detach changes. Clearing the timeline deletes WinCommander records only; it does not change Windows history.
            </InfoButton>
          </div>
          <div className="flex flex-wrap items-center gap-3">
            <Switch
              checked={monitorPresentation.checked}
              disabled={busy}
              onChange={(event) => void toggleMonitor((event.target as HTMLInputElement).checked)}
              label="Arm USB Protection"
            />
            <Switch
              checked={status.notify}
              disabled={busy || !protectionActive}
              onChange={(event) => void toggleNotify((event.target as HTMLInputElement).checked)}
              label="Notify on USB changes"
            />
            <Button icon="refresh" minimal small onClick={() => void refresh()} disabled={busy} aria-label="Refresh USB device timeline">
              Refresh
            </Button>
            <Button icon="trash" minimal small onClick={() => void clearTimeline()} disabled={busy || timelineEvents.length === 0} aria-label="Clear USB device timeline">
              Clear stored records
            </Button>
            {busy && <Spinner size={14} />}
          </div>
          <div className="text-xs opacity-65">
              Clearing records is permanent for WinCommander’s local USB timeline. Pro policy records have a separate clear action below. It does not erase Windows artefacts and must not be used as evidence that a device was never connected.
          </div>
          {!protectionActive && (
            <div className="rounded-md border border-white/10 p-3 text-xs opacity-75">
              Advanced USB settings below are saved configuration, not running. Arm USB Protection before enabling transfer metering, HID alerts, approval gates, or auto-isolate.
            </div>
          )}
        </section>

        <details className="rounded-md border border-white/10 p-3">
          <summary className="cursor-pointer text-sm font-semibold">Transfer monitoring</summary>
          <div className="mt-3 flex flex-col gap-2">
            <TierGate tier="paid" featureLabel="USB transfer metering" fallback={<div className="text-xs opacity-60">WinCommander Pro is required for aggregate transfer metering.</div>}>
              <Switch
                checked={metering}
                disabled={childControlsDisabled}
                onChange={(event) => void toggleMetering((event.target as HTMLInputElement).checked)}
                label="Meter aggregate USB transfer volume"
              />
              <div className="text-xs opacity-60">
                Aggregate byte counts only. Filenames and copied content are not collected.
              </div>
              {stats.length > 0 && (
                <div className="grid gap-1 text-xs">
                  {stats.map((stat) => (
                    <div key={stat.deviceKey}>{stat.friendlyName || 'USB device'}: ↓ {formatBytes(stat.readBytes)} · ↑ {formatBytes(stat.writeBytes)}</div>
                  ))}
                </div>
              )}
            </TierGate>
          </div>
        </details>

        {/* Outside the tier gate: a lapsed licence must still be able to lift the block. */}
        <UsbPolicyBlockSetting hasPaid={advancedAvailable} proInstalled={proInstalled} armed={protectionActive} />

        <TierGate
          tier="paid"
          featureLabel="USB HID anomaly alerts and auto-isolate"
          fallback={<div className="text-xs opacity-60">Pro adds USB HID safety, automatic isolation, and enforcement policy.</div>}
        >
          <div className="flex flex-col gap-3">
            <details className="rounded-md border border-white/10 p-3">
              <summary className="cursor-pointer text-sm font-semibold">Keyboard/HID safety</summary>
              <div className="mt-3 flex flex-col gap-3">
                <Switch
                  checked={hidGuardRunning}
                  disabled={childControlsDisabled}
                  onChange={(event) => void toggleHidGuard((event.target as HTMLInputElement).checked)}
                  label="Alert on abnormal USB keyboard timing"
                />
                <div className="text-xs opacity-60">
                  This is a low-confidence timing correlation. The Windows hook cannot prove which keyboard generated input. Keystroke content is never read or logged.
                </div>
                <div className="flex flex-wrap items-center gap-2 text-xs" role="group" aria-label="USB HID timing sensitivity">
                  {(['lenient', 'balanced', 'strict'] as const).map((preset) => (
                    <Button key={preset} small minimal={hidSensitivity !== preset} aria-pressed={hidSensitivity === preset} disabled={childControlsDisabled} onClick={() => void setHidSensitivityCmd(preset)}>
                      {preset.charAt(0).toUpperCase() + preset.slice(1)}
                    </Button>
                  ))}
                  <span className="opacity-50">{hidThresholds.minBurstKeys}+ timing gaps under {hidThresholds.humanFloorMs}ms</span>
                </div>
                {hidAlerts.length > 0 && (
                  <Button icon="trash" minimal small onClick={() => void clearHidAlerts()} disabled={busy} aria-label="Clear USB HID timing alerts">
                    Clear HID alerts
                  </Button>
                )}
                <UsbHidApprovalGateSettings
                  enabled={hidApprovalGateEnabled}
                  ttlSecs={hidApprovalTtlSecs}
                  status={hidApprovalStatus}
                  busy={hidApprovalBusy || !advancedAvailable || !proInstalled || !protectionActive}
                  onEnabledChange={(enabled) => void setHidApprovalGateEnabled(enabled)}
                  onTtlChange={(ttlSecs) => void setHidApprovalTtlSecs(ttlSecs)}
                />
              </div>
            </details>

            <details className="rounded-md border border-white/10 p-3">
              <summary className="cursor-pointer text-sm font-semibold">Auto-isolate</summary>
              <div className="mt-3 flex flex-col gap-3">
                <Switch
                  checked={autoSandboxRunning}
                  disabled={autoSandboxBusy || !protectionActive}
                  onChange={(event) => void toggleAutoSandbox((event.target as HTMLInputElement).checked)}
                  label="Enable auto-isolate"
                />
                <div className="text-xs opacity-60">
                  Observe alerts only. Enforce can quarantine removable storage after detection. HID enforcement is off by default because disabling a keyboard can lock out input.
                </div>
                <div className="flex flex-wrap gap-2" role="group" aria-label="USB auto-isolate mode">
                  {(['off', 'observe', 'enforce'] as AutoSandboxMode[]).map((m) => (
                    <Button
                      key={m}
                      small
                      minimal={autoSandboxMode !== m}
                      intent={m === 'enforce' && autoSandboxMode === m ? 'danger' : undefined}
                      aria-pressed={autoSandboxMode === m}
                      disabled={autoSandboxBusy || !protectionActive}
                      onClick={() => void setAutoSandboxModeCmd(m)}
                    >
                      {m.charAt(0).toUpperCase() + m.slice(1)}
                    </Button>
                  ))}
                </div>
                <Switch
                  checked={autoSandboxConfig.actOnHid}
                  disabled={autoSandboxBusy || !protectionActive}
                  onChange={(event) => void setAutoSandboxHidScope((event.target as HTMLInputElement).checked)}
                  label="Include newly attached HID keyboards"
                />
                {autoActions.length > 0 && (
                  <Button icon="trash" minimal small onClick={() => void clearAutoActions()} disabled={autoSandboxBusy} aria-label="Clear USB auto-isolate actions">
                    Clear auto-isolate actions
                  </Button>
                )}
              </div>
            </details>

            <details className="rounded-md border border-white/10 p-3">
              <summary className="cursor-pointer text-sm font-semibold">Advanced policy</summary>
              <div className="mt-3 flex flex-col gap-3">
                <div className="text-xs opacity-60">
                  Device disable/allow and storage read-only enforcement require Pro and administrator rights. Dangerous actions keep their warning visible before confirmation.
                </div>
                {advancedPolicyUnavailableReason && (
                  <div role="status" className="rounded-md border border-white/10 p-2 text-xs opacity-75">
                    {advancedPolicyUnavailableReason}
                  </div>
                )}
                {entries.map((entry) => {
                  const name = physicalDisplayNameForEntry(entry, volumes);
                  const volume = volumeForEntry(entry, volumes);
                  const storageVolumes = volumesForEntry(entry, volumes);
                  const blockRequested = pendingBlockKeys.has(entry.key);
                  const approvalControlledHid = hidApprovalGateEnabled && entry.category === 'Keyboard / HID';
                  const policy = policyForEntry(entry, policyStatuses);
                  const windowsState = usbWindowsDeviceState(policy ? { problemCode: policy.problemCode, pnpStatus: policy.status } : entry);
                  const volumeAccess = policyVolumeAccess(volume, policy);
                  const storageStates = storageVolumes.map((storageVolume) => policyVolumeAccess(storageVolume, policy));
                  const storageScope = storageVolumes.map((storageVolume) => storageVolume.driveLetter).join(' + ');
                  const storageReadOnly = storageStates.length > 0 && storageStates.every((state) => state === 'read-only');
                  const storageAccessSummary = storageScope && storageStates.every((state) => state === 'writable')
                    ? `${storageScope} Writable`
                    : storageReadOnly ? `${storageScope} Read-only` : '';
                  const isBlocked = windowsState === 'blocked';
                  return (
                    <div key={`policy-${entry.key}`} className="rounded-md border border-white/10 p-3">
                      <div className="text-sm font-medium">{name}</div>
                      <div className="mt-1 text-xs opacity-60">
                        {windowsState === 'allowed'
                          ? 'Available (Windows enabled)'
                          : windowsState === 'blocked'
                            ? 'Blocked (Windows verified)'
                            : 'Windows status unavailable — refresh before relying on this control.'}
                        {entry.category === 'Storage' && (storageAccessSummary || volumeAccess !== 'unknown')
                          ? ` · ${storageAccessSummary || (volumeAccess === 'read-only' ? 'Read-only' : 'Writable')}`
                          : ''}
                      </div>
                      {blockRequested && (
                        <div className="mt-1 text-xs text-[var(--color-warning)]">Block requested; Windows verification is pending.</div>
                      )}
                      <div className="mt-2 flex flex-wrap gap-1">
                        {isBlocked ? (
                          <Button
                            intent="success"
                            minimal
                            small
                            aria-label={`Allow ${name}`}
                            disabled={busy || !proInstalled || !advancedAvailable || approvalControlledHid || !protectionActive}
                            onClick={() => void allowDevice(entry)}
                            title={approvalControlledHid ? 'Use the New keyboard approval dialog. Generic Allow cannot bypass its human-presence challenge.' : undefined}
                          >
                            Allow
                          </Button>
                        ) : (
                          <Button
                            intent="danger"
                            minimal
                            small
                            aria-label={`Block ${name}`}
                            disabled={busy || blockRequested || !proInstalled || !advancedAvailable || !protectionActive}
                            onClick={() => void blockDevice(entry)}
                          >
                            Block
                          </Button>
                        )}
                        {entry.category === 'Storage' && storageVolumes[0] && (
                          storageReadOnly ? (
                            <Button
                              intent="warning"
                              minimal
                              small
                              aria-label={`Make ${name} ${storageScope} writable`}
                              disabled={busy || !advancedAvailable || !protectionActive}
                              onClick={() => void setVolumeReadonly(storageVolumes[0].driveLetter, false)}
                            >
                              Make {storageScope} writable
                            </Button>
                          ) : (
                            <Button
                              intent="warning"
                              minimal
                              small
                              aria-label={`Make ${name} ${storageScope} read-only`}
                              disabled={busy || storageStates.some((state) => state === 'unknown') || !advancedAvailable || !protectionActive}
                              onClick={() => void setVolumeReadonly(storageVolumes[0].driveLetter, true)}
                            >
                              Make {storageScope} read-only
                            </Button>
                          )
                        )}
                      </div>
                    </div>
                  );
                })}
              </div>
            </details>
          </div>
        </TierGate>
      </div>
    </SectionCard>
  );
}
