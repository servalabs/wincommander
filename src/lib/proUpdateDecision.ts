import type { ProInstallStatus, ProManifest } from "../hooks/useProInstall";
import { parseProReleaseVersion } from "./proReleaseCompatibility";

/** Hash differences identify different builds, not which build is newer. */
export function shouldAutomaticallyReplacePro(
  status: Pick<ProInstallStatus, "installed" | "local_version" | "local_sha256"> | null,
  manifest: Pick<ProManifest, "version" | "sha256"> | null,
): boolean {
  if (!status?.installed || !manifest?.sha256) return false;
  const installed = parseProReleaseVersion(status.local_version);
  const offered = parseProReleaseVersion(manifest.version);
  if (!installed || !offered) return false;
  if (status.local_sha256?.toLowerCase() === manifest.sha256.toLowerCase()) return false;
  for (let index = 0; index < 4; index++) {
    const currentPart = installed[index] ?? 0;
    const offeredPart = offered[index] ?? 0;
    if (offeredPart !== currentPart) return offeredPart > currentPart;
  }
  return false;
}

/**
 * Probes the update flow needs. Only the visible flow can add a Defender
 * exclusion; the background flow replaces an approved install and never reads
 * Defender, so it must not start that probe on every launch.
 */
export function updateFlowProbePolicy(
  canUpdatePro: boolean,
  automaticProInstallConsent: boolean | null,
): { status: boolean; manifest: boolean; defender: boolean } {
  return {
    status: canUpdatePro,
    manifest: canUpdatePro,
    defender: canUpdatePro && automaticProInstallConsent !== false,
  };
}
