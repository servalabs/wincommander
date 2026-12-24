// src/components/BackgroundPollers.tsx
//
// BackgroundPollers — low-frequency background event listeners/tasks.
// Renders nothing (returns null). Mounted once inside AppContent.
//
// REFACTORED: All polling intervals have been moved to useActivePanelPoller.
// This component now only handles:
//   1. Tauri event listeners (shred-requested, tray-shield-toggle-requested)
//   2. DOM event listeners (apps-install-missing)
//   3. Auto-start ActivityWatch when a complete local install is detected
//   4. Quiet-mode supervisor tick for ActivityWatch headless components
//
// REMOVED (moved to useActivePanelPoller + Rust sysinfo):
//   - systemPollInterval (3s refreshSystem)  → Rust get_live_metrics + active-panel poll
//   - shieldInterval (60s pollShield)        → event-driven (tray label updated at start/stop)
//   - broad productivity polling → quiet-mode-only maintenance below

import { useEffect, useRef } from "react";
import { listen } from "@tauri-apps/api/event";
import { invoke } from "@tauri-apps/api/core";
import useBackend, { executeBackendCommand } from "../hooks/useBackend";
import { useAppState } from "../context/AppContext";
import useEntitlements from "../hooks/useEntitlements";
import { isModuleEnabled } from "../types/modules";
import { showWarning, showError, showSuccess } from "../utils/toast";
import { recordEvidence } from "../lib/evidence";
import { preloadOnboardingExperience } from "../lib/onboardingExperience";
import { preloadDiskCleanupScheduleStatus } from "../panels/maintenance/diskCleanupScheduleState";
import { savedRamDiskMountRequest } from "../lib/ramDisk";
import useAutoHeal from "../hooks/useAutoHeal";
import useAdoptCurrentState from "../hooks/useAdoptCurrentState";
import { fleetShieldDelayPolicyActive, fleetShieldDetectorPolicyActive, privacyShieldDetectorGaze, privacyShieldBlurTriggers, privacyShieldLookAwayDelay, resolvePrivacyShieldMode } from "../lib/privacyShieldMode";
import {
  localShieldFleetEnabled,
  resolveFleetPrivacyShieldControl,
  resolveLocalFleetPrivacyShieldControl,
} from "../lib/fleetPrivacyShieldControl";
import { newDiagnosticOperationId, recordDiagnostic } from "../lib/diagnostics";
import { decoyEventLabel, decoyEventToast } from "../lib/decoyEventPresentation";
import type { PanelId } from "../types/panels";

interface PasteMonitorDetected {
  pattern: string;
  /** "warning" for credential leaks, "danger" for malicious commands. */
  severity?: string;
  detected_at: string;
}

function formatPasteDangerMessage(pattern: string): string {
  const isPowerShell = /powershell|encodedcommand|executionpolicy|pwsh/i.test(pattern);
  if (isPowerShell) {
    return `Dangerous PowerShell command copied (${pattern}). Do not paste it into Win+R, Terminal, or PowerShell. Clear the clipboard unless you wrote this command yourself.`;
  }
  return `Suspicious clipboard content (${pattern}). Do not paste this into Win+R, PowerShell, or any terminal. This looks like a ClickFix/pastejacking trick.`;
}

interface DecoyAccessed {
  path: string;
  /** "opened" is audited access; all other values are filesystem changes. */
  kind: string;
  detected_at: string;
}

interface RansomwareDetected {
  count: number;
  window_seconds: number;
  sample_paths: string[];
  detected_at: string;
  // v2 (Pro ETW) attribution — absent on the notify fallback path.
  pid?: number;
  image_name?: string;
  image_path?: string;
  action_taken?: string;
}

interface CoercionPhraseFired {
  label: string;
  detected_at: string;
}

interface RemoteAccessDetected {
  tool: string;
  confidence?: "info" | "high";
  reason?: string;
  port?: number;
  peer?: string;
  logHint?: string;
  detectedAt: string;
}

interface ScreenCaptureDetected {
  tool: string;
  processName: string;
  confidence: string;
  detectedAt: string;
}

interface DriverProblemDetected {
  name: string;
  class: string;
  problemCode: number | null;
  problemText: string;
  severity: string;
  instanceId: string;
  detectedAt: string;
}

interface BackgroundPollersProps {
  /** Called when a shred event arrives — provides the file path(s) to shred */
  onShredRequest: (payload: string | string[]) => void;
  /** Called to navigate to a different panel (e.g. apps-install-missing) */
  onPanelChange: (panel: PanelId) => void;
}

export default function BackgroundPollers({
  onShredRequest,
  onPanelChange,
}: BackgroundPollersProps) {
  useAutoHeal();
  useAdoptCurrentState();
  const { startPrivacyShield, invokeProductivityEngineMaintenance, testRamDiskInstalled, createRamDisk, getAIDependenciesStatus, getUserProfiles, getAutoEraseSchedules } = useBackend();
  const { appSettings, startupComplete } = useAppState();
  const { hasPaid } = useEntitlements();
  const modules = appSettings?.app?.modules;
  const productivityQuietManaged = appSettings?.ideal?.identity?.hideBackendAppsList?.includes("productivityEngine") === true;
  // RAM disk autostart config — user opt-in toggle plus per-disk spec.
  // Off by default; when on, the autostart effect below creates the
  // disk on splash-complete if it isn't already mounted at that letter.
  // Lives in app.vault (alongside defaultMountLetter / recentPaths),
  // not ideal/current — it's a preference, not a system-state mirror.
  const ramdiskAutostart = appSettings?.app?.vault?.ramdiskAutostart;
  const privacyShieldAutostart = appSettings?.ideal?.privacy?.privacyShield?.autostart === true;
  const fleetPrivacyShield = appSettings?.app?.fleet?.enabled === true
    && (appSettings?.ideal?.privacy?.privacyShield?.fleetManaged === true
      || appSettings?.app?.fleet?.privacyShieldSessionOwned === true);

  // Keep the changing values in refs so the listener-registration effect below
  // can read them WITHOUT depending on appSettings — otherwise every settings
  // write tore down + re-registered all 11 Tauri listeners (UI-freeze contributor)
  // and opened the async-unlisten race that throws the "reading 'handlerId'"
  // rejection. The effect now registers once.
  const modulesRef = useRef(modules);
  const productivityQuietManagedRef = useRef(productivityQuietManaged);
  const ramdiskAutostartRef = useRef(ramdiskAutostart);
  const privacyShieldAutostartRef = useRef(privacyShieldAutostart);
  const hasPaidRef = useRef(hasPaid);
  const appSettingsRef = useRef(appSettings);
  // The parent passes new callback identities whenever its own state changes.
  // Reading them through refs keeps the registration effect below from
  // tearing down and re-adding every native listener for each such change.
  const onPanelChangeRef = useRef(onPanelChange);
  const onShredRequestRef = useRef(onShredRequest);
  onPanelChangeRef.current = onPanelChange;
  onShredRequestRef.current = onShredRequest;
  // Startup one-shots run once per app session even if the effect restarts.
  const driverScanRanRef = useRef(false);
  const ramdiskAutostartRanRef = useRef(false);
  const privacyShieldAutostartRanRef = useRef(false);
  const onboardingPreloadStartedRef = useRef(false);
  const diskCleanupStatusPreloadStartedRef = useRef(false);
  useEffect(() => {
    modulesRef.current = modules;
    productivityQuietManagedRef.current = productivityQuietManaged;
    ramdiskAutostartRef.current = ramdiskAutostart;
    privacyShieldAutostartRef.current = privacyShieldAutostart;
    hasPaidRef.current = hasPaid;
    appSettingsRef.current = appSettings;
  }, [modules, productivityQuietManaged, ramdiskAutostart, privacyShieldAutostart, hasPaid, appSettings]);

  // Warm the first-run actions in the background once settings are ready.
  // The helper is read-only and deduplicates its browser inventory request;
  // this never changes browser policy or starts a lockdown operation.
  useEffect(() => {
    if (!startupComplete || !appSettings || onboardingPreloadStartedRef.current) return;
    onboardingPreloadStartedRef.current = true;
    void preloadOnboardingExperience().catch(() => {});
  }, [appSettings, startupComplete]);

  // Read the Windows cleanup schedule and account coverage after the startup
  // burst has settled. Maintenance's Storage card shares this cache, so its
  // schedule status is ready by the first visit without delaying startup.
  useEffect(() => {
    if (!startupComplete || diskCleanupStatusPreloadStartedRef.current) return;
    const timer = window.setTimeout(() => {
      diskCleanupStatusPreloadStartedRef.current = true;
      void preloadDiskCleanupScheduleStatus({
        getProfiles: getUserProfiles,
        getSchedules: getAutoEraseSchedules,
      }).catch(() => {});
    }, 10_000);
    return () => window.clearTimeout(timer);
  }, [getAutoEraseSchedules, getUserProfiles, startupComplete]);

  // Fleet command application and ownership reports are handled by the native
  // supervisor under its machine lock. Keep only the existing minute quota
  // charge here; the native supervisor observes exhaustion and performs Stop.
  useEffect(() => {
    if (!fleetPrivacyShield) return;
    const charge = async () => {
      if (appSettingsRef.current?.app?.fleet?.privacyShieldSessionOwned !== true) return;
      try {
        const status = await executeBackendCommand<{ running?: boolean }>("Get-PrivacyShieldStatus");
        if (status.success && status.data?.running === true) {
          await invoke("consume_shield_minutes", { minutes: 1.0 });
        }
      } catch { /* Retry on the next quota interval. */ }
    };
    const interval = setInterval(() => { void charge(); }, 60_000);
    return () => clearInterval(interval);
  }, [fleetPrivacyShield]);

  // Buffers for batching rapid-fire shred-requested events. When a user
  // shift/ctrl-selects N files in Explorer and picks "Shred with
  // WinCommander", the shell launches the exe once per file, so we
  // receive N separate events in <250ms. Without buffering, each event
  // would re-open the dialog and only the last path would survive. The
  // buffer collects all paths arriving within the debounce window and
  // hands the full array to the dialog in one shot.
  const shredBuffer = useRef<string[]>([]);
  const shredTimer = useRef<ReturnType<typeof setTimeout> | null>(null);

  useEffect(() => {
    // ── Event: navigate to Apps panel ────────────────────────────────────
    const handleAppsInstallMissing = () => onPanelChangeRef.current("apps");
    window.addEventListener("apps-install-missing", handleAppsInstallMissing as EventListener);
    const handleOpenPackageUpdates = () => {
      window.__pendingAppsPackageUpdates = true;
      onPanelChangeRef.current("apps");
      requestAnimationFrame(() => window.dispatchEvent(new Event("apps-package-updates-ready")));
    };
    window.addEventListener("apps-open-package-updates", handleOpenPackageUpdates);

    // ── Tauri event: shred file from context menu ─────────────────────────
    // Gate: only act if the cleanup module is enabled.
    // Multi-select: Explorer fires N rapid events for N selected files
    // (one process launch per file via the registry "%1" command). We
    // batch them into a single onShredRequest call so the dialog opens
    // once with all paths pre-populated.
    const unlistenShred = listen<string | string[]>("shred-requested", (event) => {
      if (!isModuleEnabled(modulesRef.current, 'cleanup')) return;
      const incoming = Array.isArray(event.payload) ? event.payload : [event.payload];
      // De-dupe as we go — Explorer occasionally emits the same path twice
      // when the same file is selected via different gestures.
      for (const p of incoming) {
        if (p && !shredBuffer.current.includes(p)) shredBuffer.current.push(p);
      }
      if (shredTimer.current) clearTimeout(shredTimer.current);
      shredTimer.current = setTimeout(() => {
        const paths = shredBuffer.current;
        shredBuffer.current = [];
        shredTimer.current = null;
        if (paths.length > 0) onShredRequestRef.current(paths);
      }, 500);
    });

    // ── Tauri event: tray shield toggle ───────────────────────────────────
    // Fires when user clicks "Enable Shield" in the system tray menu.
    // Gate: only act if the privacyShield module is enabled.
    const unlistenTrayShield = listen("tray-shield-toggle-requested", async () => {
      const operationId = newDiagnosticOperationId("privacy_shield");
      // Do not use the legacy `fleetManaged` policy flag as a permanent tray
      // lock. Fleet Stop deliberately leaves that compatibility flag in place,
      // but its explicit `enabled: false` desired state releases the Shield
      // back to this device. Refresh the dedicated state before deciding so a
      // just-delivered Fleet Start still cannot be bypassed through the tray.
      const settings = appSettingsRef.current;
      const shieldSettings = settings?.ideal?.privacy?.privacyShield;
      let fleetEnabled = settings?.app?.fleet?.enabled === true;
      let desiredState = settings?.app?.fleet?.shieldDesiredState ?? null;
      if (fleetEnabled) {
        const binding = await invoke("fleet_machine_trust_status").catch(() => null);
        fleetEnabled = localShieldFleetEnabled(fleetEnabled, binding);
      }
      if (fleetEnabled) {
        try {
          desiredState = await invoke<typeof desiredState>("fleet_sync_shield_state");
        } catch {
          // Preserve the last authenticated read-back when the refresh is
          // temporarily unavailable; the regular Fleet supervisor retries it.
        }
      }
      const fleetControl = resolveFleetPrivacyShieldControl({
        fleetEnabled,
        legacyManaged: shieldSettings?.fleetManaged === true,
        legacyMonitoringEnabled: shieldSettings?.fleetMonitoringEnabled === true,
        desiredState,
      });
      const localControl = resolveLocalFleetPrivacyShieldControl({
        running: false,
        sessionOwned: false,
        fleetControl,
      });
      if (localControl.startLocked) {
        recordDiagnostic({ operationId, feature: "privacy_shield", action: "tray_start", stage: "authorization",
          lifecycle: "acknowledged", outcome: "failed", errorCode: "PSH.FLEET.MANAGED", severity: "warn",
          retryability: "never", suggestedNextAction: "contact_administrator", privacyClass: "restricted",
          context: { state: "fleet_start_active" } });
        showWarning("Privacy Shield was started by Fleet and cannot be changed locally.");
        return;
      }
      if (!isModuleEnabled(modulesRef.current, 'privacyShield')) return;
      try {
        recordDiagnostic({ operationId, feature: "privacy_shield", action: "tray_start", stage: "request",
          lifecycle: "requested", outcome: "started", severity: "info", retryability: "automatic",
          suggestedNextAction: "await_result", privacyClass: "restricted", context: { state: "requested" } });
        const shield = appSettingsRef.current?.ideal?.privacy?.privacyShield;
        const mode = resolvePrivacyShieldMode({ fleetManaged: false, localMode: shield?.notifyMode });
        const detectorTriggers = {
          gaze: shield?.gazeDetectionEnabled ?? true,
          faces: shield?.antiPeepingEnabled ?? true,
          device: shield?.cameraHunterEnabled ?? true,
        };
        const blurTriggers = privacyShieldBlurTriggers(mode, detectorTriggers);
        const res = await startPrivacyShield(0, privacyShieldDetectorGaze(detectorTriggers.gaze, shield, fleetShieldDetectorPolicyActive(fleetEnabled, appSettingsRef.current?.policy?.lockedPaths)), detectorTriggers.faces, detectorTriggers.device, false, false, shield?.modelSize ?? "medium", shield?.confidenceThreshold ?? 0.5, shield?.blurOpacity ?? 200, shield?.wakeDelaySeconds ?? 150, shield?.deviceWakeMultiplier ?? 5, shield?.multiFaceWakeMultiplier ?? 5, shield?.detectionBufferFrames ?? 2, shield?.captureSpeed ?? 1, blurTriggers.gaze, blurTriggers.faces, blurTriggers.device, privacyShieldLookAwayDelay(shield, fleetShieldDelayPolicyActive(fleetEnabled, appSettingsRef.current?.policy?.lockedPaths), appSettingsRef.current?.app?.localPrivacyShieldLookAwayDelaySeconds));
        if (res.success) {
          await invoke("update_tray_shield_label", { running: true });
          recordDiagnostic({ operationId, feature: "privacy_shield", action: "tray_start", stage: "process",
            lifecycle: "applied", outcome: "succeeded", severity: "info", retryability: "never",
            suggestedNextAction: "none", privacyClass: "restricted", context: { state: "running" } });
          showSuccess("Privacy Shield enabled.");
        } else {
          await invoke("update_tray_shield_label", { running: false }).catch(() => {});
          // Toggle result → Notifications tab, not System Alerts.
          recordDiagnostic({ operationId, feature: "privacy_shield", action: "tray_start", stage: "process",
            lifecycle: "applied", outcome: "failed", errorCode: "PSH.START.FAILED", severity: "error",
            retryability: "manual", suggestedNextAction: "review_status", privacyClass: "restricted",
            context: { state: "start_failed" } });
          showError(res.error || "Failed to start Privacy Shield.", undefined, { kind: "notification" });
        }
      } catch {
        await invoke("update_tray_shield_label", { running: false }).catch(() => {});
        recordDiagnostic({ operationId, feature: "privacy_shield", action: "tray_start", stage: "process",
          lifecycle: "applied", outcome: "failed", errorCode: "PSH.START.FAILED", severity: "error",
          retryability: "automatic", suggestedNextAction: "retry", privacyClass: "restricted",
          context: { state: "start_failed" } });
        showError("Failed to start Privacy Shield.", undefined, { kind: "notification" });
      }
    });
    const unlistenFleetShieldDenied = listen("fleet-privacy-shield-control-denied", () => {
      recordDiagnostic({ feature: "privacy_shield", action: "fleet_control", stage: "authorization",
        lifecycle: "acknowledged", outcome: "failed", errorCode: "PSH.FLEET.MANAGED", severity: "warn",
        retryability: "never", suggestedNextAction: "contact_administrator", privacyClass: "restricted",
        context: { state: "fleet_managed" } });
      showWarning("Privacy Shield was started by Fleet and can only be stopped by a Fleet administrator.");
    });
    const unlistenShieldStopUnconfirmed = listen("privacy-shield-stop-unconfirmed", () => {
      showWarning("Privacy Shield could not be confirmed stopped. Check its status and try again.");
    });
    // The Fleet master policy sends only an alarm class and small counters —
    // never a clipboard pattern, process/tool name, path, peer, SSID, or
    // device name. Pro validates this closed shape again before queueing.
    const reportConfiguredFleetAlert = (
      alertType: string,
      detail: Record<string, string | number>,
      monitorReportingEnabled = false,
    ) => {
      if (appSettingsRef.current?.ideal?.security?.requireAllDeviceAlertsInFleet !== true
          && !monitorReportingEnabled) return;
      invoke("fleet_report_local_alert", { alertType, detail }).catch(() => {
        // A Fleet outage must never interfere with the local protection or toast.
      });
    };

    // ── Tauri event: F-1 paste monitor detected ─────────────────────────
    // Fires when the clipboard watcher matches a credential or malicious
    // -command pattern. Show a non-blocking toast — warning (yellow) for
    // credential leaks, error (red) for malicious commands. No clipboard
    // CONTENT is in the payload — only the pattern's display name like
    // "AWS Access Key" or "PowerShell encoded payload".
    const unlistenPasteMonitor = listen<PasteMonitorDetected>(
      "paste-monitor-detected",
      (event) => {
        const pattern = event.payload?.pattern ?? "credential";
        const severity = event.payload?.severity ?? "warning";
        recordDiagnostic({ feature: "clipboard", action: "paste_detection", stage: "monitor",
          lifecycle: "verified", outcome: "succeeded", severity: severity === "danger" ? "critical" : "warn",
          retryability: "never", suggestedNextAction: "review_status", privacyClass: "restricted",
          context: { reason_category: severity === "danger" ? "dangerous_paste" : "credential_pattern", state: "detected" } });
        recordEvidence("monitor", severity === "danger" ? "danger" : "warn", `Clipboard monitor: ${pattern}`);
        if (severity === "danger") {
          // ClickFix / pastejacking — the user is being actively
          // social-engineered to paste this somewhere. Use the loudest
          // toast we have + unambiguous "do NOT paste" copy.
          showError(formatPasteDangerMessage(pattern), 12_000);
        } else {
          showWarning(
            `Looks like you copied a ${pattern} — be careful where you paste it.`,
          );
        }
        reportConfiguredFleetAlert(
          "clipboard_guard",
          { class: "local_match", severity: severity === "danger" ? "danger" : "warning" },
          appSettingsRef.current?.ideal?.privacy?.clipboard?.pasteMonitorReportToFleet === true,
        );
      },
    );

    // ── Tauri event: F-2 decoy file accessed ─────────────────────────────
    // An audited "opened" proves a file open/access. Filesystem watcher events
    // prove only a change, rename, or removal. Keep that distinction visible:
    // a change must never be presented as evidence of an open.
    const unlistenDecoy = listen<DecoyAccessed>(
      "decoy-accessed",
      (event) => {
        const fullPath = event.payload?.path ?? "decoy";
        const kind = event.payload?.kind;
        const label = decoyEventLabel(kind);
        // Strip to basename for toast brevity; full path lives in the
        // Privacy panel's recent log.
        const baseName = fullPath.split(/[/\\]/).filter(Boolean).pop() ?? fullPath;
        recordDiagnostic({ feature: "decoy", action: "file_detection", stage: "monitor",
          lifecycle: "verified", outcome: "succeeded", severity: "critical", retryability: "never",
          suggestedNextAction: "review_status", privacyClass: "local_sensitive",
          context: { reason_category: "decoy_access", state: "detected" } });
        recordEvidence("monitor", "danger", `Decoy file ${label}: ${baseName}`, fullPath);
        showError(
          `⚠ ${decoyEventToast(kind, baseName)}`,
          15_000,
        );
      },
    );

    // ── Tauri event: F-3 ransomware mass-modify detected ─────────────────
    // Threshold of file changes crossed within the rolling window.
    // The toast is the loudest one in the app — the user may have
    // SECONDS to react. Tell them what to do, not just what happened.
    const unlistenRansomware = listen<RansomwareDetected>(
      "ransomware-detected",
      (event) => {
        const count = event.payload?.count ?? 0;
        const win = event.payload?.window_seconds ?? 30;
        // v2: when the Pro ETW detector attributed + acted on a process,
        // name it and say what we did — far more actionable than v1's
        // generic "end any unfamiliar process".
        const image = event.payload?.image_name;
        const pid = event.payload?.pid;
        const act = event.payload?.action_taken;
        const who = image ? `${image}${pid ? ` (PID ${pid})` : ""}` : "";
        const actionMsg =
          act === "suspended" ? `Suspended ${who} — verify in Task Manager, then resume or end it.`
          : act === "killed" ? `Stopped ${who}.`
          : act === "suspend_failed" || act === "kill_failed" ? `Couldn't stop ${who} — end it manually in Task Manager.`
          : who ? `${who} is the likely culprit — end it in Task Manager.`
          : "End any unfamiliar process in Task Manager.";
        recordDiagnostic({ feature: "ransomware", action: "mass_modification_detection", stage: "monitor",
          lifecycle: "verified", outcome: "succeeded", severity: "critical", retryability: "never",
          suggestedNextAction: "disconnect_network", privacyClass: "local_sensitive",
          context: { reason_category: act === "suspend_failed" || act === "kill_failed" ? "response_failed" : "mass_modification", state: "detected" } });
        recordEvidence(
          "monitor",
          "danger",
          `Mass file modification: ${count} files in ${win}s${who ? ` by ${who}` : ""}${act && act !== "none" ? ` (${act})` : ""}`,
        );
        showError(
          `🚨 ${count} files modified in ${win}s. Possible ransomware. ` +
          `DISCONNECT NETWORK NOW (Ethernet/WiFi off). ${actionMsg}`,
          30_000,
        );
        reportConfiguredFleetAlert(
          "ransomware",
          { class: "mass_modification", severity: "danger", count },
          appSettingsRef.current?.ideal?.privacy?.ransomwareMonitor?.reportToFleet === true,
        );
      },
    );

    // ── Tauri event: F-5 coercion phrase fired ───────────────────────────
    // Silent — by design. The user is being actively coerced; any
    // visible UI tips off the duress-er. We invoke `full_lockdown`
    // (the universal orchestrator that runs the 17-step cleanup +
    // file erase + uninstaller + shutdown) so the lockdown is COMPLETE,
    // not just the lightweight lockdown file-erase path.
    // excludeBrowsers=false → erase browser data too (we want everything
    // gone). v2 may route this through user-configured Flow IDs once
    // G-1 ships.
    const unlistenCoercion = listen<CoercionPhraseFired>(
      "coercion-phrase-fired",
      (_event) => {
        // Log the receipt so DevTools tells you whether the Rust
        // hook is firing the event. If you type your phrase and see
        // nothing in the console, the keyboard hook isn't matching
        // (most likely cause: phrase isn't registered, or the
        // matcher's strict-no-Enter rule was tripped).
        console.log("[panic-phrase] event received; firing cascade");
        recordDiagnostic({ feature: "lockdown", action: "coercion_phrase_detection", stage: "monitor",
          lifecycle: "verified", outcome: "succeeded", severity: "critical", retryability: "never",
          suggestedNextAction: "review_status", privacyClass: "restricted",
          context: { reason_category: "coercion_trigger", state: "detected" } });
        recordEvidence("lockdown", "danger", "Lockdown triggered (coercion phrase)");
        // Rust owns and executes the authorized action; this event is
        // informational only and never carries an authorization secret.
      },
    );

    // ── Tauri event: #4 remote-access monitor ───────────────────────────
    // Pro detector fires when a known remote-control tool is running
    // (confidence "info" — quiet warning) or has an established incoming
    // session (confidence "high" — loud, actionable error). The Pro
    // payload is FLAT: port/peer/logHint are top-level on RemoteAccessHit.
    const unlistenRemoteAccess = listen<RemoteAccessDetected>(
      "remote-access-detected",
      (event) => {
        const tool = event.payload?.tool ?? "a remote-access tool";
        const conf = event.payload?.confidence ?? "info";
        const peer = event.payload?.peer;
        recordDiagnostic({ feature: "remote_access", action: "session_detection", stage: "monitor",
          lifecycle: "verified", outcome: "succeeded", severity: conf === "high" ? "critical" : "warn",
          retryability: "never", suggestedNextAction: "review_status", privacyClass: "restricted",
          context: { reason_category: conf === "high" ? "incoming_session" : "tool_detected", state: "detected" } });
        recordEvidence("network", conf === "high" ? "danger" : "info", `Remote access: ${tool}${peer ? ` (${peer})` : ""}`);
        if (conf === "high") {
          showError(
            `⚠ Incoming remote session detected via ${tool}` +
              (peer ? ` (${peer})` : "") +
              `. If you didn't start this, end the session and disconnect now.`,
            15_000,
          );
        } else {
          showWarning(`${tool} is running — no active session detected yet.`, 5_000);
        }
        reportConfiguredFleetAlert("remote_access", {
          class: conf === "high" ? "incoming_session" : "tool_detected",
          severity: conf === "high" ? "danger" : "warning",
        }, appSettingsRef.current?.ideal?.security?.monitorAlertReporting?.remoteAccess === true);
      },
    );

    // ── Tauri event: #5 screen-capture tool detected ─────────────────────
    // Only toast high-confidence hits (a real screen-capture/recording
    // tool is running). Low-confidence (e.g. ffmpeg) stays silent.
    const unlistenScreenCapture = listen<ScreenCaptureDetected>(
      "screen-capture-detected",
      (event) => {
        const tool = event.payload?.tool ?? "A screen-capture tool";
        if ((event.payload?.confidence ?? "high") !== "high") return;
        recordDiagnostic({ feature: "privacy", action: "screen_capture_detection", stage: "monitor",
          lifecycle: "verified", outcome: "succeeded", severity: "warn", retryability: "never",
          suggestedNextAction: "review_status", privacyClass: "restricted",
          context: { reason_category: "screen_capture", state: "detected" } });
        recordEvidence("privacy", "warn", `Screen-capture tool active: ${tool}`);
        showWarning(
          `${tool} is running — your screen may be recorded. Sensitive windows can be hidden in Privacy → Screen Capture.`,
          10_000,
        );
        const settings = appSettingsRef.current;
        const reportToFleet = settings?.ideal?.security?.requireAllDeviceAlertsInFleet === true
          || settings?.ideal?.privacy?.screenCapture?.reportToFleet === true;
        if (reportToFleet) {
          invoke("fleet_report_local_alert", {
            alertType: "screen_capture",
            // Fleet needs the alert class, not a process name or executable.
            detail: { detected: "screen_capture" },
          }).catch(() => { /* best-effort — a Fleet outage must never affect local detection */ });
        }
      },
    );

    // ── Tauri event: #6 driver problem detected ──────────────────────────
    // Driver-health watcher fires for NEW critical problem devices.
    const unlistenDriverProblem = listen<DriverProblemDetected>(
      "driver-problem-detected",
      (event) => {
        const name = event.payload?.name ?? "A device";
        const text = event.payload?.problemText ?? "driver problem";
        recordDiagnostic({ feature: "driver", action: "health_detection", stage: "monitor",
          lifecycle: "verified", outcome: "succeeded", severity: "warn", retryability: "never",
          suggestedNextAction: "review_status", privacyClass: "local_sensitive",
          context: { reason_category: "critical_problem", state: "detected" } });
        recordEvidence("system", "warn", `Driver problem: ${name}`, text);
        showError(`Driver problem: ${name} — ${text}`, 12_000);
        reportConfiguredFleetAlert(
          "driver_health",
          { class: "critical_problem", severity: "warning" },
          appSettingsRef.current?.ideal?.security?.monitorAlertReporting?.driverHealth === true,
        );
      },
    );

    const unlistenWifiGuard = listen("wifi-guard-detected", () => {
      recordDiagnostic({ feature: "wifi", action: "rogue_access_point_detection", stage: "monitor",
        lifecycle: "verified", outcome: "succeeded", severity: "warn", retryability: "never",
        suggestedNextAction: "review_status", privacyClass: "local_sensitive",
        context: { reason_category: "rogue_access_point", state: "detected" } });
      reportConfiguredFleetAlert(
        "wifi_guard",
        { class: "rogue_access_point", severity: "warning" },
        appSettingsRef.current?.ideal?.network?.wifiGuard?.reportToFleet === true,
      );
    });
    const unlistenNetworkHoneypot = listen("network-honeypot-detected", () => {
      recordDiagnostic({ feature: "network", action: "honeypot_detection", stage: "monitor",
        lifecycle: "verified", outcome: "succeeded", severity: "warn", retryability: "never",
        suggestedNextAction: "review_status", privacyClass: "local_sensitive",
        context: { reason_category: "honeypot_connection", state: "detected" } });
      reportConfiguredFleetAlert(
        "network_honeypot",
        { class: "connection", severity: "warning" },
        appSettingsRef.current?.ideal?.security?.monitorAlertReporting?.networkHoneypot === true,
      );
    });

    // ── Tauri event: panic-trigger-test ──────────────────────────────────
    // Diagnostic surface — fired by the "Test trigger" buttons in the
    // Panic Triggers section. Verifies the Rust→JS event pipe is alive
    // WITHOUT actually running the cascade. Source field tells the user
    // which trigger they're testing so a "panic_phrase" test confirms
    // the F-5 emit→listen path.
    const unlistenTriggerTest = listen<{ source: string }>(
      "panic-trigger-test",
      (event) => {
        const source = event.payload?.source ?? "unknown";
        recordDiagnostic({ feature: "lockdown", action: "trigger_test", stage: "verification",
          lifecycle: "verified", outcome: "succeeded", severity: "info", retryability: "never",
          suggestedNextAction: "none", privacyClass: "restricted",
          context: { reason_category: source === "panic_phrase" ? "panic_phrase" : "test_trigger", state: "received" } });
        const friendly = source === "panic_phrase" ? "Lockdown-word trigger"
          : "Trigger";
        showWarning(
          `${friendly} wiring OK. A real fire would run your configured Lockdown steps now (Privacy → Lockdown).`,
        );
      },
    );

    const productivityMaintenanceTimer = setInterval(async () => {
      if (!isModuleEnabled(modulesRef.current, 'productivity')) return;
      if (!productivityQuietManagedRef.current) return;
      try {
        await invokeProductivityEngineMaintenance();
      } catch {
        // Best-effort supervisor tick; do not block or notify from background maintenance.
      }
    }, 60_000);

    // ── One-shot: #6 driver-health scan/watch on startup ─────────────
    // Honors ideal.security.drivers persistence: scanOnStartup warms the
    // section's toast path; watchEnabled re-arms the Pro watcher across
    // restarts (the section itself only starts it on user toggle). Delay
    // ~6s to clear the splash storm. Best-effort — never blocks startup.
    const driverScanTimer = setTimeout(async () => {
      if (driverScanRanRef.current) return;
      driverScanRanRef.current = true;
      const drivers = appSettingsRef.current?.ideal?.security?.drivers;
      try {
        if (drivers?.scanOnStartup) {
          await invoke("get_driver_health");
        }
        if (drivers?.watchEnabled) {
          await invoke("start_driver_watch", { intervalSecs: drivers?.watchIntervalSecs ?? null });
        }
      } catch {
        recordDiagnostic({ feature: "driver", action: "startup_watch", stage: "runtime",
          lifecycle: "applying", outcome: "failed", errorCode: "DRV.STARTUP.FAILED",
          severity: "warn", retryability: "automatic", suggestedNextAction: "retry",
          privacyClass: "local_sensitive", context: { state: "startup_failed" } });
      }
    }, 6000);

    // ── One-shot: Auto-create RAM disk if user enabled autostart ──────
    // Mirrors the productivity-autostart pattern above. Runs once,
    // ~6s after splash to let ImDisk's device driver settle. Skips
    // silently if:
    //   • Autostart is disabled
    //   • ImDisk isn't installed (no point trying)
    // The backend reuses a matching mounted disk and removes stale duplicates.
    const ramdiskAutostartTimer = setTimeout(async () => {
      if (ramdiskAutostartRanRef.current) return;
      ramdiskAutostartRanRef.current = true;
      const cfg = ramdiskAutostartRef.current;
      if (!cfg?.enabled) return;
      try {
        const test = await testRamDiskInstalled();
        const installed = (() => {
          if (!test?.success) return false;
          const d = test.data as { installed?: boolean } | boolean | undefined;
          if (typeof d === "boolean") return d;
          return Boolean(d?.installed);
        })();
        if (!installed) {
          console.log('[BackgroundPollers] RAM disk autostart skipped — ImDisk not installed');
          recordDiagnostic({ feature: "ramdisk", action: "autostart", stage: "preflight",
            lifecycle: "verified", outcome: "degraded", errorCode: "RAM.PREREQUISITE.MISSING",
            severity: "warn", retryability: "manual", suggestedNextAction: "install_prerequisite",
            privacyClass: "local_sensitive", context: { state: "prerequisite_missing" } });
          return;
        }
        const mountRequest = savedRamDiskMountRequest(cfg);
        const letter = mountRequest?.DriveLetter || 'R';
        // Never turn a missing/corrupt saved size into a surprise 256 MB disk.
        // The user must explicitly save the size they chose in the RAM Disks
        // panel.  The backend still enforces the total-RAM minus 3 GB cap.
        if (!mountRequest) {
          recordDiagnostic({ feature: "ramdisk", action: "autostart", stage: "preflight",
            lifecycle: "verified", outcome: "failed", errorCode: "RAM.AUTOSTART.SPEC_MISSING",
            severity: "warn", retryability: "manual", suggestedNextAction: "review_settings",
            privacyClass: "local_sensitive", context: { state: "saved_spec_missing" } });
          showError(
            "RAM disk autostart needs a saved size. Open RAM Disks, choose the size, and save the startup spec.",
            undefined,
            { kind: "notification" },
          );
          return;
        }
        const { SizeMB: sizeMB } = mountRequest;
        const r = await createRamDisk(mountRequest);
        if (r?.success) {
          const reused = (r.data as { status?: string } | undefined)?.status === "reused";
          recordDiagnostic({ feature: "ramdisk", action: "autostart", stage: "runtime",
            lifecycle: "applied", outcome: "succeeded", severity: "info", retryability: "never",
            suggestedNextAction: "none", privacyClass: "local_sensitive", context: { state: reused ? "reused" : "mounted" } });
          if (!reused) showSuccess(`RAM disk auto-started at ${letter}: (${sizeMB} MB).`);
        } else {
          recordDiagnostic({ feature: "ramdisk", action: "autostart", stage: "runtime",
            lifecycle: "applying", outcome: "failed", errorCode: "RAM.AUTOSTART.MOUNT_FAILED",
            severity: "error", retryability: "manual", suggestedNextAction: "retry",
            privacyClass: "local_sensitive", context: { state: "mount_failed" } });
          // RAM-disk mount result → Notifications tab, not System Alerts.
          showError((r?.error as string | undefined) || `RAM disk autostart failed at ${letter}:.`, undefined, { kind: "notification" });
        }
      } catch (err) {
        console.warn('[BackgroundPollers] RAM disk autostart failed:', err);
        recordDiagnostic({ feature: "ramdisk", action: "autostart", stage: "runtime",
          lifecycle: "applying", outcome: "failed", errorCode: "RAM.AUTOSTART.FAILED",
          severity: "error", retryability: "automatic", suggestedNextAction: "retry",
          privacyClass: "local_sensitive", context: { state: "startup_failed" } });
      }
    }, 6000);

    // ── One-shot: Auto-start Privacy Shield if user enabled autostart ──
    // Mirrors the ramdisk-autostart pattern: ~6s delay, best-effort.
    // Edge guards (owner-requested):
    //   • Pro-only — auto-start is a paid feature; free users start it manually.
    //   • Skip when the camera is missing or the AI runtime (Python deps) isn't
    //     installed, instead of firing a doomed Python launch every boot on a
    //     server / camera-less / dependency-incomplete box. The pre-checks are
    //     the same probes the card uses (Get-PrivacyShieldStatus.cameraAvailable
    //     + getAIDependenciesStatus.installed).
    const privacyShieldAutostartTimer = setTimeout(async () => {
      if (privacyShieldAutostartRanRef.current) return;
      privacyShieldAutostartRanRef.current = true;
      if (!privacyShieldAutostartRef.current) return;
      if (!isModuleEnabled(modulesRef.current, 'privacyShield')) return;
      if (!hasPaidRef.current) return;
      try {
        const status = await executeBackendCommand<{ cameraAvailable?: boolean }>("Get-PrivacyShieldStatus");
        if (!status.success || status.data?.cameraAvailable !== true) {
          recordDiagnostic({ feature: "privacy", action: "shield_autostart", stage: "preflight",
            lifecycle: "verified", outcome: "degraded", errorCode: "PSH.CAMERA.UNAVAILABLE",
            severity: "warn", retryability: "manual", suggestedNextAction: "review_status",
            privacyClass: "restricted", context: { state: "camera_unavailable" } });
          return;
        }
        const ai = await getAIDependenciesStatus();
        if (!ai.success || !ai.data?.installed) {
          recordDiagnostic({ feature: "privacy", action: "shield_autostart", stage: "preflight",
            lifecycle: "verified", outcome: "degraded", errorCode: "PSH.RUNTIME.UNAVAILABLE",
            severity: "warn", retryability: "manual", suggestedNextAction: "install_prerequisite",
            privacyClass: "restricted", context: { state: "runtime_unavailable" } });
          return;
        }

        const shield = appSettingsRef.current?.ideal?.privacy?.privacyShield;
        const mode = resolvePrivacyShieldMode({ fleetManaged: false, localMode: shield?.notifyMode });
        const detectorTriggers = {
          gaze: shield?.gazeDetectionEnabled ?? true,
          faces: shield?.antiPeepingEnabled ?? true,
          device: shield?.cameraHunterEnabled ?? true,
        };
        const blurTriggers = privacyShieldBlurTriggers(mode, detectorTriggers);
        const r = await startPrivacyShield(0, privacyShieldDetectorGaze(detectorTriggers.gaze, shield, fleetShieldDetectorPolicyActive(appSettingsRef.current?.app?.fleet?.enabled === true, appSettingsRef.current?.policy?.lockedPaths)), detectorTriggers.faces, detectorTriggers.device, false, false, shield?.modelSize ?? "medium", shield?.confidenceThreshold ?? 0.5, shield?.blurOpacity ?? 200, shield?.wakeDelaySeconds ?? 150, shield?.deviceWakeMultiplier ?? 5, shield?.multiFaceWakeMultiplier ?? 5, shield?.detectionBufferFrames ?? 2, shield?.captureSpeed ?? 1, blurTriggers.gaze, blurTriggers.faces, blurTriggers.device, privacyShieldLookAwayDelay(shield, fleetShieldDelayPolicyActive(appSettingsRef.current?.app?.fleet?.enabled === true, appSettingsRef.current?.policy?.lockedPaths), appSettingsRef.current?.app?.localPrivacyShieldLookAwayDelaySeconds));
        if (r.success) {
          recordDiagnostic({ feature: "privacy", action: "shield_autostart", stage: "runtime",
            lifecycle: "applied", outcome: "succeeded", severity: "info", retryability: "never",
            suggestedNextAction: "none", privacyClass: "restricted", context: { state: "running" } });
          await invoke("update_tray_shield_label", { running: true }).catch(() => {});
          showSuccess("Privacy Shield auto-started.");
        } else {
          recordDiagnostic({ feature: "privacy", action: "shield_autostart", stage: "runtime",
            lifecycle: "applying", outcome: "failed", errorCode: "PSH.AUTOSTART.FAILED",
            severity: "error", retryability: "automatic", suggestedNextAction: "retry",
            privacyClass: "restricted", context: { state: "start_failed" } });
        }
      } catch {
        recordDiagnostic({ feature: "privacy", action: "shield_autostart", stage: "runtime",
          lifecycle: "applying", outcome: "failed", errorCode: "PSH.AUTOSTART.FAILED",
          severity: "error", retryability: "automatic", suggestedNextAction: "retry",
          privacyClass: "restricted", context: { state: "start_failed" } });
      }
    }, 6000);

    // ── REMOVED: All polling intervals ──────────────────────────────────
    // systemPollInterval (3s)               → now Rust-native via get_live_metrics
    // shieldInterval (60s)                  → event-driven (tray updated at start/stop)
    // broad productivity polling → quiet-mode-only maintenance above

    return () => {
      window.removeEventListener("apps-install-missing", handleAppsInstallMissing as EventListener);
      window.removeEventListener("apps-open-package-updates", handleOpenPackageUpdates);
      for (const p of [unlistenShred, unlistenTrayShield, unlistenFleetShieldDenied, unlistenShieldStopUnconfirmed, unlistenPasteMonitor, unlistenDecoy,
        unlistenRansomware, unlistenCoercion,
        unlistenTriggerTest, unlistenRemoteAccess, unlistenScreenCapture, unlistenDriverProblem,
        unlistenWifiGuard, unlistenNetworkHoneypot]) {
        p.then(f => { try { f(); } catch { /* already torn down */ } });
      }
      clearInterval(productivityMaintenanceTimer);
      clearTimeout(ramdiskAutostartTimer);
      clearTimeout(driverScanTimer);
      clearTimeout(privacyShieldAutostartTimer);
      if (shredTimer.current) clearTimeout(shredTimer.current);
    };
  }, [startPrivacyShield, invokeProductivityEngineMaintenance, testRamDiskInstalled, createRamDisk, getAIDependenciesStatus]);

  // This component renders nothing — it's purely for side effects
  return null;
}
