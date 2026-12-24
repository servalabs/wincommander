import { VAULT_MOUNT_REASONS, vaultMountResultLabel } from "@/panels/fleet/vaultAccessTypes";
import type { EncryptionStatus, MountVolumeResult } from "@/hooks/useBackend";

/** Call only after the mount receipt and Windows drive verification succeeded. */
export function confirmedMountObservationError(mount: Pick<MountVolumeResult, "drive" | "internalDrive">, observed: EncryptionStatus | null | undefined): string | null {
  if (!observed || !Array.isArray(observed.volumes)) return "vault_confirmed_mount_list_unavailable";
  return observed.volumes.some(volume => volume.letter === mount.drive && volume.internalDrive === mount.internalDrive && volume.accessible !== false)
    ? null : "vault_confirmed_mount_not_in_list";
}

export function isAuthorizedBulkDismountReceipt(value: unknown): boolean {
  if (!value || typeof value !== "object" || Array.isArray(value)) return false;
  const receipt = value as Record<string, unknown>;
  return receipt.status === "authorized_dismounted" && receipt.state === "unmounted" && receipt.scope === "authorized"
    && typeof receipt.dismounted === "number" && Number.isSafeInteger(receipt.dismounted)
    && receipt.dismounted >= 0 && receipt.dismounted <= 26;
}

export function confirmedBulkDismountMessage(receipt: unknown, observed: EncryptionStatus | null): string {
  if (!isAuthorizedBulkDismountReceipt(receipt)) throw new Error("vault_dismount_readback_unconfirmed");
  // The receipt follows service-side exact-slot readback. A later inventory
  // refresh can fail or observe a new mount without undoing that operation.
  const count = (receipt as { dismounted: number }).dismounted;
  const summary = `${count} encrypted volume(s) dismounted.`;
  if (!observed) return `${summary} The drive list could not be refreshed; check Secure Storage for its latest status.`;
  if (observed.volumes?.length) return `${summary} Other mounted drives remain listed in Secure Storage.`;
  return summary;
}

/** Show only known failure categories, never raw service transport or credential data. */
export function vaultOperationError(error: unknown, operation: "mount" | "dismount" | "open" = "mount"): string {
  const detail = (error instanceof Error ? error.message : typeof error === "string" ? error : "").toLowerCase();
  const cleanupWarning = "Mounting failed and cleanup could not be confirmed. The drive may still be mounted; check Secure Storage before retrying or removing storage.";
  if (detail.includes("vault_service_identity_rejected")) return "The Vault service identity could not be verified. No mount or dismount was started. Use the matching WinCommander repair installer before retrying.";
  if (detail.includes("vault_service_handshake_timeout")) return "The Vault service handshake timed out before the operation was sent. No mount or dismount was started. Refresh status, then retry once the service is ready.";
  if (detail.includes("vault_service_handshake_rejected")) return "The Vault service handshake could not be verified. No mount or dismount was started. Update or repair the matching app, Pro component and service.";
  if (detail.includes("vault_service_unavailable")) return "The Vault service connection could not be opened. No mount or dismount was started. Refresh status; if the connection remains unavailable, repair WinCommander.";
  if (detail.includes("encryption_driver_restart_required:")) return "Save your work and restart Windows to activate the updated encryption driver. You can still dismount existing vaults. Restarting WinCommander alone will not activate the update.";
  if (detail.includes("vault_driver_unavailable")) return "The encryption driver readiness check failed. No successful mount was confirmed. Refresh status; if the driver remains unavailable, repair WinCommander.";
  if (detail.includes("vault_policy_identity_changed")) return "The encrypted file no longer matches its saved Vault permission. Have the authorized owner review that entry in Secure Storage > Vault permissions before mounting.";
  if (detail.includes("vault_policy_unavailable")) return "The saved Vault authorization policy could not be verified. No access was granted. Refresh Vault permissions and have its authorized owner review the policy.";
  if (detail.includes("vault_broker_unavailable")) return "The authorized Vault broker connection could not be opened. No successful mount was confirmed. Refresh status before retrying.";
  if (detail.includes("vault_untracked_mounts")) return "Windows still has an encrypted volume whose WinCommander ownership record is missing. Dismount it with the app that mounted it, or save your work in every signed-in account and restart Windows to release the leftover mount. Signing out or restarting WinCommander alone will not clear it.";
  if (detail.includes("vault_cleanup_failed")) return operation === "dismount"
    ? "Dismount cleanup could not be confirmed. The drive or its mapping may still be in use. Refresh Secure Storage before retrying or removing storage."
    : cleanupWarning;
  if (detail.includes("vault_mount_options_timeout")) return "The Vault service did not finish checking the drive list. No mount was started. Wait for any current operation to finish, then refresh the free letters.";
  if (detail.includes("vault_request_timeout") || detail.includes("pro response timeout")) return "The Vault service did not return an operation result in time. The operation may still be running. Do not submit it again; refresh Secure Storage to check the drive's status first.";
  if (detail.includes("vault_operation_unconfirmed")) return "The connection to the Vault service was interrupted before its result arrived. The operation may have completed. Refresh Secure Storage to check the drive's status before trying again.";
  if (detail.includes("vault_service_busy") || detail.includes("all pipe instances are busy")) return "The Vault service is busy and could not accept this request. Wait for the current operation to finish, then refresh Secure Storage before retrying.";
  if (detail.includes("vault_runtime_update_required")) return "The app, Pro component and Vault service need matching updates. Update or repair them together using the matching installer and Pro release. Reinstalling an older component will not fix this. No mount or dismount was started.";
  if (detail.includes("vault_service_personal_status_invalid")) return "The installed WinCommander app, Pro component and Vault service could not exchange a compatible status result. Update or repair them together, then refresh the mounted-volume status. The current mount or dismount state could not be verified.";
  if (detail.includes("vault_confirmed_mount_list_unavailable")) return "The mount and Windows drive access were confirmed, but the mounted-volume list could not be refreshed. This does not mean mounting failed. Refresh status before using the drive; do not mount it again.";
  if (detail.includes("vault_confirmed_mount_not_in_list")) return "The mount and Windows drive access were confirmed, but the latest volume list no longer shows that same accessible drive. Its state may have changed. Refresh status before using or mounting it again.";
  const partial = detail.match(/(?:^|\s)vault_bulk_dismount_partial:([a-z_]+):(\d+):(\d+)(?:$|\s)/);
  if (partial && VAULT_MOUNT_REASONS.includes(partial[1] as typeof VAULT_MOUNT_REASONS[number])) {
    const dismounted = Number(partial[2]);
    const blocked = Number(partial[3]);
    if (Number.isSafeInteger(dismounted) && Number.isSafeInteger(blocked)) return `${dismounted} encrypted volume(s) dismounted; ${blocked} not confirmed dismounted. ${vaultOperationError(`vault_${partial[1]}`, "dismount")}`;
  }
  if (detail.includes("pro_not_installed")) return "The Pro module is not installed. Open License / Pro and install it before mounting. Activating a licence alone does not install the encryption engine.";
  if (detail.includes("vault_fleet_group_required")) return "Your Windows account does not belong to this Vault's Fleet group. You cannot mount, dismount or edit it. Being a Windows administrator does not grant access. An administrator may only remove its policy while the container is unmounted; this does not unlock its contents.";
  if (detail.includes("vault_owner_required")) return "Only the primary owner can edit this private Vault. Ask its owner to make changes. An administrator may remove the policy only while the Vault is unmounted; this does not unlock its contents.";
  if (detail.includes("vault_mount_readback_unconfirmed")) return "The service has not confirmed that this Vault is mounted for your account. Refresh its status before using the drive. No successful mount was reported.";
  if (detail.includes("vault_dismount_readback_unconfirmed")) return "The service has not confirmed that this Vault was dismounted. Refresh its status before removing the device or changing its policy.";
  const reason = VAULT_MOUNT_REASONS.find(value => new RegExp(`(?:^|[^a-z_])(?:vault_)?${value}(?:$|[^a-z_])`).test(detail));
  if (reason) {
    if (reason === "dismount_failed" && operation === "mount") return cleanupWarning;
    if (reason === "syncthing_profile_unavailable" && operation === "dismount") return "Dismount was stopped because WinCommander could not verify that this Vault's synced folders are safely paused. Its private sync helper could not become ready. Refresh Secure Storage and retry the dismount check. If it still fails, repair this Vault's Sync setup. The Vault was not confirmed dismounted.";
    const label = vaultMountResultLabel({ entry_id: "", state: "failed", presentation: null, drive_letter: null, reason });
    if (reason === "engine_unlock_failed") return `${label}. Check the password, PIM and keyfiles, then try again.`;
    if (reason === "engine_drive_letter_unavailable") return `${label} or reserved by another Vault. Refresh and select a free letter.`;
    if (reason === "caller_access_denied") return "Windows denied this account access inside the mounted Vault. The file permissions stored inside this Vault do not give this account the access it needs, and WinCommander does not repair them automatically. Mount it with a Windows account that was given access. A Vault with saved permissions must be opened from Secure Storage > Vault permissions (My vaults on a standard account).";
    if (reason === "private_owner_required") return "Only this private Vault's registered owner can manage it; administrator access does not replace ownership. Sign in to the owner's Windows account to dismount it. To change its registered owner, dismount it first and have an authorized administrator review Secure Storage > Vault permissions. Changing Windows file ownership does not change the registered Vault owner.";
    if (reason === "policy_access_denied") return `${label} in Secure Storage > Vault permissions (My vaults on a standard account). Changing Windows file ownership does not grant Fleet Vault permission.`;
    return `${label}.`;
  }
  if (detail.includes("vault_policy_managed")) return "This container has saved Vault permissions. Mount it from Secure Storage > Vault permissions (My vaults on a standard account).";
  if (detail.includes("already mounted")) return "This container is already mounted. Open it from the mounted volumes list in Secure Storage.";
  if (detail.includes("letter") && (detail.includes("in use") || detail.includes("reserved") || detail.includes("unavailable"))) return "That drive letter is in use or reserved by another Vault. Refresh and select a free letter.";
  if (detail.includes("access is denied") || detail.includes("access denied")) return "Windows denied access for this account. Ask the item's owner or authorized administrator to review its Windows permissions. Administrator approval does not replace Vault ownership.";
  if (detail.includes("elevation") || detail.includes("administrator privileges")) return "This operation needs administrator approval. Use an administrator account or approve the Windows permission prompt, then retry.";
  if (operation === "open") return "WinCommander could not open this drive for your Windows account. Refresh its mount status and try again.";
  if (operation === "dismount") return "The Vault could not be dismounted. Close files using the drive, refresh its status, and try again.";
  return "The Vault could not be mounted. Check the selected container and refresh its status before retrying. No successful mount was confirmed.";
}

export function selectableDriveLetters(available: readonly string[], reserved: readonly string[] = []): string[] {
  const taken = new Set(reserved.map(letter => letter.replace(/:$/, "").toUpperCase()));
  return [...new Set(available.map(letter => letter.replace(/:$/, "").toUpperCase()))]
    .filter(letter => /^[A-Z]$/.test(letter) && !taken.has(letter));
}
