import { isImeComposing } from "@/lib/keyboard";
import { Icon } from "./ui/icon";
import { Spinner } from "./ui/spinner";
import { Dialog, DialogContent, DialogHeader, DialogTitle, DialogDescription } from "./ui/dialog";
import { Checkbox } from "./ui/bp";
import { cn } from "../lib/utils";
import { useAppState } from "../context/AppContext";
import { reportSettingsWriteFailure } from "../lib/settingsWriteRecovery";
import { isPrivilegedWriteBlocked, MACHINE_SCOPE_ELEVATION_MESSAGE } from "../lib/machineScopeElevation";
import { getDisplayBranding } from "../lib/branding";
import useBackend, { type EncryptionPartition } from "../hooks/useBackend";
import useVaultDriveLetters from "../hooks/useVaultDriveLetters";
import useQuickMountExplorerPreference from "../hooks/useQuickMountExplorerPreference";
import type { AppSettings, QuickMountSlot } from "../types/settings";
import useVisibility from "../hooks/useVisibility";
import useEntitlements from "../hooks/useEntitlements";
import useBorrowedActive from "../hooks/useBorrowedActive";
import { lazy, memo, Suspense, useState, useEffect, useCallback, useMemo, useRef } from "react";
import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { open as openFilePicker } from "@tauri-apps/plugin-dialog";
import { showSuccess, showError } from "../utils/toast";
import { confirmedBulkDismountMessage, confirmedMountObservationError, selectableDriveLetters, vaultOperationError } from "@/lib/vaultOperationFeedback";
import { notifyPersonalMountSyncWarning, notifyPolicyMountSyncWarning } from "@/lib/vaultSyncWarning";
import VaultOperationNotice, { type VaultNoticeTone } from "./shared/VaultOperationNotice";
import { vaultMountResultConfirmed } from "@/panels/fleet/vaultOperationConfirmation";
import { runOperation } from "../context/OperationContext";
import { displayEraseDetail } from "../lib/cryptoEraseReceipt";
import { isFeatureShown } from "../lib/rolloutPolicy";
import { useRolloutAccess } from "../lib/rolloutStore";
import { DESTRUCT_STEPS, isStepEnabled } from "../types/lockdownSteps";
import { sidebarHiddenActions, DEFAULT_BORROWED_EXTRAS } from "../lib/visibilityDefaults";
import { requestDestructiveCapability } from "../hooks/destructiveAuthz";
import { invalidateDiskCleanupScheduleStatus } from "../panels/maintenance/diskCleanupScheduleState";
import { useActiveTourStepId, useLockdownChoicePendingEnabled } from "../lib/tourActive";
import useVaultAccess, { FLEET_VAULTS_CHANGED_EVENT } from "../hooks/useVaultAccess";
import { createVaultStatusRefresh } from "../lib/vaultStatusRefresh";
import { changeQuickMountSlot } from "../lib/quickMountSlots";
import { canOpenQuickMountDrive, quickMountExplorerTarget, quickMountExplorerTargetForDrive, openQuickMountIfEnabled, type QuickMountExplorerTarget } from "../lib/quickMountObservation";
import { vaultMountResultLabel, type VaultAuthorizedEntry } from "../panels/fleet/vaultAccessTypes";
import useVaultFileActions from "../hooks/useVaultFileActions";
import { rowVaultFileActions } from "../lib/vaultFileActions";
import { vaultPathKey } from "../lib/vaultRename";
import './RightSidebar.css';

// The service can add a preferred mount letter without exposing a container
// path. Keep this narrow display-only extension local to the sidebar until
// the generated renderer contract includes the optional projection field.
type FleetQuickMountEntry = VaultAuthorizedEntry & { preferred_letter?: string | null };

// This large, occasional dialog carries its own legacy UI bridge; keep it out
// of the always-visible quick-action rail until the operator requests it.
const MetadataScrubberDialog = lazy(() => import("./MetadataScrubberDialog"));

// ── Lockdown countdown audio cues (Web Audio — no bundled assets) ──────────
// A short beep on each tick (3-2-1), a low "destruct" tone at zero, and a soft
// confirm tone on abort. Best-effort: silently no-ops if Web Audio is blocked.
let _lockdownAudioCtx: AudioContext | null = null;

const ACTION_LABELS: Record<string, string> = {
    dismount: "Dismount completed for authorized volumes and RAM disks",
};
function lockdownTone(freq: number, durationMs: number, type: OscillatorType = "sine", gain = 0.14) {
    try {
        const Ctx = window.AudioContext || (window as unknown as { webkitAudioContext?: typeof AudioContext }).webkitAudioContext;
        if (!Ctx) return;
        _lockdownAudioCtx = _lockdownAudioCtx ?? new Ctx();
        const ctx = _lockdownAudioCtx;
        const osc = ctx.createOscillator();
        const g = ctx.createGain();
        osc.type = type;
        osc.frequency.value = freq;
        osc.connect(g);
        g.connect(ctx.destination);
        const now = ctx.currentTime;
        g.gain.setValueAtTime(gain, now);
        g.gain.exponentialRampToValueAtTime(0.0001, now + durationMs / 1000);
        osc.start(now);
        osc.stop(now + durationMs / 1000);
    } catch {
        /* audio is best-effort */
    }
}
// Escalating tones: 4 = calm warning, 3 = building, 2 = urgent, 1 = critical
const COUNTDOWN_TONES: Record<number, [number, number]> = {
    4: [400, 120],
    3: [500, 130],
    2: [630, 145],
    1: [780, 165],
};
function lockdownCountdownBeep(count: number) {
    const [freq, dur] = COUNTDOWN_TONES[count] ?? [680, 130];
    lockdownTone(freq, dur, "square", 0.1);
}
const lockdownFire = () => lockdownTone(150, 700, "sawtooth", 0.22);
const lockdownAbort = () => lockdownTone(520, 220, "sine", 0.12);

// V2 rail action button (replaces Blueprint <ActionBtn> in the right rail).
// Accepts the Blueprint-ish props the call sites pass; only the relevant
// ones are used (minimal/large are layout no-ops here).
interface ActionBtnProps {
    icon: string;
    className?: string;
    intent?: "danger" | "primary" | "success" | "warning" | "none" | string;
    minimal?: boolean;
    large?: boolean;
    loading?: boolean;
    disabled?: boolean;
    onClick?: () => void;
    ariaLabel: string;
}

function ActionBtn({ icon, className, intent, loading, disabled, onClick, ariaLabel }: ActionBtnProps) {
    return (
        <button
            type="button"
            className={cn("action-btn", intent === "danger" && "action-btn--danger", className)}
            disabled={disabled}
            onClick={onClick}
            aria-label={ariaLabel}
        >
            {loading ? <Spinner size={20} /> : <Icon icon={icon} size={20} />}
        </button>
    );
}

export default memo(RightSidebar);

function RightSidebar() {
    const {
        refreshVault,
        encryptionStatus,
        vaultStatusError,
        appSettings,
        patchAppSettings,
        refreshSettings,
        systemInfo,
    } = useAppState();
    const needsElevation = isPrivilegedWriteBlocked(true, systemInfo?.isAdmin);
    const { productName } = getDisplayBranding(appSettings);

    // The 17-task parallel orchestration was replaced by the universal
    // `full_lockdown` Rust command (see fireSelfDestruct below).
    // The hooks below remain because other sidebar surfaces (the
    // individual quick-action buttons) still use them directly.
    const {
        dismountAllVolumes,
        removeAllRamDisks,
        getAutoEraseSchedules,
        removeAutoEraseSchedule,
        mountVolume,
        verifyVaultDrive,
        getEncryptionPartitions,
        openQuickMountDrive,
        safePastePrepare,
        releaseOrphanedVaultDriveLetters,
    } = useBackend();

    const visibility = useVisibility();
    const { canUse } = useEntitlements();
    const borrowedActive = useBorrowedActive();
    const activeTourStepId = useActiveTourStepId();
    const pendingLockdownEnabled = useLockdownChoicePendingEnabled();
    const lockdownChoiceTourActive = activeTourStepId === "dashboard-tour-lockdown-choice";
    const lockdownEnabled = appSettings?.ideal?.privacy?.selfDestruct?.enabled === true;
    const lockdownVisibleInRail = pendingLockdownEnabled ?? lockdownEnabled;
    const borrowedHidden = appSettings?.app?.borrowedHidden ?? DEFAULT_BORROWED_EXTRAS;
    // Quick actions the user has hidden via Secret Settings ▸ Sidebar actions.
    // An action is also hidden when Borrowed Mode is active and its key is in
    // borrowedHidden (key format: "action:<key>").
    const hiddenActions = new Set([
        ...sidebarHiddenActions(appSettings?.app?.hiddenSidebarActions, appSettings?.app?.showAdvisorAction),
        ...(borrowedActive
            ? borrowedHidden
                .filter(k => k.startsWith("action:"))
                .map(k => k.slice("action:".length))
            : []),
    ]);
    // The final tour step gets a disabled preview in the real footer position
    // while Lockdown is off. If the user opts in, reveal the regular control
    // for the rest of the tour even when a sidebar visibility preference had
    // hidden it; the preference resumes as soon as the tour closes.
    // Policy (HideLockdown / HideShred) outranks the person's own rail choices; an administrator
    // session shows them again.
    const rollout = useRolloutAccess();
    const lockdownAllowedByPolicy = isFeatureShown(rollout, "lockdown");
    const shredAllowedByPolicy = isFeatureShown(rollout, "shred");
    const showLockdownControl = lockdownAllowedByPolicy && lockdownVisibleInRail && (!hiddenActions.has("lockdown") || lockdownChoiceTourActive);
    const showLockdownImpression = lockdownAllowedByPolicy && lockdownChoiceTourActive && !lockdownVisibleInRail;
    // Do not wait for the delayed dependency/vault probes before making the
    // emergency control available. Both backend operations are idempotent and
    // report an empty/not-installed state safely, while the old probe-derived
    // gate left a usable Dismount action disabled for up to a couple of minutes.
    const dismountAvailable = true;

    const [loadingAction, setLoadingAction] = useState<string | null>(null);
    const dismountOperation = useRef(false);
    // Manual Lockdown/Self-Destruct button + 4s abort countdown — restored
    // 2026-06-09 (owner). The button was removed in the redesign; the cascade
    // only fired via hotkey/coercion events. sdCountdownRef lets the
    // event listeners see the live countdown without re-subscribing.
    const [sdCountdown, setSdCountdown] = useState<number | null>(null);
    // Whether to show the full-screen countdown POPUP. True only when the
    // lockdown was armed from the right-sidebar CLICK; hotkey-armed countdowns
    // run silently with just the on-rail label (owner request).
    const [sdPopup, setSdPopup] = useState(false);
    const sdIntervalRef = useRef<ReturnType<typeof setInterval> | null>(null);
    const sdCountdownRef = useRef<number | null>(null);
    const sdRustOwnedRef = useRef(false);
    // true when the active countdown was armed by hotkey or coercion — no audio.
    const sdSilentRef = useRef<boolean>(false);
    const [scrubDialogOpen, setScrubDialogOpen] = useState(false);
    // ── Quick Mount ──────────────────────────────────────────────────────────
    const [qmOpen, setQmOpen] = useState(false);
    const [qmSelectedIdx, setQmSelectedIdx] = useState(0);
    const [qmPassword, setQmPassword] = useState('');
    const [qmMountingIdx, setQmMountingIdx] = useState<number | null>(null);
    // null = mount view; object = editing/adding a slot
    const [qmEditing, setQmEditing] = useState<{ idx: number | 'new'; path: string; letter: string; targetType: 'file' | 'partition' } | null>(null);
    const [qmPartitions, setQmPartitions] = useState<EncryptionPartition[]>([]);
    const [qmPartitionsLoading, setQmPartitionsLoading] = useState(false);
    const [qmSaving, setQmSaving] = useState(false);
    const qmOperation = useRef(false);
    const [qmFeedback, setQmFeedbackMessage] = useState('');
    const [qmFeedbackTone, setQmFeedbackTone] = useState<VaultNoticeTone>('error');
    const setQmFeedback = useCallback((message: string, tone: VaultNoticeTone = 'error') => {
        setQmFeedbackMessage(message);
        setQmFeedbackTone(tone);
    }, []);
    const [qmMountedTarget, setQmMountedTarget] = useState<QuickMountExplorerTarget | null>(null);
    const [qmExplorerOpening, setQmExplorerOpening] = useState(false);
    const qmExplorerInFlight = useRef(false);
    const qmReturnFocus = useRef<HTMLElement | null>(null);
    const explorerPreference = useQuickMountExplorerPreference();
    const { letters: qmAvailableLetters, loading: qmLettersLoading, refresh: refreshDriveLetters } = useVaultDriveLetters(false, false);
    const [dismountFailure, setDismountFailure] = useState('');
    // Fleet Vaults never use this user-settings list: the secure service owns
    // the caller-filtered projection and takes only an opaque entry id on mount.
    const [fleetVaults, setFleetVaults] = useState<FleetQuickMountEntry[]>([]);
    const [fleetVaultsLoading, setFleetVaultsLoading] = useState(false);
    const [fleetVaultEntryId, setFleetVaultEntryId] = useState('');
    const [fleetVaultPassword, setFleetVaultPassword] = useState('');
    const [fleetVaultMounting, setFleetVaultMounting] = useState(false);
    const qmBusy = qmSaving || qmMountingIdx !== null || fleetVaultMounting || qmExplorerOpening || explorerPreference.saving;
    const { listAuthorizedEntries, mountEntry: mountFleetVaultEntry, unmountEntry: unmountFleetVaultEntry } = useVaultAccess<unknown, unknown>();
    const fleetVaultNeedsCleanup = fleetVaults.find(entry => entry.entry_id === fleetVaultEntryId)?.mount_state === 'failed';
    const selectedFleetDrive = fleetVaults.find(entry => entry.entry_id === fleetVaultEntryId)?.drive_letter;
    const fleetExplorerTarget = !vaultStatusError && selectedFleetDrive
        ? quickMountExplorerTargetForDrive(encryptionStatus, selectedFleetDrive) : null;
    type QmSlot = QuickMountSlot;
    // useMemo so the array identity is stable across renders — otherwise the
    // `?? []` fallback minted a fresh [] every render, churning the deps of
    // every useCallback below that closes over it.
    const quickMountSlots: QmSlot[] = useMemo(
        () => appSettings?.app?.vault?.quickMountSlots ?? [],
        [appSettings?.app?.vault?.quickMountSlots],
    );
    const { actions: vaultFileActions, dialogs: vaultFileDialogs } = useVaultFileActions();
    const qmSelectedSlot = quickMountSlots[qmSelectedIdx];
    // Both actions work on a dismounted vault file, never a partition.
    const qmFileActions = qmSelectedSlot && qmSelectedSlot.targetType !== 'partition'
        ? rowVaultFileActions(vaultFileActions, Boolean(encryptionStatus?.volumes?.some(volume => volume.path && vaultPathKey(volume.path) === vaultPathKey(qmSelectedSlot.filePath))))
        : null;

    const [fleetVaultsUnavailable, setFleetVaultsUnavailable] = useState(false);
    const fleetVaultRefresh = useMemo(() => createVaultStatusRefresh<FleetQuickMountEntry[]>(
        value => {
            const entries = value ?? [];
            setFleetVaults(entries);
            setFleetVaultEntryId(current => entries.some(entry => entry.entry_id === current) ? current : (entries[0]?.entry_id ?? ''));
        },
        setFleetVaultsLoading,
        error => {
            setFleetVaultsUnavailable(error !== null);
            if (error !== null) { setFleetVaults([]); setFleetVaultEntryId(''); }
        },
    ), []);
    const refreshFleetVaults = useCallback((background = false) =>
        fleetVaultRefresh(() => listAuthorizedEntries(), background),
    [fleetVaultRefresh, listAuthorizedEntries]);

    useEffect(() => {
        if (!qmOpen) return;
        void refreshFleetVaults();
        void refreshVault(true);
        const refreshVisible = () => {
            if (document.visibilityState === 'visible') {
                void refreshFleetVaults(true);
                void refreshVault(true, true);
            }
        };
        const timer = window.setInterval(refreshVisible, 20_000);
        window.addEventListener('focus', refreshVisible);
        document.addEventListener('visibilitychange', refreshVisible);
        return () => {
            window.clearInterval(timer);
            window.removeEventListener('focus', refreshVisible);
            document.removeEventListener('visibilitychange', refreshVisible);
        };
    }, [qmOpen, refreshFleetVaults, refreshVault]);

    const refreshQmLetters = useCallback(async () => {
        const letters = await refreshDriveLetters();
        if (!letters) {
            setQmFeedback('Free drive letters could not be checked. Refresh the list before saving or mounting.');
        }
        return letters;
    }, [refreshDriveLetters, setQmFeedback]);

    const qmLetterChoices = selectableDriveLetters(qmAvailableLetters, quickMountSlots
        .filter((_, index) => qmEditing?.idx === 'new' || index !== qmEditing?.idx)
        .map(slot => slot.driveLetter));

    const openQuickMountTarget = useCallback(async (target: QuickMountExplorerTarget, automatic = false) => {
        if (qmExplorerInFlight.current || (!automatic && qmOperation.current)) return;
        qmExplorerInFlight.current = true;
        setQmExplorerOpening(true);
        try {
            await openQuickMountIfEnabled(!automatic || explorerPreference.enabled, target, () => refreshVault(true), verifyVaultDrive, openQuickMountDrive);
        } catch {
            setQmFeedback(explorerPreference.enabled
                ? 'The Vault is mounted, but File Explorer could not be opened safely. Refresh status. To try opening manually, turn off automatic opening.'
                : 'The Vault is mounted, but File Explorer could not be opened safely. Refresh its status and use Open in File Explorer again.', 'info');
        } finally { qmExplorerInFlight.current = false; setQmExplorerOpening(false); }
    }, [refreshVault, verifyVaultDrive, openQuickMountDrive, setQmFeedback, explorerPreference.enabled]);

    const saveExplorerPreference = async (enabled: boolean) => {
        if (qmOperation.current || qmExplorerInFlight.current) return;
        qmOperation.current = true;
        try { await explorerPreference.save(enabled); }
        catch { setQmFeedback('The File Explorer preference could not be confirmed saved. Refresh settings before changing it again.'); }
        finally { qmOperation.current = false; }
    };

    useEffect(() => {
        const refreshAfterFleetVaultSave = () => {
            setQmMountedTarget(null);
            void refreshFleetVaults();
        };
        window.addEventListener(FLEET_VAULTS_CHANGED_EVENT, refreshAfterFleetVaultSave);
        return () => window.removeEventListener(FLEET_VAULTS_CHANGED_EVENT, refreshAfterFleetVaultSave);
    }, [refreshFleetVaults]);

    const handleFleetVaultMount = useCallback(async () => {
        if (!fleetVaultEntryId || !fleetVaultPassword || qmBusy || qmOperation.current || fleetVaultNeedsCleanup) return;
        qmOperation.current = true;
        setFleetVaultMounting(true);
        setQmFeedback('');
        setQmMountedTarget(null);
        try {
            let result = await mountFleetVaultEntry(fleetVaultEntryId, fleetVaultPassword, 'outer');
            if (result.state !== 'mounted' && result.reason === 'engine_drive_letter_unavailable') {
                // A stale global drive-letter reservation (e.g. left by another signed-out
                // Windows account) can block this letter even though it is otherwise free.
                const cleanup = await releaseOrphanedVaultDriveLetters();
                if (cleanup.success) result = await mountFleetVaultEntry(fleetVaultEntryId, fleetVaultPassword, 'outer');
            }
            if (result.state === 'mounted') {
                const confirmed = await refreshFleetVaults();
                if (!confirmed || !vaultMountResultConfirmed(result, confirmed)) throw new Error('vault_mount_readback_unconfirmed');
                showSuccess(vaultMountResultLabel(result), undefined, { kind: 'notification' });
                setFleetVaultPassword('');
                setQmFeedback(vaultMountResultLabel(result), 'success');
                if (result.drive_letter) {
                    const target = quickMountExplorerTargetForDrive(await refreshVault(true), result.drive_letter);
                    setQmMountedTarget(target);
                    if (explorerPreference.enabled) {
                        if (target) await openQuickMountTarget(target, true);
                        else setQmFeedback('The Vault mounted, but its owner-session opening receipt could not be verified. Refresh status or update the WinCommander service before opening it from Quick Mount.', 'info');
                    }
                }
                if (result.sync_warning) {
                    notifyPolicyMountSyncWarning(result);
                }
            } else {
                setQmFeedback(vaultMountResultLabel(result));
                showError(vaultMountResultLabel(result), undefined, { kind: 'notification' });
                if (result.reason === 'already_mounted') await refreshFleetVaults();
            }
        } catch (error) {
            const message = vaultOperationError(error);
            setQmFeedback(message);
            showError(message, undefined, { kind: 'notification' });
        } finally {
            setFleetVaultPassword('');
            setFleetVaultMounting(false);
            qmOperation.current = false;
        }
    }, [fleetVaultEntryId, qmBusy, fleetVaultNeedsCleanup, fleetVaultPassword, mountFleetVaultEntry, releaseOrphanedVaultDriveLetters, refreshFleetVaults, refreshVault, setQmFeedback, explorerPreference.enabled, openQuickMountTarget]);

    const handleFleetVaultCleanup = useCallback(async () => {
        if (!fleetVaultEntryId || qmBusy || qmOperation.current) return;
        qmOperation.current = true;
        setFleetVaultMounting(true);
        setQmMountedTarget(null);
        try {
            const result = await unmountFleetVaultEntry(fleetVaultEntryId);
            setQmFeedback(vaultMountResultLabel(result), result.state === 'unmounted' ? 'success' : 'error');
        } catch (error) {
            setQmFeedback(vaultOperationError(error, 'dismount'));
        } finally {
            await Promise.allSettled([refreshFleetVaults(), refreshVault(true)]);
            setFleetVaultMounting(false);
            qmOperation.current = false;
        }
    }, [fleetVaultEntryId, qmBusy, unmountFleetVaultEntry, refreshFleetVaults, refreshVault, setQmFeedback]);

    const nextFreeLetter = useCallback((excludeIdx?: number) => {
        const taken = new Set(
            quickMountSlots
                .filter((_, i) => i !== excludeIdx)
                .map(s => s.driveLetter.toUpperCase())
        );
        return qmAvailableLetters.find(l => !taken.has(l)) ?? '';
    }, [quickMountSlots, qmAvailableLetters]);

    const handleQmOpen = useCallback(() => {
        qmReturnFocus.current = document.activeElement instanceof HTMLElement ? document.activeElement : null;
        setQmPassword('');
        setFleetVaultPassword('');
        setQmFeedback('');
        setQmMountedTarget(null);
        setQmSelectedIdx(0);
        // A service-owned Fleet Vault is a mount target immediately after its
        // policy is saved.  Do not force the personal-shortcut editor merely
        // because this Windows account has no local Quick Mount slots.
        setQmEditing(null);
        setQmOpen(true);
    }, [setQmFeedback]);

    const patchQmSlots = useCallback(async (expected: QmSlot | null, replacement: QmSlot | null) => {
        setQmSaving(true);
        try {
            await invoke<AppSettings>("get_settings", { refreshPersonal: true });
            await refreshSettings();
            let next: QmSlot[] = [];
            await patchAppSettings(latest => {
                next = changeQuickMountSlot(latest?.app?.vault?.quickMountSlots ?? [], expected, replacement);
                return { app: { vault: { quickMountSlots: next } } };
            });
            const readback = await invoke<AppSettings>("get_settings", { refreshPersonal: true });
            const slots = readback.app.vault.quickMountSlots ?? [];
            if (slots.length !== next.length || slots.some((slot, index) => slot.filePath !== next[index].filePath || slot.driveLetter !== next[index].driveLetter)) {
                setQmFeedback('The shortcut was saved, but the saved list changed before readback. Refresh Quick Mount before making another change.');
                return false;
            }
            await refreshSettings();
            if (!await refreshQmLetters()) {
                setQmFeedback('The shortcut was saved, but current Windows drive availability could not be verified. Refresh free letters before mounting or saving again.');
                return false;
            }
            return true;
        } catch {
            setQmFeedback('The shortcut could not be saved. Your changes are still here; try saving again.');
            showError('The Quick Mount shortcut could not be saved.');
            return false;
        }
        finally { setQmSaving(false); }
    }, [patchAppSettings, refreshSettings, refreshQmLetters, setQmFeedback]);

    const handleQmSaveSlot = useCallback(async () => {
        if (!qmEditing || qmOperation.current) return;
        qmOperation.current = true;
        setQmSaving(true);
        try {
        const path = qmEditing.path.trim();
        const letter = qmEditing.letter.trim().toUpperCase().slice(0, 1);
        if (!path || !letter) return;
        setQmFeedback('');
        const available = await refreshQmLetters();
        if (!available) return;
        if (!available.includes(letter)) {
            setQmFeedback(`Drive ${letter}: is in use or reserved. Select a free letter from the list.`);
            return;
        }
        // Block duplicate drive letters across slots
        const clash = quickMountSlots.some((s, i) =>
            s.driveLetter.toUpperCase() === letter &&
            (qmEditing.idx === 'new' || i !== (qmEditing.idx as number))
        );
        if (clash) {
            setQmFeedback(`Drive ${letter}: is already used by another shortcut. Pick a different letter.`);
            showError(`Drive ${letter}: is already used by another vault. Pick a different letter.`);
            return;
        }
        const saved: QmSlot = { filePath: path, driveLetter: letter, targetType: qmEditing.targetType };
        const expected = qmEditing.idx === 'new' ? null : quickMountSlots[qmEditing.idx];
        if (await patchQmSlots(expected, saved)) setQmEditing(null);
        } finally { qmOperation.current = false; setQmSaving(false); }
    }, [qmEditing, quickMountSlots, patchQmSlots, refreshQmLetters, setQmFeedback]);

    const loadQmPartitions = useCallback(async () => {
        setQmPartitionsLoading(true);
        try {
            const result = await getEncryptionPartitions();
            if (result?.success) setQmPartitions(result.data?.partitions ?? []);
            else showError(result?.error || 'Could not find encrypted partitions.');
        } catch { showError('Could not find encrypted partitions.'); }
        finally { setQmPartitionsLoading(false); }
    }, [getEncryptionPartitions]);

    const handleQmRemoveSlot = useCallback(async (idx: number) => {
        if (qmOperation.current || !quickMountSlots[idx]) return;
        qmOperation.current = true;
        try {
            if (await patchQmSlots(quickMountSlots[idx], null)) setQmSelectedIdx(0);
        } finally { qmOperation.current = false; }
    }, [quickMountSlots, patchQmSlots]);

    const handleQmMount = useCallback(async () => {
        const slot = quickMountSlots[qmSelectedIdx];
        if (!slot || !qmPassword || qmOperation.current || explorerPreference.saving || qmExplorerInFlight.current) return;
        qmOperation.current = true;
        setQmMountingIdx(qmSelectedIdx);
        setQmFeedback('');
        setQmMountedTarget(null);
        try {
            const status = await refreshVault(true);
            const existing = status?.volumes?.find(volume => volume.accessible !== false && volume.path?.toLowerCase() === slot.filePath.toLowerCase());
            if (existing) {
                setQmFeedback(`This container is already mounted at ${existing.letter}.`, 'info');
                setQmMountedTarget(quickMountExplorerTarget(status, null, existing.letter, slot.filePath, existing.internalDrive));
                return;
            }
            const available = await refreshQmLetters();
            if (!available) return;
            if (!available.includes(slot.driveLetter.toUpperCase())) throw new Error('Drive letter is in use or reserved');
            const r = await mountVolume({
              volumePath: slot.filePath,
              driveLetter: slot.driveLetter,
              volumeKind: "standard",
              volumeRole: "standard",
              password: qmPassword,
              // The shortcut is an ordinary personal mount, so it must retain
              // the same read/write capability the user expects in Explorer.
              // Hidden-volume protection is not enabled for this flow.
              readOnly: false,
              protectHidden: false,
              scope: "machine",
              hardenAcl: true,
            });
            if (r?.success && r.data?.scope === "machine") {
                await verifyVaultDrive(r.data.drive);
                const refreshed = await refreshVault(true);
                const observationError = confirmedMountObservationError(r.data, refreshed);
                if (observationError) {
                    const message = vaultOperationError(observationError);
                    setQmFeedback(message);
                    showError(message, undefined, { kind: "notification" });
                    return;
                }
                showSuccess(`Volume mounted as ${r.data.drive}`);
                setQmFeedback(`Volume mounted as ${r.data.drive}.`, 'success');
                const target = quickMountExplorerTarget(refreshed, null, r.data.drive, slot.filePath, r.data.internalDrive);
                setQmMountedTarget(target);
                setQmPassword('');
                if (explorerPreference.enabled) {
                    if (target) await openQuickMountTarget(target, true);
                    else setQmFeedback('The Vault mounted, but its owner-session opening receipt could not be verified. Update the WinCommander service before opening it from Quick Mount.', 'info');
                }
                if (r.data.syncWarning) {
                    notifyPersonalMountSyncWarning(r);
                }
            } else {
                // Operational mount result → Notifications tab, not System Alerts.
                const message = vaultOperationError(r?.error || (r?.success
                    ? 'Machine-wide mounting was not confirmed. Update both WinCommander and Pro before retrying.'
                    : 'Mount failed'));
                setQmFeedback(message);
                showError(message, undefined, { kind: "notification" });
            }
        } catch (e) {
            const message = vaultOperationError(e);
            setQmFeedback(message);
            showError(message, undefined, { kind: "notification" });
        } finally {
            setQmPassword('');
            setQmMountingIdx(null);
            qmOperation.current = false;
        }
    }, [quickMountSlots, qmSelectedIdx, qmPassword, mountVolume, refreshVault, verifyVaultDrive, refreshQmLetters, setQmFeedback, explorerPreference.enabled, explorerPreference.saving, openQuickMountTarget]);

    // Safe Paste requests are kept in a native queue until this listener drains
    // them. Tauri events alone can be emitted before this effect subscribes on
    // a cold or hidden launch, silently dropping the scrub workflow.
    useEffect(() => {
        let unlisten: (() => void) | undefined;
        let draining = false;
        let drainRequested = false;

        const processRequest = async (paths: string[]) => {
            const dest = paths[0];
            if (!dest) return;
            try {
                const res = await safePastePrepare(dest);
                if (res.skipped.length > 0) {
                    const names = res.skipped.slice(0, 3).map((sk) => `${sk.name} (${sk.reason})`).join(", ");
                    const more = res.skipped.length > 3 ? ` +${res.skipped.length - 3} more` : "";
                    // Operational Safe Paste result → Notifications tab.
                    showError(`Safe Paste skipped ${res.skipped.length}: ${names}${more}`, undefined, { kind: "notification" });
                }
                if (res.copied.length === 0) {
                    if (res.sourceCount === 0) showError("Nothing to Safe Paste — use Safe Copy first.", undefined, { kind: "notification" });
                    return;
                }
                const noun = `${res.copied.length} item${res.copied.length !== 1 ? "s" : ""}`;
                showSuccess(`Safe-pasted ${noun} after metadata scrub`);
            } catch (err) {
                const msg = err instanceof Error ? err.message : String(err);
                // require_paid surfaces here for Free users — honest upsell.
                showError(`Safe Paste: ${msg}`, undefined, { kind: "notification" });
            }
        };

        const drainRequests = async () => {
            if (draining) {
                drainRequested = true;
                return;
            }
            draining = true;
            try {
                do {
                    drainRequested = false;
                    const requests = await invoke<string[][]>('take_safe_paste_requests');
                    for (const paths of requests) await processRequest(paths);
                } while (drainRequested);
            } finally {
                draining = false;
            }
        };

        listen('safe-paste-requested', () => {
            void drainRequests();
        }).then((u) => {
            unlisten = u;
            // A context-menu launch can queue before React finishes mounting.
            // Drain once after subscription so that wake-up event isn't needed
            // for cold-start reliability.
            void drainRequests();
        });
        return () => {
            unlisten?.();
        };
    }, [safePastePrepare]);

    // Resolve which steps are enabled per the user's config in
    // privacy.selfDestruct. Sparse override map; missing keys fall
    // back to the step's defaultEnabled. Same resolution as the Rust
    // orchestrator — the two sides MUST agree on which rows render.
    const sdConfig = appSettings?.ideal?.privacy?.selfDestruct;
    const sdShutdownSystem = sdConfig?.shutdownSystem ?? false;

    // Fire the universal Rust orchestrator and drive the operation
    // overlay from `lockdown-step` events. The orchestrator reads its
    // own configuration from settings — no args. Per-step Promises
    // resolve when the matching `done` event arrives; failures from
    // Rust (paid command unauthorised, Pro not installed, etc.) come
    // through with `ok: false` so the overlay shows them as errored
    // rather than silently swallowing them.
    const fireSelfDestruct = useCallback(async () => {
        if (needsElevation) { showError(MACHINE_SCOPE_ELEVATION_MESSAGE); return; }
        setLoadingAction('selfDestruct');

        let capabilityToken: string;
        try {
            capabilityToken = await requestDestructiveCapability({ command: "full_lockdown" });
        } catch (err) {
            showError(`Lockdown cancelled: ${String(err)}`);
            setLoadingAction(null);
            return;
        }

        // When the user has opted to hide the destruction sequence overlay,
        // skip the deferred/listener setup and fire the cascade silently.
        if (appSettings?.app?.hideDestructionSequence === true) {
            try {
                await invoke('full_lockdown', { capabilityToken });
            } catch (err) {
                showError(`Lockdown failed: ${displayEraseDetail(String(err))}`);
            } finally {
                setLoadingAction(null);
            }
            return;
        }

        // Build the row list from the current settings snapshot. This
        // is the same resolution the Rust side uses, so the row count
        // matches the events we'll receive. include_app is rendered
        // as a row only if enabled — the Rust side emits the
        // "Uninstall WinCommander" event before exiting the process.
        const userSteps = sdConfig?.steps;
        const enabledDefs = DESTRUCT_STEPS.filter((d) => isStepEnabled(d, userSteps));
        const includeAppEnabled = enabledDefs.some((d) => d.id === 'include_app');

        type Deferred = {
            promise: Promise<void>;
            resolve: () => void;
            reject: (err: Error) => void;
        };
        const deferreds = new Map<string, Deferred>();
        for (const def of enabledDefs) {
            let resolve: () => void = () => { };
            let reject: (err: Error) => void = () => { };
            const promise = new Promise<void>((res, rej) => {
                resolve = res;
                reject = rej;
            });
            deferreds.set(def.label, { promise, resolve, reject });
        }
        let removeSchedulesDeferred: Deferred | null = null;
        // Reserve a row for removing auto-erase schedules when enabled.
        if (enabledDefs.some(d => d.id === 'remove_schedules')) {
            let resolve: () => void = () => { };
            let reject: (err: Error) => void = () => { };
            const promise = new Promise<void>((res, rej) => { resolve = res; reject = rej; });
            removeSchedulesDeferred = { promise, resolve, reject };
            deferreds.set('Auto-clean Schedules', removeSchedulesDeferred);
        }
        // Standalone "System Shutdown" row when app removal is OFF
        // but shutdown is ON — Rust emits this label in that path.
        if (!includeAppEnabled && sdShutdownSystem) {
            let resolve: () => void = () => { };
            let reject: (err: Error) => void = () => { };
            const promise = new Promise<void>((res, rej) => {
                resolve = res;
                reject = rej;
            });
            deferreds.set('System Shutdown', { promise, resolve, reject });
        }

        const unlistenPromise = listen<{
            label: string;
            status: string;
            ok: boolean;
            error: string | null;
        }>('lockdown-step', (event) => {
            const { label, status, ok, error } = event.payload ?? ({} as any);
            if (status !== 'done') return;
            const def = deferreds.get(label);
            if (!def) return;
            if (ok) {
                def.resolve();
            } else {
                def.reject(new Error(displayEraseDetail(error || 'failed')));
            }
        });

        // Translate internal Rust event-key labels to branded display labels.
        // deferreds stays keyed on the raw Rust labels so event matching works.
        const toDisplayLabel = (key: string) =>
            key === 'Uninstall WinCommander' ? `Uninstall ${productName}` : key;

        const tasks: { label: string; fn: () => Promise<{ success: boolean; data: any }> }[] =
            Array.from(deferreds.entries()).map(([key, def]) => ({
                label: toDisplayLabel(key),
                fn: async () => {
                    await def.promise; // throws on failure → step shows as error
                    return { success: true, data: undefined };
                },
            }));

        // The include_app step exits the app via a detached PowerShell
        // before the frontend gets to mark it complete. The Rust side
        // pre-emits a `done` event for the row so the overlay's
        // promise resolves before the process exits — but as a
        // belt-and-braces guard, give the overlay a 6s ceiling on
        // that final row too.
        if (includeAppEnabled) {
            const def = deferreds.get('Uninstall WinCommander');
            if (def) {
                Promise.race([
                    def.promise,
                    new Promise<void>((res) => setTimeout(res, 6000)),
                ]).then(() => def.resolve()).catch(() => { /* already settled */ });
            }
        }

        // Kick off removal of auto-erase schedules (frontend-driven row).
        if (removeSchedulesDeferred) {
            const def = removeSchedulesDeferred;
            (async () => {
                try {
                    const res = await getAutoEraseSchedules();
                    if (!res || !res.success || !res.data) {
                        // Nothing to remove or failed to list — resolve to avoid blocking
                        def.resolve();
                        return;
                    }
                    const schedules = res.data.schedules || [];
                    if (schedules.length === 0) {
                        def.resolve();
                        return;
                    }
                    const failures: string[] = [];
                    await Promise.all(schedules.map(async (s: any) => {
                        try {
                            const r = await removeAutoEraseSchedule(s.categoryId);
                            if (!r || !r.success) {
                                failures.push(`${s.categoryId}: ${r?.error || 'remove failed'}`);
                            }
                        } catch (err) {
                            failures.push(`${s.categoryId}: ${String(err)}`);
                        }
                    }));
                    invalidateDiskCleanupScheduleStatus();
                    if (failures.length > 0) {
                        def.reject(new Error(failures.join('; ')));
                    } else {
                        def.resolve();
                    }
                } catch (err) {
                    def.reject(new Error(String(err)));
                }
            })();
        }

        // If the user configured "disable auto ramdisk after lockdown", patch
        // settings before firing so the next launch won't recreate it.
        const ramdiskCfg = appSettings?.app?.vault?.ramdiskAutostart;
        if (ramdiskCfg?.skipAfterLockdown && ramdiskCfg?.enabled) {
            void patchAppSettings({ app: { vault: { ramdiskAutostart: { ...ramdiskCfg, enabled: false } } } } as any).catch(reportSettingsWriteFailure);
        }

        // Kick off the universal destruct. Don't await — the include_app
        // path exits the app and would block the overlay's completion
        // handler.
        invoke('full_lockdown', { capabilityToken }).catch((err) => {
            // Surface the actual reason so the user knows WHY nothing
            // happened. Most common rejection causes:
            //   - Pro entitlement missing (require_paid gate)
            //   - Cleanup module disabled
            //   - Pro binary not installed
            // Without this toast, the row-rejection path below makes
            // every step error in red but the user has no clue why.
            const reason = displayEraseDetail(String(err));
            showError(`Lockdown failed: ${reason}`);
            const e = new Error(reason);
            deferreds.forEach((d) => d.reject(e));
        });

        runOperation(
            'PURGING SYSTEM',
            tasks,
            // mode:'parallel' — sidecar.rs now keeps a pool of Pro
            // sessions (POOL_CAPACITY=4), so up to 4 paid commands
            // execute genuinely concurrently. Phase 1 of the cascade
            // fans out via futures::join_all and the IPC layer no
            // longer serialises them onto a single pipe. The overlay
            // lighting all rows 'running' at once now reflects real
            // execution rather than the previous facade.
            //
            // System Cleaner still bypasses Pro IPC entirely
            // (run_bleachbit_clean is a Rust-native helper) so it
            // also runs in parallel with the paid pool — same as
            // before, just no longer the lone exception.
            { doneTitle: 'PURGE COMPLETE', mode: 'parallel', failFast: false, accent: 'red' }
        ).finally(async () => {
            try {
                const fn = await unlistenPromise;
                fn();
            } catch { /* listener never registered */ }
            setLoadingAction(null);
        });
    }, [
        getAutoEraseSchedules,
        removeAutoEraseSchedule,
        sdConfig,
        sdShutdownSystem,
        appSettings?.app?.hideDestructionSequence,
        appSettings?.app?.vault?.ramdiskAutostart,
        patchAppSettings,
        productName,
        needsElevation,
    ]);

    const lockdownTimerSeconds = Math.min(
        86400,
        Math.max(3, appSettings?.app?.lockdownTimerSec ?? 4),
    );

    // Lockdown triggers are no longer surfaced as a chrome button/countdown.
    // Trigger paths fire the configured cascade directly and show progress in
    // the operation overlay; editing the routine lives under Cleanup.
    useEffect(() => {
        const unlisten = listen<{ countdownSeconds: number; cancelled: boolean }>('lockdown-trigger', (event) => {
            if (loadingAction === 'selfDestruct') return;
            if (event.payload?.cancelled) {
                if (sdIntervalRef.current) clearInterval(sdIntervalRef.current);
                sdIntervalRef.current = null;
                sdRustOwnedRef.current = false;
                setSdCountdown(null);
                setSdPopup(false);
                return;
            }
            // Hotkey toggle: pressing the hotkey again WHILE counting aborts.
            // Hotkey-armed countdowns are silent — no abort tone either.
            if (sdCountdownRef.current !== null) {
                if (sdIntervalRef.current) clearInterval(sdIntervalRef.current);
                sdIntervalRef.current = null;
                sdRustOwnedRef.current = false;
                setSdCountdown(null);
                setSdPopup(false);
                return;
            }
            sdSilentRef.current = true; // hotkey = no audio
            sdRustOwnedRef.current = true;
            setSdPopup(false);
            setSdCountdown(event.payload?.countdownSeconds ?? lockdownTimerSeconds);
        });
        return () => { unlisten.then(fn => fn()); };
    }, [loadingAction, lockdownTimerSeconds]);

    // Keep the ref in sync so the listeners above read the live countdown.
    useEffect(() => { sdCountdownRef.current = sdCountdown; }, [sdCountdown]);

    // Manual self-destruct: arm the countdown, or abort if already counting.
    const handleSelfDestructClick = () => {
        if (needsElevation) { showError(MACHINE_SCOPE_ELEVATION_MESSAGE); return; }
        if (loadingAction === 'selfDestruct') return;
        if (sdCountdown !== null) {
            if (sdIntervalRef.current) clearInterval(sdIntervalRef.current);
            sdIntervalRef.current = null;
            sdRustOwnedRef.current = false;
            setSdCountdown(null);
            setSdPopup(false);
            lockdownAbort();
            return;
        }
        if (!canUse("paid")) {
            window.dispatchEvent(new CustomEvent("license-gate-open", {
                detail: { tab: "buy", featureLabel: "Lockdown (full system purge)" },
            }));
            return;
        }
        // Clicking the sidebar control shows the countdown popup with audio.
        sdSilentRef.current = false;
        sdRustOwnedRef.current = false;
        setSdPopup(true);
        setSdCountdown(lockdownTimerSeconds);
    };

    // Drive the countdown: tick every second, fire the cascade at 0.
    // Audio is suppressed when sdSilentRef is true (hotkey / coercion triggers).
    useEffect(() => {
        if (sdCountdown === null) return;
        if (sdCountdown === 0) {
            if (!sdSilentRef.current) lockdownFire();
            const rustOwned = sdRustOwnedRef.current;
            sdRustOwnedRef.current = false;
            if (!rustOwned) void fireSelfDestruct();
            setSdCountdown(null);
            setSdPopup(false);
            return;
        }
        if (!sdSilentRef.current) lockdownCountdownBeep(sdCountdown);
        sdIntervalRef.current = setInterval(() => {
            setSdCountdown(prev => (prev !== null ? prev - 1 : null));
        }, 1000);
        return () => { if (sdIntervalRef.current) clearInterval(sdIntervalRef.current); };
    }, [sdCountdown, fireSelfDestruct]);

    const handleAction = useCallback(async (action: string, handler: () => Promise<any>) => {
        if (action === "dismount") {
            if (dismountOperation.current) return;
            dismountOperation.current = true;
        }
        setLoadingAction(action);
        if (action === "dismount") setDismountFailure('');
        try {
            const receipt = await handler();
            if (action === "dismount") {
                const [observed] = await Promise.all([refreshVault(true), refreshFleetVaults()]);
                showSuccess(confirmedBulkDismountMessage(receipt, observed));
                return;
            }
            showSuccess(ACTION_LABELS[action] || "Action completed");
        } catch (err) {
            if (action === "dismount") {
                const message = vaultOperationError(err, 'dismount');
                setDismountFailure(message);
                showError(message);
                await Promise.all([refreshVault(true), refreshFleetVaults()]);
                return;
            }
            const msg = err instanceof Error ? err.message : String(err);
            showError(`Failed: ${msg}`);
        } finally {
            if (action === "dismount") dismountOperation.current = false;
            setLoadingAction(null);
        }
    }, [refreshVault, refreshFleetVaults]);

    const handleDismountClick = useCallback(() => {
        if (!canUse("paid")) {
            window.dispatchEvent(
                new CustomEvent("license-gate-open", {
                    detail: { tab: "buy", featureLabel: "Dismount Encrypted Volumes" },
                })
            );
            return;
        }
        // Sidebar action — dismount permitted targets in one tap. The in-panel
        // VolumeActionsMenu / RamDisksSection still expose per-row eject for
        // selective dismounts.
        void handleAction("dismount", async () => {
            // Always ask both engines. Their availability probes are deliberately
            // staggered during startup, so using them as a precondition makes a
            // real mounted volume impossible to dismount until those probes finish.
            const [encrypted, ram] = await Promise.all([
                dismountAllVolumes(true),
                removeAllRamDisks(),
            ]);
            if (!encrypted?.success) {
                throw new Error(encrypted?.error || "Failed to force-dismount encrypted volumes.");
            }
            const ramData = ram?.data as { status?: string; error?: string } | undefined;
            const ramError = String(ram?.error ?? ramData?.error ?? "");
            if (!ram?.success && !/not installed|no ram disks|none found/i.test(ramError)) {
                throw new Error(ramError || "Failed to dismount RAM disks.");
            }
            if (ramData?.status === "error" && !/not installed|no ram disks|none found/i.test(String(ramData.error ?? ""))) {
                throw new Error(ramData.error || "Failed to dismount RAM disks.");
            }
            return encrypted.data;
        });
    }, [canUse, dismountAllVolumes, handleAction, removeAllRamDisks]);

    // The tray action intentionally routes through this same handler instead
    // of maintaining a second native dismount implementation. This keeps the
    // entitlement gate, real backend calls, toast/error state, and vault refresh
    // identical whether the user clicks the sidebar or the tray icon.
    useEffect(() => {
        let unlisten: (() => void) | undefined;
        let disposed = false;
        void listen("tray-dismount-all-requested", () => {
            if (loadingAction !== "dismount") handleDismountClick();
        }).then((dispose) => {
            if (disposed) dispose();
            else unlisten = dispose;
        });
        return () => {
            disposed = true;
            unlisten?.();
        };
    }, [loadingAction, handleDismountClick]);


    const handleOpenShredder = () => {
        // Windows' native picker can't mix files and folders in one
        // selection, so we skip the OS picker and open the in-app shred
        // dialog directly. The dialog's own Add files / Add folder
        // buttons let the user build a mixed target list.
        window.dispatchEvent(new CustomEvent("open-shred-dialog"));
    };

    return (
        <>
            <div className="right-sidebar">

                <div className="quick-actions-list">

                    {/* PANIC DISMOUNT — single combined action: dismounts both
                        encrypted volumes AND RAM disks in one tap (owner
                        request: keep the sidebar as a single emergency control,
                        per-kind eject lives inside the Secure Storage panel
                        itself). Disables when neither engine is installed.
                        Borrow-mode visibility follows the Secret Settings table:
                        hidden by default (DEFAULT_BORROWED_EXTRAS lists it), but a
                        user who sets it to "No" can keep it reachable. The
                        hiddenActions set already encodes that borrow logic — a
                        blanket !borrowedActive gate here would override the
                        per-action setting and is the bug this replaced. */}
                    {!hiddenActions.has("dismount") && (
                    <div
                        className={`action-item ${!dismountAvailable ? 'action-item--disabled' : ''}`}
                        data-tip="Emergency Dismount Volumes + RAM Disks"
                        data-tip-intent="danger"
                    >
                        <ActionBtn
                            className="action-btn dismount-btn"
                            icon="eject"
                            intent="danger"
                            minimal
                            large
                            loading={loadingAction === "dismount"}
                            disabled={!dismountAvailable}
                            onClick={dismountAvailable ? handleDismountClick : undefined}
                            ariaLabel="Emergency dismount volumes and RAM disks"
                        />
                        <span className="action-label dismount-label">Dismount</span>
                    </div>
                    )}

                    {/* QUICK MOUNT — password-only mount shortcut for saved vaults */}
                    {!borrowedActive && !hiddenActions.has("quickMount") && (
                    <div
                        className="action-item"
                        data-tip={quickMountSlots.length > 0
                            ? `Quick Mount (${quickMountSlots.length} vault${quickMountSlots.length > 1 ? 's' : ''} configured)`
                            : "Quick Mount — add a vault shortcut"}
                    >
                        <ActionBtn
                            className="action-btn"
                            icon="unlock"
                            minimal
                            large
                            loading={qmMountingIdx !== null}
                            onClick={handleQmOpen}
                            ariaLabel="Quick mount encrypted volume"
                        />
                        <span className="action-label">Mount</span>
                    </div>
                    )}

                    {!hiddenActions.has("ai-advisor") && (
                        <div className="action-item" data-tip="AI Security Advisor">
                            <ActionBtn
                                className="action-btn"
                                icon="lightbulb"
                                minimal
                                large
                                onClick={() => window.dispatchEvent(new CustomEvent("navigate-panel", { detail: "advisor" }))}
                                ariaLabel="Open AI Security Advisor"
                            />
                            <span className="action-label">Advisor</span>
                        </div>
                    )}

                    {!hiddenActions.has("search") && (
                        <div className="action-item" data-tip="Instant file search">
                            <ActionBtn
                                className="action-btn"
                                icon="search"
                                minimal
                                large
                                onClick={() => window.dispatchEvent(new CustomEvent("navigate-panel", { detail: "search-files" }))}
                                ariaLabel="Open instant file search"
                            />
                            <span className="action-label">Search</span>
                        </div>
                    )}

                    {/* (Removed) Laptop erase helper — per request */}



                    {/* SECURE SHREDDER — shown unless hidden via Secret Settings.
                        Opens the shred dialog which accepts files AND folders,
                        single or multiple. Borrow-mode visibility follows the
                        Secret Settings table (hidden by default). */}
                    {shredAllowedByPolicy && !hiddenActions.has("delete") && (
                    <div className="action-item" data-tip="Secure file/folder deletion">
                        <ActionBtn
                            className="action-btn"
                            icon="trash"
                            minimal
                            large
                            loading={loadingAction === "shredder"}
                            onClick={handleOpenShredder}
                            ariaLabel="Open secure file and folder deletion"
                        />
                        <span className="action-label">Delete</span>
                    </div>
                    )}

                    {/* SHARE SAFELY — metadata scrubber.
                        Gated by the Privacy Clean surface (NOT investigator).
                        Stripping EXIF / PDF / Office metadata before sharing is
                        a Privacy Clean hygiene task, not evidence collection.
                        Borrow-mode visibility follows the Secret Settings table
                        (hidden by default). */}
                    {visibility.isVisible({ capability: ["privacy"] }) && !hiddenActions.has("scrubMeta") && (
                        <div className="action-item" data-tour="right-sidebar-scrub" data-tip="Strip EXIF / PDF / Office metadata before sharing">
                            <ActionBtn
                                className="action-btn"
                                icon="eraser"
                                minimal
                                large
                                onClick={() => setScrubDialogOpen(true)}
                                ariaLabel="Open metadata scrubber"
                            />
                            <span className="action-label">Scrub Meta</span>
                        </div>
                    )}

                </div>

                {/* LOCKDOWN — pinned to the bottom-right corner, separated from the
                    main action group (owner request). Arms a 4s abort countdown,
                    then fires the configured cascade (same fireSelfDestruct as
                    hotkey/coercion). Click again during the countdown to
                    abort. Execution is paid-gated. Borrow-mode visibility follows
                    the Secret Settings table (hidden by default). Hidden entirely
                    when self-destruct is not opted in (appSettings null = decoy
                    mode → treat as not-enabled). */}
                {(showLockdownControl || showLockdownImpression) && (
                <div className="sidebar-footer">
                    {showLockdownControl ? (
                        <div
                            className="action-item"
                            data-tour="right-sidebar-lockdown"
                            onClick={needsElevation || pendingLockdownEnabled !== null ? undefined : handleSelfDestructClick}
                            data-tip={pendingLockdownEnabled !== null ? "Saving Lockdown setting…" : sdCountdown !== null ? "Click again to abort" : "Lockdown — runs your configured steps (edit in Secret Settings → Lockdown)"}
                            data-tip-intent="danger"
                        >
                            <ActionBtn
                                className="action-btn"
                                icon="warning-sign"
                                disabled={needsElevation || pendingLockdownEnabled !== null}
                                intent="danger"
                                minimal
                                large
                                loading={loadingAction === "selfDestruct"}
                                ariaLabel={pendingLockdownEnabled !== null ? "Lockdown setting is being saved" : sdCountdown !== null ? "Abort lockdown countdown" : "Run configured lockdown"}
                            />
                            <span className="action-label">
                                {sdCountdown !== null
                                    ? `ABORT (${sdCountdown})`
                                    : loadingAction === "selfDestruct"
                                        ? "PURGING"
                                        : "Lockdown"}
                            </span>
                            {needsElevation && <span className="text-[10px] text-[var(--warn)]">Requires an administrator</span>}
                        </div>
                    ) : (
                        <div
                            className="action-item action-item--disabled lockdown-tour-impression"
                            data-tour="right-sidebar-lockdown-impression"
                            aria-disabled="true"
                        >
                            <ActionBtn
                                className="action-btn"
                                icon="warning-sign"
                                intent="danger"
                                disabled
                                ariaLabel="Lockdown preview. Turn on Lockdown with the tour switch."
                            />
                            <span className="action-label">Lockdown</span>
                        </div>
                    )}
                </div>
                )}
            </div>

            {scrubDialogOpen && (
                <Suspense fallback={null}>
                    <MetadataScrubberDialog
                        isOpen
                        onClose={() => setScrubDialogOpen(false)}
                    />
                </Suspense>
            )}

            {/* Quick Mount overlay */}
            <Dialog open={Boolean(dismountFailure)} onOpenChange={open => { if (!open) setDismountFailure(''); }}>
                <DialogContent className="vault-dismount-dialog"><DialogHeader><DialogTitle>Dismount needs attention</DialogTitle></DialogHeader><VaultOperationNotice message={dismountFailure} /><button type="button" className="qm-btn qm-btn--primary" onClick={() => setDismountFailure('')}>Close</button></DialogContent>
            </Dialog>
            <Dialog open={qmOpen} onOpenChange={open => {
                if (!open && (qmBusy || qmOperation.current || qmExplorerInFlight.current)) return;
                setQmOpen(open);
                if (!open) setQmEditing(null);
            }}>
                    <DialogContent className="qm-dialog" aria-busy={qmBusy}
                        onEscapeKeyDown={event => { if (qmBusy || qmOperation.current) event.preventDefault(); }}
                        onInteractOutside={event => { if (qmBusy || qmOperation.current) event.preventDefault(); }}
                        onCloseAutoFocus={event => { event.preventDefault(); qmReturnFocus.current?.focus(); }}>
                        <DialogTitle className="sr-only">Quick Mount</DialogTitle>
                        <DialogDescription className="sr-only">Mount a saved Vault and choose whether to open File Explorer afterward.</DialogDescription>
                        <VaultOperationNotice message={qmFeedback} tone={qmFeedbackTone} />
                        {qmEditing ? (
                            /* ── Slot editor ── */
                            <>
                                <div className="qm-title-row">
                                    {quickMountSlots.length > 0 && (
                                        <button type="button" className="qm-back-btn"
                                            disabled={qmBusy}
                                            onClick={() => { if (!qmOperation.current) setQmEditing(null); }}>
                                            <Icon icon="arrow-left" size={13} />
                                        </button>
                                    )}
                                    <span className="qm-title">
                                        {qmEditing.idx === 'new' ? 'Add Quick Mount' : 'Edit Quick Mount'}
                                    </span>
                                </div>
                                <div className="qm-field">
                                    <label className="qm-label">Target type</label>
                                    <div className="qm-actions">
                                        <button type="button" className={`qm-btn ${qmEditing.targetType === 'file' ? 'qm-btn--primary' : 'qm-btn--ghost'}`}
                                            disabled={qmBusy}
                                            onClick={() => setQmEditing(ed => ed && ({ ...ed, targetType: 'file', path: '' }))}>Container file</button>
                                        <button type="button" className={`qm-btn ${qmEditing.targetType === 'partition' ? 'qm-btn--primary' : 'qm-btn--ghost'}`}
                                            disabled={qmBusy}
                                            onClick={() => {
                                                setQmEditing(ed => ed && ({ ...ed, targetType: 'partition', path: '' }));
                                                void loadQmPartitions();
                                            }}>Partition / drive</button>
                                    </div>
                                </div>
                                {qmEditing.targetType === 'partition' ? (
                                    <div className="qm-field">
                                        <label className="qm-label" htmlFor="quick-mount-partition">Encrypted partition</label>
                                        {qmPartitionsLoading ? <span className="qm-hint">Finding mountable partitions…</span> : (
                                            <select id="quick-mount-partition" className="qm-select" value={qmEditing.path}
                                                disabled={qmBusy}
                                                onChange={(e) => setQmEditing(ed => ed && ({ ...ed, path: e.target.value }))}>
                                                <option value="">Select a partition</option>
                                                {qmPartitions.map((partition) => (
                                                    <option key={partition.devicePath} value={partition.devicePath}>
                                                        {partition.model} · Disk {partition.diskNumber}, Part {partition.partitionNumber} · {partition.size}{partition.driveLetter ? ` · ${partition.driveLetter}:` : ''}
                                                    </option>
                                                ))}
                                            </select>
                                        )}
                                        {!qmPartitionsLoading && qmPartitions.length === 0 && <span className="qm-hint">No mountable encrypted partitions found.</span>}
                                    </div>
                                ) : (
                                <div className="qm-field">
                                    <label className="qm-label" htmlFor="quick-mount-file-path">File Path</label>
                                    <div className="qm-path-row">
                                        <input
                                            id="quick-mount-file-path"
                                            disabled={qmBusy}
                                            className="qm-input"
                                            type="text"
                                            placeholder="C:\path\to\vault.hc"
                                            autoFocus
                                            value={qmEditing.path}
                                            onChange={(e) => setQmEditing(ed => ed && ({ ...ed, path: e.target.value }))}
                                            onKeyDown={(e) => { if (e.key === 'Enter' && !isImeComposing(e.nativeEvent)) handleQmSaveSlot(); }}
                                        />
                                        <button
                                            type="button"
                                            className="qm-browse-btn"
                                            title="Browse for file"
                                            disabled={qmBusy}
                                            onClick={async () => {
                                                try {
                                                    const selected = await openFilePicker({
                                                        multiple: false,
                                                        filters: [{ name: 'Container File', extensions: ['hc', 'tc', '*'] }],
                                                    });
                                                    if (selected && typeof selected === 'string')
                                                        setQmEditing(ed => ed && ({ ...ed, path: selected }));
                                                } catch {}
                                            }}
                                        >
                                            <Icon icon="folder-open" size={14} />
                                        </button>
                                    </div>
                                </div>
                                )}
                                <div className="qm-field">
                                    <label className="qm-label">Drive Letter</label>
                                    <select
                                        className="qm-select"
                                        aria-label="Quick Mount free drive letter"
                                        disabled={qmBusy || qmLettersLoading}
                                        value={qmEditing.letter}
                                        onChange={(e) => setQmEditing(ed => ed && ({ ...ed, letter: e.target.value }))}
                                    >
                                        <option value="" disabled>{qmLettersLoading ? 'Checking free letters…' : 'Select a free drive letter'}</option>
                                        {qmEditing.letter && !qmLetterChoices.includes(qmEditing.letter) && <option value={qmEditing.letter} disabled>{qmEditing.letter}: — {qmLettersLoading ? 'checking' : 'unavailable'}</option>}
                                        {qmLetterChoices.map(letter => <option key={letter} value={letter}>{letter}:</option>)}
                                    </select>
                                    <button type="button" className="qm-btn qm-btn--ghost" disabled={qmBusy || qmLettersLoading} onClick={() => void refreshQmLetters()}>Refresh free letters</button>
                                    {quickMountSlots.filter((_, i) => qmEditing.idx === 'new' || i !== qmEditing.idx).length > 0 && (
                                        <span className="qm-hint">
                                            Already used:{' '}
                                            {quickMountSlots
                                                .filter((_, i) => qmEditing.idx === 'new' || i !== (qmEditing.idx as number))
                                                .map(s => `${s.driveLetter}:`)
                                                .join(', ')}
                                        </span>
                                    )}
                                </div>
                                <div className="qm-actions">
                                    <button type="button" className="qm-btn qm-btn--ghost"
                                        disabled={qmBusy}
                                        onClick={() => { if (!qmOperation.current) quickMountSlots.length > 0 ? setQmEditing(null) : setQmOpen(false); }}>
                                        Cancel
                                    </button>
                                    <button type="button" className="qm-btn qm-btn--primary"
                                        disabled={!qmEditing.path.trim() || !qmLetterChoices.includes(qmEditing.letter) || qmSaving || qmLettersLoading}
                                        onClick={handleQmSaveSlot}>
                                        {qmSaving ? <Spinner size={14} /> : 'Save'}
                                    </button>
                                </div>
                            </>
                        ) : (
                            /* ── Mount view — dropdown + path info + password ── */
                            <>
                                <div className="qm-field qm-explorer-preference">
                                    <Checkbox checked={explorerPreference.enabled} disabled={qmBusy || !appSettings}
                                        ariaLabel="Open File Explorer after Quick Mount"
                                        label="Open File Explorer after Quick Mount"
                                        onChange={event => void saveExplorerPreference(event.target.checked)} />
                                    <span className="qm-hint">Saved for this Windows account until you change it. File Explorer opens only after the Vault is ready.</span>
                                    {explorerPreference.saving && <span className="qm-hint" role="status">Saving preference…</span>}
                                </div>
                                <div className="qm-fleet-vaults">
                                    <div className="qm-title-row">
                                        <span className="qm-title">Saved Fleet Vaults</span>
                                    </div>
                                    {fleetVaultsLoading ? (
                                        <div className="qm-empty">Loading your saved Fleet Vaults…</div>
                                    ) : fleetVaultsUnavailable ? (
                                        <div className="qm-empty" role="status">Vault status could not be checked. Reopen Quick Mount or refresh after the service is available.</div>
                                    ) : fleetVaults.length === 0 ? (
                                        <div className="qm-empty">No Fleet Vault is assigned to this Windows account.</div>
                                    ) : (
                                        <>
                                            <div className="qm-field">
                                                <label className="qm-label" htmlFor="fleet-vault-mount-select">Vault</label>
                                                <div className="qm-select-row">
                                                    <select
                                                        id="fleet-vault-mount-select"
                                                        className="qm-select"
                                                        disabled={qmBusy}
                                                        value={fleetVaultEntryId}
                                                        onChange={(event) => { setFleetVaultEntryId(event.target.value); setFleetVaultPassword(''); setQmFeedback(''); setQmMountedTarget(null); }}
                                                    >
                                                        {fleetVaults.map(entry => <option key={entry.entry_id} value={entry.entry_id}>
                                                            {(entry.drive_letter ?? entry.preferred_letter) ? `${entry.drive_letter ?? entry.preferred_letter}: — ` : ''}{entry.label} — {entry.access === 'write' ? 'Edit / read-write' : 'View / read only'}
                                                        </option>)}
                                                    </select>
                                                    {!explorerPreference.enabled && fleetExplorerTarget && fleetVaults.find(entry => entry.entry_id === fleetVaultEntryId)?.mount_state === 'mounted' && (
                                                        <button type="button" className="qm-btn qm-btn--primary qm-explorer-btn" disabled={qmBusy}
                                                            onClick={() => void openQuickMountTarget(fleetExplorerTarget)}>
                                                            {qmExplorerOpening ? 'Opening File Explorer…' : 'Open File Explorer'}
                                                        </button>
                                                    )}
                                                </div>
                                                <span className="qm-hint">This list is supplied by the Vault service for this Windows account. Container paths are never exposed here.</span>
                                            </div>
                                            {fleetVaults.find(entry => entry.entry_id === fleetVaultEntryId)?.mount_state === 'mounted' && <div role="status" className="qm-hint">
                                                This Vault is already mounted.
                                            </div>}
                                            {fleetVaults.find(entry => entry.entry_id === fleetVaultEntryId)?.mount_state === 'failed' && <div role="status" className="qm-hint">
                                                This Vault needs cleanup or a fresh status check. Choose Retry cleanup to recover this Vault.
                                            </div>}
                                            <div className="qm-field">
                                                <label className="qm-label" htmlFor="fleet-vault-mount-password">Password</label>
                                                <input
                                                    id="fleet-vault-mount-password"
                                                    className="qm-input"
                                                    type="password"
                                                    placeholder="Enter password"
                                                    value={fleetVaultPassword}
                                                    disabled={fleetVaultNeedsCleanup || qmBusy}
                                                    onChange={(event) => setFleetVaultPassword(event.target.value)}
                                                    onKeyDown={(event) => { if (event.key === 'Enter' && !isImeComposing(event.nativeEvent)) void handleFleetVaultMount(); }}
                                                />
                                            </div>
                                            <div className="qm-actions">
                                                <button type="button" className="qm-btn qm-btn--primary"
                                                    disabled={!fleetVaultEntryId || (!fleetVaultNeedsCleanup && !fleetVaultPassword) || qmBusy}
                                                    onClick={() => { void (fleetVaultNeedsCleanup ? handleFleetVaultCleanup() : handleFleetVaultMount()); }}>
                                                    {fleetVaultMounting ? <Spinner size={14} /> : fleetVaultNeedsCleanup ? 'Retry cleanup' : 'Mount inside'}
                                                </button>
                                            </div>
                                        </>
                                    )}
                                </div>
                                <div className="qm-title-row">
                                    <span className="qm-title">Quick Mount</span>
                                    <button type="button" className="qm-add-btn"
                                        disabled={qmBusy}
                                        onClick={() => setQmEditing({ idx: 'new', path: '', letter: nextFreeLetter(), targetType: 'file' })}>
                                        <Icon icon="plus" size={13} /> Add
                                    </button>
                                </div>

                                {quickMountSlots.length === 0 ? (
                                    <div className="qm-empty">
                                        No vaults configured. Click <strong>Add</strong> to set one up.
                                    </div>
                                ) : (
                                    <>
                                        <div className="qm-field">
                                            <label className="qm-label" htmlFor="quick-mount-shortcut">Vault</label>
                                            <div className="qm-select-row">
                                                <select
                                                    id="quick-mount-shortcut"
                                                    className="qm-select"
                                                    value={qmSelectedIdx}
                                                    disabled={qmBusy}
                                                    onChange={(e) => { setQmSelectedIdx(Number(e.target.value)); setQmPassword(''); setQmFeedback(''); setQmMountedTarget(null); }}
                                                >
                                                    {quickMountSlots.map((slot, idx) => {
                                                        const name = slot.targetType === 'partition'
                                                            ? `Partition ${slot.filePath}`
                                                            : slot.filePath.split(/[\\/]/).filter(Boolean).pop() || slot.filePath;
                                                        return (
                                                            <option key={idx} value={idx}>
                                                                {slot.driveLetter}: — {name}
                                                            </option>
                                                        );
                                                    })}
                                                </select>
                                                <button type="button" className="qm-slot-edit-btn" title="Edit"
                                                    disabled={qmBusy}
                                                    onClick={() => {
                                                        const s = quickMountSlots[qmSelectedIdx];
                                                        if (s) {
                                                            const targetType = s.targetType ?? 'file';
                                                            setQmEditing({ idx: qmSelectedIdx, path: s.filePath, letter: s.driveLetter, targetType });
                                                            if (targetType === 'partition') void loadQmPartitions();
                                                        }
                                                    }}>
                                                    <Icon icon="edit" size={12} />
                                                </button>
                                                <button type="button" className="qm-slot-remove-btn" title="Remove"
                                                    disabled={qmBusy}
                                                    onClick={() => handleQmRemoveSlot(qmSelectedIdx)}>
                                                    <Icon icon="cross" size={12} />
                                                </button>
                                                {/* Each action closes Quick Mount first so the vault dialog owns focus. */}
                                                {qmFileActions && qmSelectedSlot && (
                                                    <span className="inline-flex gap-[6px]">
                                                        <button type="button" className="qm-slot-edit-btn" title="Change Password"
                                                            aria-label="Change this vault's password" disabled={qmBusy}
                                                            onClick={() => { setQmOpen(false); qmFileActions.changePassword({ path: qmSelectedSlot.filePath }); }}>
                                                            <Icon icon="key" size={12} />
                                                        </button>
                                                        <button type="button" className="qm-slot-edit-btn" title="Rename"
                                                            aria-label="Rename this vault file" disabled={qmBusy}
                                                            onClick={() => {
                                                                setQmOpen(false);
                                                                // The shortcut stores the file path, so it follows the renamed file.
                                                                qmFileActions.rename({ path: qmSelectedSlot.filePath, onRenamed: path => void patchQmSlots(qmSelectedSlot, { ...qmSelectedSlot, filePath: path }) });
                                                            }}>
                                                            <Icon icon="annotation" size={12} />
                                                        </button>
                                                    </span>
                                                )}
                                                {!explorerPreference.enabled && qmMountedTarget && canOpenQuickMountDrive(encryptionStatus, vaultStatusError, qmMountedTarget.drive, quickMountSlots[qmSelectedIdx]?.filePath, qmMountedTarget) && (
                                                    <button type="button" className="qm-btn qm-btn--primary qm-explorer-btn" disabled={qmBusy}
                                                        onClick={() => void openQuickMountTarget(qmMountedTarget)}>
                                                        {qmExplorerOpening ? 'Opening File Explorer…' : 'Open File Explorer'}
                                                    </button>
                                                )}
                                            </div>
                                            {quickMountSlots[qmSelectedIdx] && (
                                                <span className="qm-path-display" title={quickMountSlots[qmSelectedIdx].filePath}>
                                                    {quickMountSlots[qmSelectedIdx].filePath}
                                                </span>
                                            )}
                                            <span className="qm-hint">Mounts machine-wide, read/write. Existing file permissions still apply.</span>
                                        </div>

                                        <div className="qm-field">
                                            <label className="qm-label" htmlFor="quick-mount-password">Password</label>
                                            <input
                                                id="quick-mount-password"
                                                className="qm-input"
                                                type="password"
                                                disabled={qmBusy}
                                                placeholder="Enter password"
                                                autoFocus
                                                value={qmPassword}
                                                onChange={(e) => setQmPassword(e.target.value)}
                                                onKeyDown={(e) => { if (e.key === 'Enter' && !isImeComposing(e.nativeEvent)) handleQmMount(); }}
                                            />
                                        </div>

                                        <div className="qm-actions">
                                            <button type="button" className="qm-btn qm-btn--ghost"
                                                disabled={qmBusy}
                                                onClick={() => setQmOpen(false)}>Cancel</button>
                                            <button type="button" className="qm-btn qm-btn--primary"
                                                disabled={!qmPassword || qmBusy}
                                                onClick={handleQmMount}>
                                                {qmMountingIdx !== null ? <Spinner size={14} /> : 'Mount'}
                                            </button>
                                        </div>
                                    </>
                                )}
                            </>
                        )}
                    </DialogContent>
            </Dialog>
            {vaultFileDialogs}

            {/* Lockdown countdown popup — shown only when armed from the sidebar
                CLICK (the hotkey path stays popup-less). Click ABORT, the rail
                control, or press the hotkey again to cancel before it fires. */}
            {sdPopup && sdCountdown !== null && (
                <div className="lockdown-popup-overlay" role="alertdialog" aria-live="assertive">
                    <div className="lockdown-popup">
                        <div className="lockdown-popup-label">LOCKDOWN IN</div>
                        <div className="lockdown-popup-count">{sdCountdown}</div>
                        <div className="lockdown-popup-sub">
                            Running your configured erase. This cannot be undone.
                        </div>
                        <button type="button" className="lockdown-popup-abort" onClick={handleSelfDestructClick}>
                            ABORT
                        </button>
                    </div>
                </div>
            )}
        </>
    );
}
