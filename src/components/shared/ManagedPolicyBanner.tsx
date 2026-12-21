// src/components/shared/ManagedPolicyBanner.tsx
//
// F9 — Managed-policy banner.
//
// Shows a compact info strip when get_managed_policy() reports managed=true,
// indicating that one or more settings are controlled by the organisation's
// Group Policy (or equivalent MDM push to the Policies hive).
//
// Usage:
//   <ManagedPolicyBanner />
//
// The component is self-contained: it calls get_managed_policy on mount and
// re-polls every 60 s so a live GPO update (e.g. gpupdate /force) is
// reflected without restarting the app.
//
// Phase-2 note:
//   Hard enforcement (locking individual toggles) is not wired here.
//   This banner is purely informational.  See gpo_policy.rs for the
//   phase-2 plan.

import { useState, type CSSProperties } from "react";
import { invoke } from "@tauri-apps/api/core";
import useVisiblePolling from "../../hooks/useVisiblePolling";
import { useRolloutAccess } from "../../lib/rolloutStore";
import type { EffectivePolicy } from "../../types/rollout";

// ── Types ────────────────────────────────────────────────────────────────────

export interface ManagedPolicy {
  managed: boolean;
  source: string;
  values: Record<string, boolean | string | number>;
  /** Recognised names set with the wrong type or out of range: not enforced, but they still block Fleet. */
  invalid?: string[];
}

// Human-readable labels for the recognised policy keys.
const POLICY_LABELS: Record<string, string> = {
  LockTelemetryOff: "Telemetry setting locked",
  ForceSecureDNS: "DNS settings managed by your organisation",
  DisableSelfDestruct: "Self-destruct / panic setting locked",
  RequireStartupPin: "Startup PIN required",
  EnforceWifiGuard: "Wi-Fi Guard kept on",
  UpdatesManagedByIT: "Updates managed by IT",
  ManagedBannerText: undefined as unknown as string, // shown separately
};

/** The lines under the banner. A value the engine rejects is never shown as if it were enforced. */
export function describeActivePolicies(policy: ManagedPolicy): string[] {
  const lines = Object.entries(policy.values)
    .filter(([key]) => key !== "ManagedBannerText" && POLICY_LABELS[key])
    .map(([key, value]) => {
      const label = POLICY_LABELS[key];
      if (typeof value === "boolean") {
        return value ? label : `${label} (off)`;
      }
      return `${label}: ${String(value)}`;
    });
  for (const key of policy.invalid ?? []) {
    if (key === "ManagedBannerText") continue;
    lines.push(`${POLICY_LABELS[key] ?? key}: invalid value, not enforced (blocks Fleet)`);
  }
  return lines;
}

/**
 * What the banner shows: every policy name Group Policy or Fleet defines (Group Policy wins, the engine
 * already merged them), plus the names Group Policy wrote badly, which only the registry read knows.
 */
export function bannerPolicy(effective: EffectivePolicy, invalid: readonly string[] = []): ManagedPolicy {
  const values: ManagedPolicy["values"] = {};
  for (const [name, entry] of Object.entries(effective.values)) {
    if (typeof entry.value === "boolean" || typeof entry.value === "string" || typeof entry.value === "number") values[name] = entry.value;
  }
  const sources = new Set(Object.values(effective.values).map((entry) => entry.source));
  const managed = Object.keys(values).length > 0 || invalid.length > 0;
  const source = !managed ? "" : sources.has("fleet") && sources.has("group") ? "Group Policy and Fleet" : sources.has("fleet") ? "Fleet" : "Group Policy";
  return { managed, source, values, invalid: [...invalid] };
}

// ── Component ────────────────────────────────────────────────────────────────

export default function ManagedPolicyBanner({ style }: { style?: CSSProperties } = {}) {
  const [invalid, setInvalid] = useState<string[]>([]);
  const { policy: effective } = useRolloutAccess();
  const policy = bannerPolicy(effective, invalid);

  async function fetchPolicy() {
    try {
      const result = await invoke<ManagedPolicy>("get_managed_policy");
      setInvalid(result.invalid ?? []);
    } catch {
      // Best-effort: a failed read only loses the "invalid value" lines.
      setInvalid([]);
    }
  }

  // Re-poll every 60 s so a live gpupdate is reflected promptly.
  useVisiblePolling(fetchPolicy, 60_000);

  if (!policy.managed) return null;

  // Derive the banner message: prefer the admin-supplied ManagedBannerText,
  // fall back to the built-in default.
  const customText =
    typeof policy.values["ManagedBannerText"] === "string" &&
    (policy.values["ManagedBannerText"] as string).trim().length > 0
      ? (policy.values["ManagedBannerText"] as string).trim()
      : null;

  const bannerMessage = customText ?? "Some settings are managed by your organisation.";

  const activeLines = describeActivePolicies(policy);

  return (
    <div
      role="status"
      aria-label="Organisation-managed policy notice"
      style={{
        display: "flex",
        flexDirection: "column",
        gap: "4px",
        padding: "10px 14px",
        marginBottom: "12px",
        borderRadius: "6px",
        background: "rgba(var(--wc-blue-rgb, 59 130 246) / 0.10)",
        border: "1px solid rgba(var(--wc-blue-rgb, 59 130 246) / 0.30)",
        fontSize: "0.8125rem",
        lineHeight: "1.4",
        color: "var(--wc-text-secondary, #94a3b8)",
        ...style,
      }}
    >
      <div
        style={{
          display: "flex",
          alignItems: "center",
          gap: "6px",
          color: "var(--wc-text-primary, #e2e8f0)",
          fontWeight: 500,
        }}
      >
        {/* Building / organisation icon — inline SVG, no external dependency. */}
        <svg
          width="14"
          height="14"
          viewBox="0 0 16 16"
          fill="currentColor"
          aria-hidden="true"
          style={{ flexShrink: 0, opacity: 0.8 }}
        >
          <path d="M1 14V4.5L6 2v12H1zm1-1h3V3.2L2 4.8V13zm4 1V6l9-2v10H6zm1-1h7V5.3L7 7V13z" />
        </svg>
        {bannerMessage}
      </div>

      {activeLines.length > 0 && (
        <ul
          style={{
            margin: "2px 0 0 20px",
            padding: 0,
            listStyle: "disc",
            fontSize: "0.75rem",
            opacity: 0.75,
          }}
        >
          {activeLines.map((line) => (
            <li key={line}>{line}</li>
          ))}
        </ul>
      )}
    </div>
  );
}
