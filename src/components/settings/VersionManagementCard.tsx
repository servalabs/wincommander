import { areUpdatesManagedByIt } from "../../lib/rolloutPolicy";
import { useRolloutAccess } from "../../lib/rolloutStore";
import UpdatesManagedByIt from "../UpdatesManagedByIt";
import { useCallback, useEffect, useMemo, useState, type ReactNode } from "react";
import { getVersion } from "@tauri-apps/api/app";
import { invoke } from "@tauri-apps/api/core";
import { Button, Icon, Switch } from "@/components/ui/bp";
import SectionCard from "../shared/SectionCard";
import { useAppConfirm } from "../shared/AppConfirmDialog";
import UpdateFlowDialog from "../UpdateFlowDialog";
import useEntitlements from "../../hooks/useEntitlements";
import useProInstall from "../../hooks/useProInstall";
import { showError, showSuccess, showWarning } from "../../utils/toast";
import { useAppState } from "../../context/AppContext";
import { reportSettingsWriteFailure } from "../../lib/settingsWriteRecovery";
import "./VersionManagementCard.css";

interface FreeUpdateInfo {
    available: boolean;
    version?: string | null;
    current_version?: string | null;
}

function compareVersions(a: string | null | undefined, b: string | null | undefined): number | null {
    const parse = (value: string | null | undefined): number[] | null => {
        const match = (value ?? "").trim().replace(/^v/i, "").match(/\d+(?:\.\d+){0,3}/);
        if (!match) return null;
        return match[0].split(".").map((part) => Number.parseInt(part, 10));
    };
    const left = parse(a);
    const right = parse(b);
    if (!left || !right) return null;
    const len = Math.max(left.length, right.length);
    for (let i = 0; i < len; i++) {
        const diff = (left[i] ?? 0) - (right[i] ?? 0);
        if (diff !== 0) return diff > 0 ? 1 : -1;
    }
    return 0;
}

function VersionRow({
    label,
    current,
    latest,
    status,
    tone,
    actions,
}: {
    label: string;
    current: string;
    latest: string;
    status: string;
    tone: "ok" | "update" | "muted";
    actions?: ReactNode;
}) {
    return (
        <div className="version-row">
            <div className="version-row__name">{label}</div>
            <div className="version-row__values">
                <div className="version-row__version">
                    <span className="version-row__label">Current</span>
                    <span>{current}</span>
                </div>
                <div className="version-row__version">
                    <span className="version-row__label">Latest</span>
                    <span>{latest}</span>
                </div>
            </div>
            <div className="version-row__end">
                <span className={`version-row__badge version-row__badge--${tone}`}>
                    {status}
                </span>
                {actions}
            </div>
        </div>
    );
}

export default function VersionManagementCard() {
    const [freeCurrent, setFreeCurrent] = useState<string | null>(null);
    const [freeLatest, setFreeLatest] = useState<string | null>(null);
    const [freeChecking, setFreeChecking] = useState(false);
    const [updateFlowOpen, setUpdateFlowOpen] = useState(false);
    const [channelChanging, setChannelChanging] = useState(false);
    const confirmAction = useAppConfirm();
    const { hasPaid, canUpdatePro } = useEntitlements();
    const { appSettings, patchAppSettings, refreshSettings } = useAppState();
    const automaticUpdatesEnabled = appSettings?.app?.autoUpdate ?? true;
    const updateChannel = appSettings?.app?.updateChannel ?? "stable";

    const refreshVersions = useCallback(async () => {
        setFreeChecking(true);
        try {
            const [current, update] = await Promise.all([
                getVersion().catch(() => null),
                invoke<FreeUpdateInfo>("app_check_for_updates_doh"),
            ]);
            const installed = update.current_version ?? current;
            setFreeCurrent(installed);
            setFreeLatest(update.version ?? installed);
        } catch (err) {
            const message = err instanceof Error ? err.message : String(err);
            // Update result → Notifications tab, not System Alerts.
            showWarning(`Free update check failed: ${message}`, undefined, { kind: "notification" });
            const current = await getVersion().catch(() => null);
            setFreeCurrent(current);
            setFreeLatest(current);
        } finally {
            setFreeChecking(false);
        }
    }, []);

    const rollout = useRolloutAccess();
    const updatesManagedByIt = areUpdatesManagedByIt(rollout);
    useEffect(() => {
        if (!updatesManagedByIt) void refreshVersions();
    }, [refreshVersions, updatesManagedByIt]);

    const freeCompare = compareVersions(freeLatest, freeCurrent);
    const freeNeedsUpdate = freeCompare === 1;

    const changeChannel = async (joinBeta: boolean) => {
        const accepted = await confirmAction({
            title: joinBeta ? "Join WinCommander beta testing?" : "Leave beta testing?",
            description: joinBeta
                ? "Beta updates may contain defects. This choice affects every Windows user of this WinCommander installation. Open WinCommander as an administrator to change it."
                : "This choice affects every Windows user of this installation and requires WinCommander to run as administrator. Your current beta version will stay installed until Stable offers the same or a newer version; WinCommander will not downgrade it.",
            confirmLabel: joinBeta ? "Join beta" : "Use Stable",
            destructive: false,
        });
        if (!accepted) return;
        setChannelChanging(true);
        try {
            await invoke("set_update_channel", { channel: joinBeta ? "beta" : "stable" });
            await refreshSettings();
            await refreshVersions();
            showSuccess(joinBeta ? "Beta updates are now enabled for this installation." : "This installation now checks Stable updates.");
        } catch (error) {
            const message = error instanceof Error ? error.message : String(error);
            const guidance = message.includes("Administrator") ? " Reopen WinCommander as an administrator and try again." : "";
            showWarning(`Could not change update channel: ${message}${guidance}`, undefined, { kind: "notification" });
        } finally {
            setChannelChanging(false);
        }
    };

    if (updatesManagedByIt) {
        return (
            <SectionCard title="Versions & Updates" icon="download" className="version-management-card">
                <UpdatesManagedByIt />
            </SectionCard>
        );
    }

    return (
        <SectionCard
            title="Versions & Updates"
            icon="download"
            className="version-management-card"
            headerRight={
                <Button
                    minimal
                    icon="refresh"
                    onClick={() => setUpdateFlowOpen(true)}
                    title={canUpdatePro
                        ? "Check for Updates — checks Free first, then Pro automatically if you're entitled — one dialog, one restart at the end."
                        : "Check for Updates"}
                    aria-label="Check for Updates"
                />
            }
        >
            <div className="version-stack">
                <div className="version-auto-update">
                    <div>
                        <div className="version-auto-update__title">Automatically update WinCommander{canUpdatePro ? " and Pro" : ""}</div>
                        <div className="version-auto-update__description">
                            Downloads covered updates in the background. If WinCommander is already elevated, it can install them automatically; otherwise it asks you to approve Windows UAC before changing the shared installation. {canUpdatePro ? "Pro updates automatically after its one-time Defender approval." : "Your installed Pro build is not changed when paid-update coverage has ended."} Turn this off to review each update first.
                        </div>
                    </div>
                    <Switch
                        checked={automaticUpdatesEnabled}
                        onChange={(event) => {
                            void patchAppSettings({ app: { autoUpdate: event.currentTarget.checked } }).catch(reportSettingsWriteFailure);
                        }}
                        aria-label="Automatically update WinCommander"
                    />
                </div>
                <div className="version-auto-update">
                    <div>
                        <div className="version-auto-update__title">Join beta testing</div>
                        <div className="version-auto-update__description">
                            Beta receives new WinCommander builds before Stable. The choice applies to everyone using this Windows installation. Leaving beta does not reinstall an older version.
                        </div>
                    </div>
                    <Switch
                        checked={updateChannel === "beta"}
                        disabled={channelChanging}
                        onChange={(event) => { void changeChannel(event.currentTarget.checked); }}
                        aria-label="Join WinCommander beta testing"
                    />
                </div>
                {/* Check/Update/Delete controls stay available inline per-row as a
                    fallback to the combined flow above — e.g. when Pro's release is
                    ahead of the running Free version (see useUpdateFlow's
                    isManifestCompatible guard), or for repair/delete actions the
                    combined flow doesn't cover. */}
                <VersionRow
                    label="Free"
                    current={freeCurrent ?? "checking"}
                    latest={freeLatest ?? "checking"}
                    status={freeNeedsUpdate ? "Update" : freeCurrent ? "Latest" : "Check"}
                    tone={freeNeedsUpdate ? "update" : freeCurrent ? "ok" : "muted"}
                    actions={
                        <>
                            <Button
                                minimal
                                icon="refresh"
                                loading={freeChecking}
                                onClick={refreshVersions}
                                title="Check"
                                aria-label="Check Free version"
                            />
                            <Button
                                minimal
                                intent={freeNeedsUpdate ? "primary" : undefined}
                                icon="download"
                                disabled={!freeNeedsUpdate}
                                // Routes through the same combined Free->Pro flow as the
                                // header's "Check for Updates" button and the Dashboard's
                                // "Fix Everything" — calling app_install_update_doh directly
                                // here updated ONLY the Free binary, leaving a paid user's
                                // Pro sidecar to update "separately" via its own path.
                                onClick={() => setUpdateFlowOpen(true)}
                                title="Update Free"
                                aria-label="Update Free"
                            />
                        </>
                    }
                />
                {hasPaid && <ProVersionRow freeNeedsUpdate={freeNeedsUpdate} canUpdatePro={canUpdatePro} />}
            </div>

            {hasPaid && <ProVersionNotices freeNeedsUpdate={freeNeedsUpdate} canUpdatePro={canUpdatePro} />}

            <UpdateFlowDialog
                isOpen={updateFlowOpen}
                updateAvailable={freeNeedsUpdate}
                onClose={() => {
                    setUpdateFlowOpen(false);
                    // The dialog drives its own Free/Pro invokes independently
                    // of this card's local free-version state and the shared
                    // useProInstall snapshot (Pro side updates automatically
                    // via useProInstall's module-scoped store) — refresh the
                    // Free row so it reflects whatever the combined flow did.
                    void refreshVersions();
                }}
                hasPaid={hasPaid}
                canUpdatePro={canUpdatePro}
            />
        </SectionCard>
    );
}

function useProVersionState(canUpdatePro = true) {
    // This hook is only mounted by paid Pro rows inside the explicit Version
    // Management surface, so all three integrity probes are relevant here.
    const pro = useProInstall({ status: true, manifest: canUpdatePro, defender: canUpdatePro });
    const proCompare = compareVersions(pro.manifest?.version, pro.status?.local_version);
    const hashMatchesLatest = !!(
        pro.manifest?.sha256
        && pro.status?.local_sha256
        && pro.status.local_sha256.toLowerCase() === pro.manifest.sha256.toLowerCase()
    );
    const needsRepair = !!pro.status?.installed && !pro.status.local_version && !hashMatchesLatest;
    const proState: "ok" | "update" | "muted" = !pro.status?.installed
        ? "muted"
        : hashMatchesLatest
            ? "ok"
            : proCompare === 1 || !pro.status.local_version
            ? "update"
            : "ok";
    const proActionLabel = useMemo(() => {
        if (!pro.status?.installed) return "Install Pro";
        if (needsRepair) return "Repair Pro";
        return proCompare === 1 ? "Update Pro" : "Reinstall Pro";
    }, [needsRepair, proCompare, pro.status?.installed]);
    return { ...pro, proCompare, proState, hashMatchesLatest, needsRepair, proActionLabel };
}

function ProVersionRow({ freeNeedsUpdate, canUpdatePro }: { freeNeedsUpdate: boolean; canUpdatePro: boolean }) {
    const { manifest, status, proState, hashMatchesLatest, needsRepair } = useProVersionState(canUpdatePro);
    const currentVersion = status?.local_version
        ?? (
            status?.installed
            && hashMatchesLatest
            && manifest?.version
                ? manifest.version
                : status?.installed
                    ? "not verified"
                    : "none"
        );
    return (
        <VersionRow
            label="Pro"
            current={currentVersion}
            latest={canUpdatePro ? manifest?.version ?? "checking" : "not covered"}
            status={!canUpdatePro ? "Coverage ended" : needsRepair ? "Repair" : status?.installed ? "Installed" : "Not installed"}
            tone={!canUpdatePro ? "muted" : status?.installed ? proState : "update"}
            actions={<ProVersionActions freeNeedsUpdate={freeNeedsUpdate} canUpdatePro={canUpdatePro} />}
        />
    );
}

function ProVersionNotices({ freeNeedsUpdate, canUpdatePro }: { freeNeedsUpdate: boolean; canUpdatePro: boolean }) {
    const { manifestError } = useProVersionState(canUpdatePro);
    return (
        <>
            {canUpdatePro && freeNeedsUpdate && (
                <div className="version-notice">
                    <Icon icon="warning-sign" size={14} />
                    Free must be updated before Pro install or reinstall.
                </div>
            )}
            {!canUpdatePro && (
                <div className="version-notice version-notice--muted">
                    Your installed Pro version keeps working, but this licence does not cover downloading a newer Pro build.
                </div>
            )}
            {manifestError && (
                <div className="version-notice version-notice--muted">
                    Pro latest unavailable: {manifestError}
                </div>
            )}
        </>
    );
}

function ProVersionActions({ freeNeedsUpdate, canUpdatePro }: { freeNeedsUpdate: boolean; canUpdatePro: boolean }) {
    const confirmAction = useAppConfirm();
    const [deletingPro, setDeletingPro] = useState(false);
    const { manifestError, status, installState, refresh, proActionLabel, proCompare, needsRepair } = useProVersionState(canUpdatePro);
    const proBusy = installState.kind === "installing" || deletingPro;
    const proAttentionNeeded = !status?.installed || needsRepair || proCompare === 1;

    const openProInstaller = () => {
        if (freeNeedsUpdate) {
            showWarning("Update WinCommander Free first, then install or update Pro.", undefined, { kind: "notification" });
            return;
        }
        window.dispatchEvent(new CustomEvent("pro-install-open"));
    };

    const deletePro = async () => {
        const accepted = await confirmAction({
            title: "Remove WinCommander Pro?",
            description: "This stops and removes the installed WinCommander Pro program. Your WinCommander settings, licence, and user data are kept. If Windows is holding a file open, Pro will be disabled and its remaining file can be removed later.",
            confirmLabel: "Remove Pro",
        });
        if (!accepted) return;
        setDeletingPro(true);
        try {
            const result = await invoke<{ fully_removed?: boolean; warnings?: string[] }>("delete_pro_binary");
            await refresh();
            window.dispatchEvent(new CustomEvent("pro-install-state-changed"));
            if (result.fully_removed === false) {
                showWarning("Pro is disabled. Windows is still holding one or more files, so close related programs and remove Pro again to finish cleanup.", undefined, { kind: "notification" });
            } else {
                showSuccess("WinCommander Pro removed. Your settings and user data were kept.");
            }
        } catch (err) {
            showError(err instanceof Error ? err.message : String(err), undefined, { kind: "notification" });
        } finally {
            setDeletingPro(false);
        }
    };

    return (
        <>
            <Button
                minimal
                intent={proAttentionNeeded ? "primary" : undefined}
                icon="cloud-download"
                loading={installState.kind === "installing"}
                disabled={!canUpdatePro || freeNeedsUpdate || proBusy || !!manifestError}
                title={!canUpdatePro ? "Paid-update coverage has ended" : freeNeedsUpdate ? "Update Free first" : proActionLabel}
                aria-label={proActionLabel}
                onClick={openProInstaller}
            />
            <Button
                minimal
                intent="danger"
                icon="trash"
                loading={deletingPro}
                disabled={!status?.installed || proBusy}
                onClick={deletePro}
                title="Remove Pro"
                aria-label="Remove Pro"
            />
        </>
    );
}
