// One shared copy of the rollout state (effective policy + administrator session) for every screen.
// A module store, not a context: AppContext, the sidebar and plain functions all read it.
import { useMemo, useSyncExternalStore } from "react";
import type { AdminModeStatus, EffectivePolicy } from "../types/rollout";
import { ACCESS_OPEN, deriveAccess, NO_ADMIN, NO_POLICY, type RolloutAccess } from "./rolloutPolicy";

interface RolloutState {
  policy: EffectivePolicy;
  admin: AdminModeStatus;
}

let state: RolloutState = { policy: NO_POLICY, admin: NO_ADMIN };
let access: RolloutAccess = ACCESS_OPEN;
const listeners = new Set<() => void>();

function publish(next: RolloutState) {
  if (next.policy === state.policy && next.admin === state.admin) return;
  state = next;
  access = deriveAccess(next.policy, next.admin);
  listeners.forEach((listener) => listener());
}

export const setRolloutPolicy = (policy: EffectivePolicy) => publish({ ...state, policy });
export const setRolloutAdmin = (admin: AdminModeStatus) => publish({ ...state, admin });
export const getRolloutAccess = (): RolloutAccess => access;
export const resetRolloutStore = () => publish({ policy: NO_POLICY, admin: NO_ADMIN });

function subscribe(listener: () => void) {
  listeners.add(listener);
  return () => listeners.delete(listener);
}

/** Policy and administrator state, derived once per change. */
export function useRolloutAccess(): RolloutAccess {
  return useSyncExternalStore(subscribe, getRolloutAccess, getRolloutAccess);
}

/** Convenience for components that only need one answer; re-renders only when it changes. */
export function useRolloutSelector<T>(select: (access: RolloutAccess) => T): T {
  const current = useRolloutAccess();
  return useMemo(() => select(current), [current, select]);
}
