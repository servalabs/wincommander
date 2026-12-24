import { invoke } from "@tauri-apps/api/core";
import { useEffect, useRef, useState } from "react";
import useVisiblePolling from "./useVisiblePolling";

type Contact = { deviceId: string; ms: number | null; serviceState: string; serviceMs: number | null };
function localTime(value: unknown): number | null {
  return typeof value === "number" && Number.isSafeInteger(value) && value > 0 && Number.isFinite(new Date(value).getTime()) ? value : null;
}
export function useFleetServiceContact(deviceId: string) {
  const [contact, setContact] = useState<Contact | null>(null);
  const refreshRef = useRef<(() => Promise<void>) | null>(null);
  useEffect(() => {
    let active = true;
    let pending = false;
    setContact(null);
    async function refresh() {
      if (pending) return;
      pending = true;
      try {
        const result: unknown = await invoke("fleet_service_contact_status", { deviceId });
        const value = result as { observation?: { observed_unix_ms?: unknown }; serviceReachability?: { state?: unknown; observed_unix_ms?: unknown } } | null;
        if (active) setContact({
          deviceId, ms: localTime(value?.observation?.observed_unix_ms),
          serviceState: typeof value?.serviceReachability?.state === "string" ? value.serviceReachability.state : "unconfirmed",
          serviceMs: localTime(value?.serviceReachability?.observed_unix_ms),
        });
      } catch {
        if (active) setContact(null);
      } finally { pending = false; }
    }
    refreshRef.current = refresh;
    void refresh();
    return () => { active = false; refreshRef.current = null; };
  }, [deviceId]);
  useVisiblePolling(() => refreshRef.current?.(), 30_000, { immediate: false });
  return contact?.deviceId === deviceId ? contact : null;
}
