import { freedLettersSummary, vaultLetterReportMessage, type VaultLetterReport } from "@/lib/vaultLetterCleanup";
import { Button, Icon, Dialog, FormGroup, InputGroup, Tooltip, CheckboxControl } from "@/components/ui/bp";
import { useState, useCallback, useEffect, useRef } from "react";
import { motion, AnimatePresence } from "framer-motion";
import { DURATION_S, EASE } from "../../components/shared/motion";
import { staggerDelay } from "../../components/shared/AnimatedList";
import useBackend from "../../hooks/useBackend";
import useVaultAccess from "../../hooks/useVaultAccess";
import { shouldOfferAccessRepair } from "./repairAccessOffer";
import useVaultDriveLetters from "../../hooks/useVaultDriveLetters";
import type { EncryptionStatus, MountVolumeParams, MountVolumeResult } from "../../hooks/useBackend";
import { useAppState } from "../../context/AppContext";
import { open } from "@tauri-apps/plugin-dialog";
import { useTheme } from "../../context/ThemeContext";
import CreateVolumeWizard from "./CreateVolumeWizard";
import { VaultFileMoreMenu } from "./VaultFileActionButtons";
import useVaultNames from "../../hooks/useVaultNames";
import useVaultFileActions from "../../hooks/useVaultFileActions";
import { findVaultName } from "@/lib/vaultRename";
import VolumeActionsMenu from "./VolumeActionsMenu";
import SystemEncryptionSection from "./SystemEncryptionSection";
import RamDisksSection from "./RamDisksSection";
import BackupRecoverySection from "./BackupRecoverySection";
import CloudBackupSection from "./CloudBackupSection";
import StegoBackupSection from "./StegoBackupSection";
import { showSuccess, showError } from "../../utils/toast";
import type { EncryptionPartition } from "../../hooks/useBackend";
import PanelHeader from "../../components/shared/PanelHeader";
import TierGate from "../../components/shared/TierGate";
import SectionCard from "../../components/shared/SectionCard";
import useEntitlements from "../../hooks/useEntitlements";
import { newDiagnosticOperationId, recordDiagnostic } from "../../lib/diagnostics";
import './index.css';
import './VaultVolumeLayout.css';
import DriveLetterPicker from "./DriveLetterPicker";
import { mountPasswordSelectedVolume } from "./mountAutoMode";
import VaultOperationNotice from "@/components/shared/VaultOperationNotice";
import { confirmedMountObservationError, vaultOperationError } from "@/lib/vaultOperationFeedback";
import { notifyPersonalMountSyncWarning } from "@/lib/vaultSyncWarning";
import MountProgress from "./MountProgress";
import { waitForMountOptions, waitForMountReadback, type MountStage } from "./mountOperationProgress";
import useProcessElevation from "../../hooks/useProcessElevation";
import FleetManagementSection from "../fleet/FleetManagementSection";
import VaultAccessTab from "../fleet/VaultAccessTab";
import { DEFAULT_ACCESS_DIRECTORY } from "../fleet/accessControlPolicy";

const validPim = (value: string) => !value || (Number.isInteger(Number(value)) && Number(value) >= 1 && Number(value) <= 2_147_468);
const boundedMountError = (error: unknown) => vaultOperationError(error);

const vaultMountErrorCode = (error: unknown) => {
  const message = error instanceof Error ? error.message : "";
  if (message.includes("vault_engine_unlock_failed")) return "VLT.UNLOCK.FAILED";
  if (message.includes("vault_engine_drive_letter_unavailable")) return "VLT.DRIVE_LETTER.UNAVAILABLE";
  if (message.includes("vault_caller_access_denied")) return "VLT.ACL.CALLER_ACCESS_DENIED";
  if (message.includes("vault_acl_")) return "VLT.ACL.FAILED";
  if (message.includes("vault_policy_managed")) return "VLT.POLICY.MANAGED";
  if (message.includes("vault_policy_identity_changed")) return "VLT.POLICY.IDENTITY_CHANGED";
  if (message.includes("vault_policy_unavailable")) return "VLT.POLICY.UNAVAILABLE";
  if (message.includes("vault_not_authorized")) return "VLT.AUTHORIZATION.DENIED";
  if (message.includes("vault_driver_unavailable")) return "VLT.DRIVER.UNAVAILABLE";
  if (message.includes("vault_session_unavailable")) return "VLT.SESSION.UNAVAILABLE";
  if (message.includes("vault_broker_")) return "VLT.BROKER.UNAVAILABLE";
  if (message.includes("vault_cleanup_failed")) return "VLT.CLEANUP.FAILED";
  return "VLT.MOUNT.FAILED";
};

type VaultVolume = NonNullable<EncryptionStatus["volumes"]>[number];

function VaultPanel() {
  const { encryptionStatus, refreshVault, loading, vaultStatusError, vaultManualRefreshing } = useAppState();
  const { state: processElevation } = useProcessElevation();
  const [showAssignedVaults, setShowAssignedVaults] = useState(true);

  const volumes = encryptionStatus?.volumes || [];

  return (
    <div className="vault-panel">
      <PanelHeader
        panelId="vault"
        title="Secure Storage"
        description="Create encrypted volumes and RAM disks to keep sensitive files locked away."
      />

      <div className="vault-storage-layout">
          <div className="vault-volumes-ramdisks-grid">
            <EncryptedVolumesTab
              volumes={volumes}
              refreshVault={refreshVault}
              initialLoading={loading.vault && encryptionStatus === null}
              statusUnavailable={!loading.vault && encryptionStatus === null}
              refreshing={vaultManualRefreshing}
              statusError={vaultStatusError}
            />
            <RamDisksSection />
          </div>
          <BackupRecoverySection />
          <CloudBackupSection volumes={volumes} statusError={vaultStatusError} />
          <StegoBackupSection />
          {processElevation !== "administrator" && <section aria-label="My vaults" hidden={!showAssignedVaults}>
            <SectionCard title="My vaults" icon="lock">
              <div className="fleet-panel"><VaultAccessTab isAdmin={false} directory={DEFAULT_ACCESS_DIRECTORY} onVisibilityChange={setShowAssignedVaults} /></div>
            </SectionCard>
          </section>}
          {processElevation === "administrator" && <section aria-label="Vault permissions">
            <SectionCard title="Vault permissions" icon="lock">
              <FleetManagementSection section="vault" />
            </SectionCard>
          </section>}
      </div>
    </div>
  );
}

interface EncryptedVolumesTabProps {
  volumes: VaultVolume[];
  refreshVault: (silent?: boolean) => Promise<EncryptionStatus | null>;
  initialLoading: boolean;
  statusUnavailable: boolean;
  refreshing: boolean;
  statusError: string | null;
}

function VaultName({ name }: { name: string | null }) {
  return name ? <strong className="vault-volume-name">{name}</strong> : null;
}

// Encrypted Volumes tab: the card body (header, install-prompt, action row,
// volumes table) plus the Mount Encrypted Volume dialog — its state/handlers
// used to live on the whole panel; they now live here with the tab that
// owns them.
function EncryptedVolumesTab({ volumes, refreshVault, initialLoading, statusUnavailable, refreshing, statusError }: EncryptedVolumesTabProps) {
  const { theme } = useTheme();
  const [mountDialogOpen, setMountDialogOpen] = useState(false);
  const [mountPath, setMountPath] = useState("");
  const [mountLetter, setMountLetter] = useState("Y");
  const [mountPassword, setMountPassword] = useState("");
  const [mountKeyfile, setMountKeyfile] = useState("");
  const [mountPim, setMountPim] = useState("");
  const [mountReadOnly, setMountReadOnly] = useState(false);
  const [mountRemovable, setMountRemovable] = useState(false);
  const [showPassword, setShowPassword] = useState(false);
  const [createWizardOpen, setCreateWizardOpen] = useState(false);
  const { names: vaultNames } = useVaultNames();
  const { actions: vaultFileActions, dialogs: vaultFileDialogs } = useVaultFileActions();
  const { letters: availableLetters, loading: mountLettersLoading, unavailable: mountLettersUnavailable,
    refresh: refreshMountLetters } = useVaultDriveLetters();
  const [mountType, setMountType] = useState<'file' | 'partition'>('file');
  const [partitions, setPartitions] = useState<EncryptionPartition[]>([]);
  const [mountDetailsLoading, setMountDetailsLoading] = useState(false);
  const [partitionDiscoveryError, setPartitionDiscoveryError] = useState("");
  const [mountedVolume, setMountedVolume] = useState<MountVolumeResult | null>(null);
  const [openingMountedVolume, setOpeningMountedVolume] = useState(false);
  const [mountFailure, setMountFailure] = useState("");
  const [repairOffered, setRepairOffered] = useState(false);
  const { getOwnerPolicyFragment } = useVaultAccess<never, never>();
  const { state: processElevation } = useProcessElevation();
  const [volumeActionFailure, setVolumeActionFailure] = useState("");
  const [releasingOrphanedLetters, setReleasingOrphanedLetters] = useState(false);
  const letterCleanupInFlight = useRef(false);
  const [letterReports, setLetterReports] = useState<VaultLetterReport[]>([]);

  const {
    mountVolume,
    verifyVaultDrive,
    openEncryptionVolume,
    getEncryptionPartitions,
    releaseOrphanedVaultDriveLetters,
  } = useBackend();
  const { canUse } = useEntitlements();
  const accessibleVolumes = volumes.filter((volume) => volume.accessible !== false);
  const unavailableVolumes = volumes.filter((volume) => volume.accessible === false);
  const existingMountedVolume = accessibleVolumes.find(volume => volume.path?.toLowerCase() === mountPath.trim().toLowerCase());

  const [mounting, setMounting] = useState(false);
  const mountInFlight = useRef(false);
  const mountDialogRevision = useRef(0);
  const [mountStage, setMountStage] = useState<MountStage>("checking");
  useEffect(() => () => {
    mountDialogRevision.current++;
  }, []);
  const canMount = Boolean(
    mountPath
    && (mountPassword || mountKeyfile)
    && validPim(mountPim)
    && availableLetters.includes(mountLetter)
    && !mountLettersLoading && !mountLettersUnavailable
    && (mountType === "file" || (!mountDetailsLoading && !partitionDiscoveryError))
    && !existingMountedVolume
    && !mounting
  );

  const resetMountForm = useCallback(() => {
    setMountFailure("");
    setMountPath("");
    setMountPassword("");
    setMountKeyfile("");
    setMountPim("");
    setMountReadOnly(false);
    setMountRemovable(false);
    setMountLetter(availableLetters.includes("Y") ? "Y" : availableLetters[0] ?? "");
    setMountType('file');
    setPartitionDiscoveryError("");
    setRepairOffered(false);
  }, [availableLetters]);

  const releaseOrphanedMountLetters = useCallback(async () => {
    if (letterCleanupInFlight.current || mountInFlight.current) return;
    letterCleanupInFlight.current = true;
    setReleasingOrphanedLetters(true);
    setLetterReports([]);
    try {
      const result = await releaseOrphanedVaultDriveLetters();
      if (!result.success || !result.data) {
        showError("Drive ownership, saved shortcuts or Windows state could not be verified. Refresh status before trying again. No volume was dismounted.");
        return;
      }
      setLetterReports(result.data.letters);
      const refreshed = await refreshMountLetters();
      if (!refreshed) { showError("Cleanup returned a result, but current drive availability could not be refreshed. Check status before mounting."); return; }
      showSuccess(freedLettersSummary(result.data.letters) ?? "Drive letters checked. No stale Vault mappings were released.");
    } finally {
      setReleasingOrphanedLetters(false);
      letterCleanupInFlight.current = false;
    }
  }, [refreshMountLetters, releaseOrphanedVaultDriveLetters]);
  useEffect(() => {
    if (!mountInFlight.current && !mountLettersLoading && !mountLettersUnavailable) {
      setMountLetter(current => availableLetters.includes(current) ? current : availableLetters[0] ?? "");
    }
  }, [availableLetters, mountLettersLoading, mountLettersUnavailable]);

  // Letter choices are preloaded at app startup; only physical partitions are
  // discovered here. A discovery failure must not masquerade as an empty list
  // or block file-container mounting.
  const loadMountPartitions = useCallback(async () => {
    const revision = ++mountDialogRevision.current;
    const operationId = newDiagnosticOperationId("vault");
    setMountDetailsLoading(true);
    setPartitions([]);
    setPartitionDiscoveryError("");
    try {
      const partitionRes = await waitForMountOptions(getEncryptionPartitions());
      if (revision !== mountDialogRevision.current) return;

      if (partitionRes?.success && partitionRes.data?.partitions) {
        setPartitions(partitionRes.data.partitions);
        if (partitionRes.data.partitions.length > 0) {
          showSuccess(`Discovered ${partitionRes.data.partitions.length} mountable partitions.`);
        } else {
          showSuccess("No mountable partitions found. Showing file container mode.");
        }
      } else if (partitionRes && !partitionRes.success && partitionRes.error?.includes("No module found")) {
        // KT: This specifically catches when the Rust binary hasn't been restarted after command registration
        setPartitionDiscoveryError("Partition mounting is unavailable until WinCommander is restarted. File containers can still be mounted.");
        recordDiagnostic({ operationId, feature: "vault", action: "load_mount_options", stage: "preflight",
          lifecycle: "verified", outcome: "failed", errorCode: "VLT.PARTITION.UNAVAILABLE", severity: "warn",
          retryability: "manual", suggestedNextAction: "restart_application", privacyClass: "local_sensitive" });
      } else if (partitionRes && !partitionRes.success) {
        setPartitionDiscoveryError("Physical partitions could not be checked. File containers can still be mounted; retry the check to mount a partition.");
        recordDiagnostic({ operationId, feature: "vault", action: "load_mount_options", stage: "preflight",
          lifecycle: "verified", outcome: "failed", errorCode: "VLT.PARTITION.LIST_FAILED", severity: "warn",
          retryability: "automatic", suggestedNextAction: "retry", privacyClass: "local_sensitive" });
      }
    } catch (err) {
      if (revision !== mountDialogRevision.current) return;
      console.error("Failed to fetch mount details", err);
      recordDiagnostic({ operationId, feature: "vault", action: "load_mount_options", stage: "preflight",
        lifecycle: "verified", outcome: "failed", errorCode: "VLT.MOUNT_OPTIONS.READ_FAILED", severity: "warn",
        retryability: "automatic", suggestedNextAction: "retry", privacyClass: "local_sensitive" });
      setPartitionDiscoveryError("Physical partitions could not be checked. File containers can still be mounted; retry the check to mount a partition.");
    } finally {
      if (revision === mountDialogRevision.current) setMountDetailsLoading(false);
    }
  }, [getEncryptionPartitions]);

  const openMountDialog = useCallback(() => {
    resetMountForm();
    setMountDialogOpen(true);
    void loadMountPartitions();
  }, [loadMountPartitions, resetMountForm]);

  const closeMountDialog = useCallback(() => {
    if (mountInFlight.current) return;
    mountDialogRevision.current++;
    setMountDialogOpen(false);
    resetMountForm();
  }, [resetMountForm]);

  const handleBrowse = async () => {
    const operationId = newDiagnosticOperationId("vault");
    try {
      const selected = await open({
        multiple: false,
        filters: [{
          name: 'Container File',
          extensions: ['hc', 'tc', '*']
        }]
      });
      if (selected && typeof selected === 'string') {
        setMountPath(selected);
      }
    } catch (err) {
      console.error("Failed to open file picker", err);
      recordDiagnostic({ operationId, feature: "vault", action: "select_container", stage: "user_input",
        lifecycle: "applied", outcome: "failed", errorCode: "VLT.CONTAINER.SELECT_FAILED", severity: "warn",
        retryability: "manual", suggestedNextAction: "retry", privacyClass: "local_sensitive" });
    }
  };

  const handleBrowseKeyfile = async () => {
    const operationId = newDiagnosticOperationId("vault");
    try {
      const selected = await open({ multiple: false });
      if (selected && typeof selected === 'string') {
        setMountKeyfile(selected);
      }
    } catch (err) {
      console.error("Failed to open keyfile picker", err);
      recordDiagnostic({ operationId, feature: "vault", action: "select_keyfile", stage: "user_input",
        lifecycle: "applied", outcome: "failed", errorCode: "VLT.KEYFILE.SELECT_FAILED", severity: "warn",
        retryability: "manual", suggestedNextAction: "retry", privacyClass: "local_sensitive" });
    }
  };

  const handleMountVolume = useCallback(async (repairAccess = false) => {
    if (mountInFlight.current) return;
    mountInFlight.current = true;
    mountDialogRevision.current++;
    setMountDetailsLoading(false);
    const operationId = newDiagnosticOperationId("vault");
    setMounting(true);
    setMountStage("checking");
    setMountFailure("");
    setRepairOffered(false);
    try {
      recordDiagnostic({ operationId, feature: "vault", action: "mount", stage: "request",
        lifecycle: "requested", outcome: "started", severity: "info", retryability: "automatic",
        suggestedNextAction: "await_result", privacyClass: "local_sensitive" });
      const letters = await refreshMountLetters();
      if (!letters) throw new Error("Free drive letters could not be checked. Refresh the drive list before retrying.");
      if (!letters.includes(mountLetter)) {
        throw new Error(`Drive ${mountLetter}: is already in use. Dismount it first or choose a free drive letter.`);
      }
      const mountRequest: Omit<MountVolumeParams, "volumeKind" | "volumeRole"> = {
        volumePath: mountPath,
        driveLetter: mountLetter,
        password: mountPassword,
        keyfiles: mountKeyfile ? [mountKeyfile] : [],
        pim: mountPim || undefined,
        // A normal Secure Storage mount is writable. Read-only is an
        // explicit, per-mount choice and is never remembered.
        readOnly: mountReadOnly,
        removable: mountRemovable,
        // An ordinary mount never rewrites the permissions stored inside the
        // Vault; only the explicit Repair access button asks for that.
        ...(repairAccess ? { repairCurrentAccountAccess: true } : {}),
        protectHidden: false,
        hiddenKeyfiles: [],
        scope: "machine",
        hardenAcl: true,
      };
      setMountStage("unlocking");
      setMountPassword("");
      const result = await mountPasswordSelectedVolume(mountVolume, mountRequest);
      setMountPassword("");
      if (!result.success || !result.data) throw new Error(result.error || "Failed to mount volume");
      if (result.data.scope !== "machine") {
        throw new Error("The encrypted volume was not confirmed as machine-wide. Update both WinCommander and Pro before retrying.");
      }
      setMountStage("verifying");
      const verified = await waitForMountReadback(verifyVaultDrive(result.data.drive), "vault_mount_readback_unconfirmed");
      if (!verified?.accessible) throw new Error("vault_mount_readback_unconfirmed");
      setMountStage("refreshing");
      const refreshed = await waitForMountReadback(refreshVault(true), "vault_confirmed_mount_list_unavailable");
      const observationError = confirmedMountObservationError(result.data, refreshed);
      if (observationError) {
        const message = vaultOperationError(observationError);
        setMountFailure(message);
        showError(message, undefined, { kind: "notification" });
        recordDiagnostic({ operationId, feature: "vault", action: "mount", stage: "inventory_readback",
          lifecycle: "applied", outcome: "degraded", errorCode: "VLT.MOUNT.INVENTORY_UNCONFIRMED", severity: "warn",
          retryability: "manual", suggestedNextAction: "review_status", privacyClass: "local_sensitive" });
        return;
      }
      setMountDialogOpen(false);
      resetMountForm();
      setMountedVolume(result.data.syncWarning ? null : result.data);
      // Let the mount dialog release its focus trap before opening another modal.
      window.setTimeout(() => notifyPersonalMountSyncWarning(result), 350);
      showSuccess(`Encrypted volume mounted as ${result.data.drive}.`, undefined, { kind: "notification", operationId });
      recordDiagnostic({ operationId, feature: "vault", action: "mount", stage: "windows_readback",
        lifecycle: "verified", outcome: "succeeded", severity: "info", retryability: "never",
        suggestedNextAction: "none", privacyClass: "local_sensitive" });
    } catch (e) {
      // Operational volume result → Notifications tab, not System Alerts.
      let message = boundedMountError(e);
      const offer = await shouldOfferAccessRepair(
        { errorCode: vaultMountErrorCode(e), containerPath: mountPath, readOnly: mountReadOnly,
          administrator: processElevation === "administrator" }, getOwnerPolicyFragment);
      if (offer === "listed") message = "This Vault has saved permissions on this PC. Open it from Secure Storage > Vault permissions.";
      setRepairOffered(offer === "offer" && !repairAccess);
      setMountFailure(message);
      void refreshVault(true);
      recordDiagnostic({ operationId, feature: "vault", action: "mount", stage: "windows_readback",
        lifecycle: "verified", outcome: "failed", errorCode: vaultMountErrorCode(e), severity: "error",
        retryability: "manual", suggestedNextAction: "review_status", privacyClass: "local_sensitive" });
      showError(message, undefined, { kind: "notification" });
    } finally {
      mountInFlight.current = false;
      setMountPassword("");
      setMounting(false);
    }
  }, [refreshMountLetters, mountKeyfile, mountLetter, mountPassword, mountPim, mountPath, mountReadOnly, mountRemovable, mountVolume, refreshVault, resetMountForm, verifyVaultDrive, getOwnerPolicyFragment, processElevation]);

  // A repair offer belongs to the container that was just denied.
  useEffect(() => { setRepairOffered(false); }, [mountPath, mountReadOnly]);

  const handleOpenMountedVolume = useCallback(async () => {
    if (!mountedVolume) return;
    const operationId = newDiagnosticOperationId("vault");
    setOpeningMountedVolume(true);
    try {
      const result = await openEncryptionVolume(mountedVolume.drive);
      if (!result.success) throw new Error(result.error || "Could not open the encrypted volume.");
      recordDiagnostic({ operationId, feature: "vault", action: "open_mounted_volume", stage: "windows_shell",
        lifecycle: "applied", outcome: "succeeded", severity: "info", retryability: "never",
        suggestedNextAction: "none", privacyClass: "local_sensitive" });
    } catch (error) {
      recordDiagnostic({ operationId, feature: "vault", action: "open_mounted_volume", stage: "windows_shell",
        lifecycle: "applied", outcome: "failed", errorCode: "VLT.OPEN.FAILED", severity: "warn",
        retryability: "manual", suggestedNextAction: "retry", privacyClass: "local_sensitive" });
      showError(error instanceof Error ? error.message : "Could not open the encrypted volume.");
    } finally {
      setOpeningMountedVolume(false);
    }
  }, [mountedVolume, openEncryptionVolume]);

  const handleMountDialogKeyDown = useCallback((event: React.KeyboardEvent<HTMLDivElement>) => {
    if (event.key !== "Enter" || event.shiftKey || event.defaultPrevented) return;

    const target = event.target as HTMLElement | null;
    if (!target) return;
    if (target.closest("button")) return;
    if (target instanceof HTMLTextAreaElement) return;
    if (!canMount) return;

    event.preventDefault();
    void handleMountVolume();
  }, [canMount, handleMountVolume]);

  const handleMountFieldEnter = useCallback((event: React.KeyboardEvent<HTMLElement>) => {
    if (event.key !== "Enter" || event.shiftKey || event.defaultPrevented) return;
    if (!canMount) return;
    event.preventDefault();
    void handleMountVolume();
  }, [canMount, handleMountVolume]);

  // Each operation owns its feedback. A hook-wide error effect also reported
  // intermediate unlock/access failures while the consent/retry flow was active.

  return (
    <>
      <SectionCard
        title="Encrypted Volumes"
        className="vault-volumes-card"
        icon="lock"
        headerRight={
          <div className="vault-volume-header-actions">
            {accessibleVolumes.length > 0 && (
              <span className="vault-status-badge vault-status-badge--mounted">
                <i />{accessibleVolumes.length} mounted
              </span>
            )}
            {unavailableVolumes.length > 0 && (
              <span className="vault-status-badge vault-status-badge--unavailable">
                {unavailableVolumes.length} needs attention
              </span>
            )}
            <SystemEncryptionSection />
            <Tooltip content="Refresh status" position="top">
              <Button
                icon="refresh"
                minimal
                small
                onClick={() => refreshVault(false)}
                loading={refreshing}
                disabled={refreshing}
                aria-label="Refresh encryption volume status"
              />
            </Tooltip>
          </div>
        }
      >
        {!canUse("paid") && (
          <div className="vault-card install-prompt">
            <Icon icon="lock" size={48} className="install-icon" />
            <h2>Encrypted Volumes is a Pro Feature</h2>
            <p>Unlock WinCommander Pro to create, mount and dismount encrypted volumes.</p>
          </div>
        )}

        {/* Keep the storage actions above the mounted-volumes area so
            create/mount controls stay reachable before the empty/table
            body claims the card height. */}
        <div className="vault-card-action-row">
          <TierGate tier="paid" featureLabel="Encrypted volumes">
            <Button
              icon="add"
              text="Create Volume"
              intent="primary"
              onClick={() => setCreateWizardOpen(true)}
              className="vault-action-btn vault-action-btn--primary"
            />
            <Button
              minimal
              icon="folder-open"
              text="Mount Volume"
              onClick={() => openMountDialog()}
              className="vault-action-btn"
            />
            {vaultFileActions && <VaultFileMoreMenu actions={vaultFileActions} />}
          </TierGate>
        </div>

        <VaultOperationNotice message={statusError ?? ""} />
        {statusError && volumes.length > 0 && <p className="vault-card-status-line">Last confirmed drives — actions are paused until status can be checked.</p>}
        <div className={`vault-content ${volumes.length === 0 ? "vault-content--empty" : ""}`}>
          {initialLoading ? (
            <div className="empty-state" role="status" aria-busy="true">
              <Icon icon="refresh" className="empty-icon" size={32} />
              <p>Checking encrypted volumes…</p>
            </div>
          ) : statusUnavailable ? (
            <VaultOperationNotice message={statusError ? "" : "Mounted-volume status could not be checked. Refresh Secure Storage before relying on this list."} />
          ) : volumes.length > 0 ? (
            <table className="volumes-table encrypted-volumes-table wc-table wc-table--striped" role="table" aria-label="Encrypted volumes">
              <thead role="rowgroup">
                <tr role="row">
                  <th scope="col" role="columnheader">DRIVE</th>
                  <th scope="col" role="columnheader">TYPE</th>
                  <th scope="col" role="columnheader">PATH</th>
                  <th scope="col" role="columnheader"><span className="sr-only">Actions</span></th>
                </tr>
              </thead>
              {/* AnimatePresence lets newly-mounted volumes fade in with a
                  staggered delay, and lets dismounted rows exit before DOM
                  removal. No celebration/success flourish — enter/exit only.
                  staggerDelay caps per-row delay so long lists never animate
                  over seconds. motion.tr uses opacity only — no width/height
                  reflow. MotionConfig in App.tsx handles reduced-motion. */}
              <tbody role="rowgroup">
                <AnimatePresence initial={false}>
                  {volumes.map((vol: any, idx: number) => (
                    <motion.tr
                      role="row"
                      key={vol.letter}
                      initial={{ opacity: 0 }}
                      animate={{ opacity: 1 }}
                      exit={{ opacity: 0 }}
                      transition={{
                        delay: staggerDelay(idx),
                        duration: DURATION_S.fast,
                        ease: EASE.enter,
                      }}
                    >
                      <td className="mono-cell" role="cell">
                        {/* Active-mount indicator — pulsing green dot makes
                            live volumes obvious at a glance, matching the
                            status-badge styling above. */}
                        <span className={`vault-active-dot${vol.accessible === false ? " vault-active-dot--unavailable" : ""}`} aria-hidden />
                        <strong>{vol.letter}</strong>
                      </td>
                      <td role="cell"><span className={`type-badge${vol.type === "Hidden" ? " type-badge--hidden" : ""}`}>{vol.accessible === false ? "Unavailable" : vol.type}</span></td>
                      <td className="path-cell" role="cell">
                        <VaultName name={findVaultName(vaultNames, vol.path)} />
                        <span className="truncate-path" title={vol.path || undefined}>{vol.path || "Path unavailable"}</span>
                        {vol.accessible === false && <span className="vault-volume-unavailable">{vol.dismountAllowed === true
                          ? "This drive is not available in this sign-in. Choose Dismount to clean up its verified mount state, then mount it again."
                          : "This mounted drive is not accessible to this account. Check its status and Windows permissions."}</span>}
                      </td>
                      <td className="actions-cell" role="cell">
                        <VolumeActionsMenu
                          letter={vol.letter}
                          path={vol.path}
                          type={vol.type}
                          internalDrive={vol.internalDrive}
                          accessible={vol.accessible !== false}
                          dismountAllowed={vol.dismountAllowed}
                          dismountReason={vol.dismountReason}
                          statusError={statusError}
                          onErrorChange={setVolumeActionFailure}
                          onDismounted={() => refreshVault(true)}
                        />
                      </td>
                    </motion.tr>
                  ))}
                </AnimatePresence>
                {volumeActionFailure && <tr className="vault-volume-feedback-row" role="row"><td colSpan={4} role="cell"><VaultOperationNotice message={volumeActionFailure} /></td></tr>}
              </tbody>
            </table>
          ) : (
            <div className="empty-state">
              <Icon icon="clean" className="empty-icon" size={32} />
              <p>{statusError ? "The last confirmed check found no WinCommander-managed volumes for this account. Current status is unavailable." : "No WinCommander-managed volumes found for this account. Other encrypted volumes may be mounted."}</p>
            </div>
          )}
        </div>
      </SectionCard>

      <CreateVolumeWizard
        isOpen={createWizardOpen}
        onClose={() => setCreateWizardOpen(false)}
        onCreated={() => { setCreateWizardOpen(false); refreshVault(true); }}
      />
      {vaultFileDialogs}
      <Dialog
        isOpen={mountDialogOpen}
        onClose={closeMountDialog}
        title="Mount Encrypted Volume"
        className={`mount-dialog ${theme === 'light' ? 'light' : ''}`}
        backdropProps={{
          style: {
            backgroundColor: theme === 'light' ? 'rgba(0, 0, 0, 0.4)' : 'rgba(0, 0, 0, 0.7)',
            backdropFilter: 'blur(4px)'
          }
        }}
      >
        <div className="wc-dialog-body" onKeyDown={handleMountDialogKeyDown}>
          {existingMountedVolume && <div className="vault-mount-error" role="status">
            <p>This container is already mounted at {existingMountedVolume.letter}.</p>
            <Button text="Open in File Explorer" icon="folder-open" onClick={async () => {
              try {
                const result = await openEncryptionVolume(existingMountedVolume.letter);
                if (!result.success) throw new Error(result.error || "Could not open the mounted drive.");
              } catch (error) { setMountFailure(boundedMountError(error)); }
            }} />
          </div>}
          <VaultOperationNotice message={mountFailure} />
          {repairOffered && !mounting && <p role="status">This Vault is not in this PC's saved Vault permissions. Repair access adds your Windows account to the permissions stored inside the Vault. It does not delete files. Type the password again, then choose Repair access and mount at the bottom.</p>}
          {mounting && <MountProgress stage={mountStage} customPim={Boolean(mountPim)} />}
          <fieldset disabled={mounting} style={{ border: 0, padding: 0, margin: 0, minWidth: 0 }}>
          {/* Mount source toggle. The previous Button-with-active pattern
              didn't stand out clearly — the user couldn't tell at a glance
              which mode was selected. Switched to a segmented control where
              the active option carries the accent border + tinted background
              + a green active dot. */}
          <div className="mount-type-selector mb-4" role="tablist" aria-label="Mount source">
            <button
              type="button"
              role="tab"
              aria-selected={mountType === 'file'}
              className={`mount-type-btn${mountType === 'file' ? ' is-active' : ''}`}
              onClick={() => setMountType('file')}
            >
              {mountType === 'file' && <span className="vault-active-dot" aria-hidden />}
              <Icon icon="document" size={14} />
              <span>File Container</span>
            </button>
            <button
              type="button"
              role="tab"
              aria-selected={mountType === 'partition'}
              className={`mount-type-btn${mountType === 'partition' ? ' is-active' : ''}`}
              onClick={() => setMountType('partition')}
            >
              {mountType === 'partition' && <span className="vault-active-dot" aria-hidden />}
              <Icon icon="database" size={14} />
              <span>Partition / Drive</span>
            </button>
          </div>

          {mountType === 'file' ? (
            <FormGroup label="Volume Path" labelFor="volume-path">
              <InputGroup
                id="volume-path"
                placeholder="/path/to/volume.hc"
                value={mountPath}
                autoComplete="off"
                onChange={(e) => setMountPath(e.target.value)}
                onKeyDown={handleMountFieldEnter}
                rightElement={
                  <Button icon="folder-open" minimal aria-label="Browse for an encrypted volume" onClick={handleBrowse} />
                }
              />
            </FormGroup>
          ) : (
            <FormGroup label="Select Partition" labelFor="partition-select">
              {/* List of partitions as selectable rows. Was a one-line
                  HTMLSelect before — the long labels truncated and hid the
                  "active" / drive-letter signal so the user couldn't tell
                  which partition was already mounted. Each row now shows
                  the partition's model + size + disk/part numbers, plus a
                  green active-dot and bright drive-letter chip when the OS
                  has it mounted. The selected row gets an accent border. */}
              <div className="partition-list" role="listbox" id="partition-select" aria-label="Select partition">
                {mountDetailsLoading ? (
                  <div className="partition-list-empty" role="status" aria-busy="true">Discovering partitions…</div>
                ) : partitionDiscoveryError ? (
                  <div className="partition-list-empty" role="alert">
                    <p>{partitionDiscoveryError}</p>
                    <Button small icon="refresh" text="Retry partition check" onClick={() => void loadMountPartitions()} />
                  </div>
                ) : partitions.length === 0 ? (
                  <div className="partition-list-empty">No mountable partitions found.</div>
                ) : (
                  partitions.map((p) => {
                    const isActive = !!p.driveLetter;
                    const isSelected = mountPath === p.devicePath;
                    return (
                      <button
                        type="button"
                        key={p.devicePath}
                        role="option"
                        aria-selected={isSelected}
                        className={`partition-row${isSelected ? " is-selected" : ""}${isActive ? " is-active" : ""}`}
                        onClick={() => setMountPath(p.devicePath)}
                      >
                        <span className="partition-row-lead">
                          {isActive ? (
                            <span className="vault-active-dot" aria-hidden />
                          ) : (
                            <span className="partition-row-dot-spacer" aria-hidden />
                          )}
                        </span>
                        <span className="partition-row-main">
                          <span className="partition-row-title">
                            {p.model}
                            <span className="partition-row-size">{p.size}</span>
                          </span>
                          <span className="partition-row-sub">
                            Disk {p.diskNumber} · Part {p.partitionNumber}
                            {p.busType ? ` · ${p.busType}` : ""}
                          </span>
                        </span>
                        {isActive && (
                          <span className="partition-row-letter" title={`Currently mounted at ${p.driveLetter}:\\`}>
                            {p.driveLetter}:
                          </span>
                        )}
                      </button>
                    );
                  })
                )}
              </div>
            </FormGroup>
          )}

          <FormGroup label="Drive Letter" labelFor="drive-letter">
            <DriveLetterPicker
              id="drive-letter"
              value={mountLetter}
              onChange={setMountLetter}
              onKeyDown={handleMountFieldEnter}
              letters={availableLetters}
              variant="grid"
              loading={mountLettersLoading}
              unavailable={mountLettersUnavailable}
              onRefresh={() => void refreshMountLetters()}
              onReleaseOrphaned={() => void releaseOrphanedMountLetters()}
              releasingOrphaned={releasingOrphanedLetters}
            />
            {letterReports.length > 0 && <div role="status" className="vault-letter-cleanup-report">
              <p>Unavailable letters include drives and Vault reservations in normal use. Only confirmed stale Vault mappings can be released.</p>
              {letterReports.map(report => <p key={report.letter}>{vaultLetterReportMessage(report)}</p>)}
            </div>}
          </FormGroup>

          <FormGroup label="Password" labelFor="password" helperText="The password selects the matching standard, outer, or hidden volume automatically. Make sure CAPS Lock is off.">
            <InputGroup
              id="password"
              type={showPassword ? "text" : "password"}
              value={mountPassword}
              autoComplete="off"
              onChange={(e) => setMountPassword(e.target.value)}
              onKeyDown={handleMountFieldEnter}
              rightElement={
                <Button
                  icon={showPassword ? "eye-off" : "eye-open"}
                  minimal
                  aria-label={showPassword ? "Hide volume password" : "Show volume password"}
                  onClick={() => setShowPassword(!showPassword)}
                />
              }
            />
          </FormGroup>

          <FormGroup label="Keyfile (optional)" labelFor="mount-keyfile">
            <InputGroup
              id="mount-keyfile"
              placeholder="Path to keyfile or folder"
              value={mountKeyfile}
              autoComplete="off"
              onChange={(e) => setMountKeyfile(e.target.value)}
              onKeyDown={handleMountFieldEnter}
              rightElement={
                <Button icon="folder-open" minimal aria-label="Browse for a volume keyfile" onClick={handleBrowseKeyfile} />
              }
            />
          </FormGroup>

          <FormGroup label="PIM (optional)" labelFor="mount-pim" helperText="Leave blank for default; otherwise it must match the volume's creation PIM.">
            <InputGroup
              id="mount-pim"
              type="number"
              min={1}
              max={2147468}
              placeholder="Default"
              value={mountPim}
              autoComplete="off"
              onChange={(e) => setMountPim(e.target.value)}
              onKeyDown={handleMountFieldEnter}
            />
          </FormGroup>

          <div className="mount-options-grid" aria-label="Mount options">
            <label className="quick-toggle">
              <CheckboxControl
                checked={mountReadOnly}
                ariaLabel="Mount read-only"
                onChange={event => setMountReadOnly(event.currentTarget.checked)}
              />
              <span>Mount read-only</span>
              <span className="quick-desc">Blocks changes for this mount only. Off by default.</span>
            </label>
            <label className="quick-toggle">
              <CheckboxControl
                checked={mountRemovable}
                ariaLabel="Mount as removable media"
                onChange={event => setMountRemovable(event.currentTarget.checked)}
              />
              <span>Removable media</span>
              <span className="quick-desc">Reports the mounted volume as removable.</span>
            </label>
            <div className="quick-toggle quick-toggle--locked" aria-label="Machine-wide drive mapping enabled">
              <Icon icon="lock" size={14} />
              <span>Machine-wide drive mapping</span>
              <span className="quick-desc">Visible to all users on this PC. Existing file permissions are preserved; restricted files stay restricted.</span>
            </div>
          </div>

          </fieldset>
        </div>

        <div className="mount-dialog-footer">
          <Button
            icon="cross"
            text="CANCEL"
            disabled={mounting}
            onClick={closeMountDialog}
            minimal
            className="modal-cancel-btn"
          />
          {repairOffered && !mounting && <Button text="Repair access and mount" onClick={() => void handleMountVolume(true)} disabled={!canMount} />}
          <Button
            icon="unlock"
            text="MOUNT VOLUME"
            onClick={() => void handleMountVolume()}
            loading={mounting}
            disabled={!canMount}
            className="modal-primary-btn"
          />
        </div>
      </Dialog>

      <Dialog
        isOpen={mountedVolume !== null}
        onClose={() => setMountedVolume(null)}
        title="Encrypted volume mounted"
        className={`mount-result-dialog ${theme === 'light' ? 'light' : ''}`}
      >
        <div className="mount-result-dialog__body">
          <Icon icon="warning-sign" size={28} className="mount-result-dialog__icon" />
          <div>
            <strong>{mountedVolume?.drive} is ready in File Explorer</strong>
            {mountedVolume?.aclAttested ? (
              <p>Private Windows permissions were applied and verified for this encrypted volume.</p>
            ) : (
              <p>This encrypted volume is mounted machine-wide. Existing file permissions are preserved; a writable mount does not override them.</p>
            )}
            <p className="mount-result-dialog__note">Dismount it when you are finished. Signing out of the session that mounted it also closes this shared drive. Windows administrators can still manage this computer.</p>
          </div>
        </div>
        <div className="mount-dialog-footer">
          <Button minimal text="DONE" onClick={() => setMountedVolume(null)} className="modal-cancel-btn" />
          <Button
            icon="folder-open"
            text="OPEN IN FILE EXPLORER"
            onClick={() => void handleOpenMountedVolume()}
            loading={openingMountedVolume}
            className="modal-primary-btn"
          />
        </div>
      </Dialog>
    </>
  );
}

export default VaultPanel;
