import { vaultPolicyFromOwnerFragment, type VaultOwnerPolicyFragment } from "../fleet/vaultAccessTypes";

// Saved canonical paths carry the extended-length prefix; a picked path does not.
const comparablePath = (path: string) => path.trim().replace(/\//g, "\\").toLowerCase()
  .replace(/^\\\\\?\\unc\\/, "\\\\").replace(/^\\\\\?\\/, "");

/**
 * Repair is offered only to an elevated administrator, the only caller the
 * service repairs for and the only one that reads the whole saved list, for a
 * denied writable mount of a container that no saved Vault permission lists.
 * A failed permission read offers nothing. The service repeats the check by
 * path and by file identity before it repairs anything.
 */
export async function shouldOfferAccessRepair(
  attempt: { errorCode: string; containerPath: string; readOnly: boolean; administrator: boolean },
  readSavedPermissions: () => Promise<VaultOwnerPolicyFragment>,
): Promise<"offer" | "listed" | "no"> {
  if (attempt.errorCode !== "VLT.ACL.CALLER_ACCESS_DENIED" || attempt.readOnly || !attempt.administrator) return "no";
  try {
    const policy = vaultPolicyFromOwnerFragment(await readSavedPermissions());
    const wanted = comparablePath(attempt.containerPath);
    const listed = policy?.entries.some(entry =>
      [entry.container_path, entry.canonical_container_path].some(path => path && comparablePath(path) === wanted));
    return listed ? "listed" : "offer";
  } catch {
    return "no";
  }
}
