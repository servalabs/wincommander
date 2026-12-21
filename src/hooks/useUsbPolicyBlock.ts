import { useCallback, useEffect, useRef, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import {
  savePolicyBlockPreference,
  USB_POLICY_BLOCK_SETTING,
  type SavePolicyBlockPreference,
  type UsbPolicyBlockStatus,
} from "../lib/usbPolicyBlock";
import { reportSettingsWriteFailure } from "../lib/settingsWriteRecovery";
import { showInfo, showWarning } from "../utils/toast";
import useVisiblePolling from "./useVisiblePolling";

const message = (reason: unknown) => String(reason).replace(/^Error:\s*/i, "");

/**
 * Lift a block this PC is recorded as having, through the licence-exempt
 * command, then forget the preference. Callers check the record first, so a PC
 * that never used the switch is never sent to the registry.
 */
export async function liftUsbPolicyBlock(save: SavePolicyBlockPreference): Promise<void> {
  await invoke("stop_usb_policy_block");
  await savePolicyBlockPreference(save, false);
}

/**
 * A lapsed licence must not leave a machine-wide removable-disk block behind.
 * Runs only when the saved preference says the block was turned on.
 */
export function useUsbPolicyBlockLapse(
  entitlementLoading: boolean,
  hasPaid: boolean,
  saved: boolean,
  save: SavePolicyBlockPreference,
): void {
  useEffect(() => {
    if (entitlementLoading || hasPaid || !saved) return;
    void liftUsbPolicyBlock(save).then(
      () => showInfo("Windows policy blocking of removable disks was turned off because there is no active Pro licence."),
      (reason) => showWarning(`Windows policy blocking of removable disks may still be on. Open WinCommander as administrator to lift it. Reason: ${message(reason).slice(0, 160)}`, 12_000),
    );
  }, [entitlementLoading, hasPaid, saved, save]);
}

/** The switch's live state: what the sidecar and Windows report, and changes to it. */
export default function useUsbPolicyBlock(
  hasPaid: boolean,
  proInstalled: boolean,
  save: SavePolicyBlockPreference,
) {
  const [status, setStatus] = useState<UsbPolicyBlockStatus | null>(null);
  const [readError, setReadError] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [note, setNote] = useState<string | null>(null);
  const [registryLocked, setRegistryLocked] = useState(false);
  const [busy, setBusy] = useState(false);
  // Only the newest read may land, so a slow poll cannot undo a later change.
  const latestRead = useRef(0);

  const refresh = useCallback(async () => {
    const read = ++latestRead.current;
    const lock = await invoke<{ locked?: boolean; confirmed?: boolean } | null>("get_policy_lock", {
      path: USB_POLICY_BLOCK_SETTING,
    }).catch(() => null);
    let next: UsbPolicyBlockStatus | null = null;
    let failure: string | null = null;
    if (hasPaid && proInstalled) {
      try {
        next = await invoke<UsbPolicyBlockStatus>("usb_policy_block_status");
      } catch (reason) {
        failure = message(reason);
      }
    }
    if (read !== latestRead.current) return;
    setRegistryLocked(lock?.locked === true || lock?.confirmed === false);
    setStatus(next);
    setReadError(failure);
  }, [hasPaid, proInstalled]);

  useVisiblePolling(refresh, 10_000, { immediate: false });
  useEffect(() => { void refresh(); }, [refresh]);

  const change = useCallback(async (on: boolean) => {
    setBusy(true);
    setError(null);
    setNote(null);
    latestRead.current += 1;
    try {
      const result = await invoke<{ active?: boolean | null; detail?: { note?: string } } | null>(
        "set_usb_policy_block",
        { enabled: on },
      );
      // Without a licence there is no read-back afterwards, so report this one.
      const unread = !on && !hasPaid
        ? result?.active === false
          ? "Turned off. Windows no longer reports removable disks blocked."
          : "Turn-off accepted, but Windows may still be blocking removable disks."
        : null;
      setNote(result?.detail?.note || unread);
      await savePolicyBlockPreference(save, on).catch(reportSettingsWriteFailure);
    } catch (reason) {
      setError(message(reason));
    } finally {
      await refresh();
      setBusy(false);
    }
  }, [hasPaid, refresh, save]);

  return { status, readError, error, note, registryLocked, busy, change };
}
