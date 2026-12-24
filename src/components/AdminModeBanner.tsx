// Always-visible strip while an administrator session runs. Never dismissible: the person at the
// keyboard must be able to see that this window can do more than a staff window.
import { useState } from "react";
import { adminModeLock } from "../hooks/rolloutApi";
import { setRolloutAdmin, useRolloutAccess } from "../lib/rolloutStore";
import { bannerDetail, bannerHeadline } from "../lib/adminModeCopy";

export default function AdminModeBanner() {
  const access = useRolloutAccess();
  const [ending, setEnding] = useState(false);

  if (!access.adminActive) return null;

  const lockAgain = async () => {
    setEnding(true);
    try {
      setRolloutAdmin(await adminModeLock("manual"));
    } catch {
      setEnding(false);
    }
  };

  return (
    <div
      role="status"
      aria-live="polite"
      data-testid="admin-mode-banner"
      style={{
        display: "flex",
        alignItems: "center",
        gap: 12,
        padding: "6px 14px",
        background: "var(--color-warn, #b45309)",
        color: "#fff",
        fontSize: 12,
        fontWeight: 600,
        flexShrink: 0,
      }}
    >
      <span>{bannerHeadline()}</span>
      <span style={{ fontWeight: 400, flex: 1 }}>{bannerDetail(access.admin)}</span>
      <button
        type="button"
        onClick={lockAgain}
        disabled={ending}
        style={{ border: "1px solid #fff", background: "transparent", color: "inherit", borderRadius: 4, padding: "2px 10px", cursor: "pointer" }}
      >
        Lock again
      </button>
    </div>
  );
}
