// Feeds the rollout store: policy every minute, administrator state every few seconds, and the
// keyboard/mouse activity that keeps an administrator session from timing out. Renders nothing.
import { useEffect, useRef } from "react";
import { listen } from "@tauri-apps/api/event";
import { adminModeLock, adminModeStatus, ADMIN_MODE_EVENT, getEffectivePolicy } from "../hooks/rolloutApi";
import { SETTINGS_CHANGED_EVENT } from "../lib/deviceStateRefresh";
import { getRolloutAccess, setRolloutAdmin, setRolloutPolicy } from "../lib/rolloutStore";
import type { AdminModeStatus, EffectivePolicy } from "../types/rollout";

const POLICY_POLL_MS = 60_000;
const ADMIN_POLL_MS = 10_000;
const ACTIVITY_EVENTS = ["pointerdown", "keydown", "wheel", "pointermove"] as const;

/** Keep the previous object when nothing changed so subscribers do not re-render every poll. */
function keepIfSame<T>(previous: T, next: T): T {
  return JSON.stringify(previous) === JSON.stringify(next) ? previous : next;
}

export default function RolloutBridge() {
  const activitySince = useRef(false);

  useEffect(() => {
    let alive = true;

    const readPolicy = async () => {
      try {
        const next: EffectivePolicy = await getEffectivePolicy();
        if (alive) setRolloutPolicy(keepIfSame(getRolloutAccess().policy, next));
      } catch {
        // A failed read keeps the last known policy; the backend still enforces the real one.
      }
    };
    const readAdmin = async () => {
      const activity = activitySince.current;
      activitySince.current = false;
      try {
        const next: AdminModeStatus = await adminModeStatus(activity);
        if (alive) setRolloutAdmin(keepIfSame(getRolloutAccess().admin, next));
      } catch {
        // Older backend without the command: administrator mode simply stays unavailable.
      }
    };

    void readPolicy().then(readAdmin);
    const policyTimer = window.setInterval(() => void readPolicy(), POLICY_POLL_MS);
    const adminTimer = window.setInterval(() => void readAdmin(), ADMIN_POLL_MS);
    const markActive = () => { activitySince.current = true; };
    ACTIVITY_EVENTS.forEach((name) => window.addEventListener(name, markActive, { passive: true }));

    const unlisteners: Array<() => void> = [];
    const track = (pending: Promise<() => void>) => {
      pending.then((un) => (alive ? unlisteners.push(un) : un())).catch(() => {});
    };
    track(listen<AdminModeStatus>(ADMIN_MODE_EVENT, ({ payload }) => {
      setRolloutAdmin(keepIfSame(getRolloutAccess().admin, payload));
    }));
    // The calculator lock engaging ends an administrator session, as the contract says.
    track(listen("calculator-mode-entered", () => {
      if (getRolloutAccess().adminActive) void adminModeLock("locked").catch(() => {});
    }));
    // Re-read the policy after every settings write: a lock may have just changed.
    track(listen(SETTINGS_CHANGED_EVENT, () => void readPolicy()));

    return () => {
      alive = false;
      window.clearInterval(policyTimer);
      window.clearInterval(adminTimer);
      ACTIVITY_EVENTS.forEach((name) => window.removeEventListener(name, markActive));
      unlisteners.forEach((un) => un());
    };
  }, []);

  return null;
}
