import { lazy, Suspense, useEffect } from "react";
import { useAppState } from "../context/AppContext";
import useEntitlements from "../hooks/useEntitlements";
import useRdpIdleDisconnect from "../hooks/useRdpIdleDisconnect";
import useOpenLatch from "../hooks/useOpenLatch";
import { importPanelWithRetry } from "../lib/panelLoading";

const RdpIdleWarningDialog = lazy(importPanelWithRetry(() => import("./RdpIdleWarningDialog")));

/**
 * RDP idle disconnect (Idle Session Monitor). Runs globally so the warning
 * dialog appears on any panel. Paid feature: gated by useEntitlements so a
 * free user with the toggle persisted from a prior trial doesn't keep getting
 * auto-disconnected. It lives in a leaf because the hook ticks state every
 * second while enabled; at the app root that re-rendered the whole tree.
 */
export default function RdpIdleMonitor() {
  const { appSettings } = useAppState();
  const { hasPaid, isLoading: entitlementLoading } = useEntitlements();
  const rdpIdleEnabledIdeal = appSettings?.ideal?.privacy?.tracking?.rdpIdleDisconnectEnabled ?? false;
  const rdpIdleEnabled   = hasPaid && rdpIdleEnabledIdeal;
  const rdpIdleTimeout   = appSettings?.ideal?.privacy?.tracking?.rdpIdleDisconnectTimeout ?? 120;
  const rdpIdleWarningSeconds = Math.max(5, appSettings?.ideal?.privacy?.tracking?.rdpIdleWarningSeconds ?? 5);
  const rdpClearCache    = appSettings?.ideal?.privacy?.tracking?.rdpClearCacheOnDisconnect ?? true;
  const rdpRemoveCreds   = appSettings?.ideal?.privacy?.tracking?.rdpRemoveCredsOnDisconnect ?? false;
  const rdpDismountVaultsCfg = appSettings?.ideal?.privacy?.tracking?.rdpDismountVaultsOnDisconnect ?? false;
  const rdpIdleDisabledReason = !rdpIdleEnabledIdeal
    ? "toggle off"
    : entitlementLoading
      ? "waiting for entitlement check"
      : !hasPaid
        ? "paid entitlement missing"
        : "disabled";
  const rdpIdle = useRdpIdleDisconnect(
    rdpIdleEnabled,
    rdpIdleTimeout,
    rdpIdleWarningSeconds,
    rdpClearCache,
    rdpRemoveCreds,
    false,
    rdpDismountVaultsCfg,
    rdpIdleDisabledReason,
  );

  useEffect(() => {
    console.log("[RdpIdle] Gate", {
      enabled: rdpIdleEnabled,
      toggle: rdpIdleEnabledIdeal,
      hasPaid,
      entitlementLoading,
      timeoutSeconds: rdpIdleTimeout,
      reason: rdpIdleEnabled ? "started" : rdpIdleDisabledReason,
    });
  }, [rdpIdleEnabled, rdpIdleEnabledIdeal, hasPaid, entitlementLoading, rdpIdleTimeout, rdpIdleDisabledReason]);

  const rdpIdleDialogMounted = useOpenLatch(rdpIdle.warningActive);

  return (
    <Suspense fallback={null}>
      {rdpIdleDialogMounted && <RdpIdleWarningDialog
        isOpen={rdpIdle.warningActive}
        secondsLeft={rdpIdle.warningSecondsLeft}
        idleSeconds={rdpIdle.secondsSinceActivity}
        timeoutSeconds={rdpIdleTimeout}
        warningWindowSeconds={rdpIdleWarningSeconds}
        onDismiss={rdpIdle.snooze}
      />}
    </Suspense>
  );
}
