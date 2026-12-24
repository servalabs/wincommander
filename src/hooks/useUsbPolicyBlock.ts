import { useCallback, useEffect, useRef, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import {
  turnOffNote,
  USB_POLICY_BLOCK_SETTING,
  type UsbPolicyBlockResult,
  type UsbPolicyBlockStatus,
  type UsbPolicyLock,
} from "../lib/usbPolicyBlock";
import { showInfo, showWarning } from "../utils/toast";
import { useLicenseQuery } from "./queries/useLicenseQuery";
import useVisiblePolling from "./useVisiblePolling";

const message = (reason: unknown) => String(reason).replace(/^Error:\s*/i, "");

const liftFailed = (reason: unknown) => {
  const advice = message(reason).includes("PRO_NOT_INSTALLED")
    ? "Install WinCommander Pro to lift it."
    : `Turn it off under USB Protection, with WinCommander running as administrator. Reason: ${message(reason).slice(0, 160)}`;
  showWarning(`Windows policy blocking of removable disks may still be on. ${advice}`, 12_000);
};

/** Turn the block off through the licence-exempt command and say so if it fails. */
export async function liftUsbPolicyBlock(): Promise<boolean> {
  try {
    await invoke("stop_usb_policy_block");
    return true;
  } catch (reason) {
    liftFailed(reason);
    return false;
  }
}

/**
 * A lapsed licence must not leave a machine-wide removable-disk block behind.
 * Acts only on an answered licence check, and only when the block was recorded.
 */
export function useUsbPolicyBlockLapse(
  hasPaid: boolean,
  saved: boolean,
  refreshSettings: () => Promise<void>,
): void {
  // A failed licence query leaves no answer, which is not a lapse.
  const answered = useLicenseQuery().data !== undefined;
  useEffect(() => {
    if (!answered || hasPaid || !saved) return;
    void liftUsbPolicyBlock().then(async (lifted) => {
      if (!lifted) return;
      showInfo("Windows policy blocking of removable disks was turned off because there is no active Pro licence.");
      await refreshSettings();
    });
  }, [answered, hasPaid, saved, refreshSettings]);
}

/** The switch's live state: what the sidecar and Windows report, and changes to it. */
export default function useUsbPolicyBlock(
  hasPaid: boolean,
  proInstalled: boolean,
  refreshSettings: () => Promise<void>,
) {
  const [status, setStatus] = useState<UsbPolicyBlockStatus | null>(null);
  const [readError, setReadError] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [note, setNote] = useState<{ text: string; warn: boolean } | null>(null);
  const [lock, setLock] = useState<UsbPolicyLock | null>(null);
  const [busy, setBusy] = useState(false);
  // Only the newest read may land, so a slow poll cannot undo a later change.
  const latestRead = useRef(0);

  const refresh = useCallback(async () => {
    const read = ++latestRead.current;
    const nextLock = await invoke<UsbPolicyLock | null>("get_policy_lock", {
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
    setLock(nextLock);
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
      const result = await invoke<UsbPolicyBlockResult | null>("set_usb_policy_block", { enabled: on });
      setNote(on ? null : turnOffNote(result, hasPaid && proInstalled));
    } catch (reason) {
      setError(message(reason));
    } finally {
      // The command records the choice itself; re-read it.
      await refreshSettings().catch(() => {});
      await refresh();
      setBusy(false);
    }
  }, [hasPaid, proInstalled, refresh, refreshSettings]);

  return { status, readError, error, note, lock, busy, change };
}
