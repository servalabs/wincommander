// "Unlock as administrator": offered on a managed PC to staff, and only when policy allows it.
// No password field here: Windows' own prompt does the asking, and an administrator answers it.
import { useState } from "react";
import { Icon } from "./ui/icon";
import { adminModeUnlock } from "../hooks/rolloutApi";
import { setRolloutAdmin, useRolloutAccess } from "../lib/rolloutStore";
import { UNLOCK_HELP, UNLOCK_LABEL, unlockFailureMessage } from "../lib/adminModeCopy";
import { showInfo, showWarning } from "../utils/toast";

export default function AdminUnlockButton({ collapsed = false }: { collapsed?: boolean }) {
  const access = useRolloutAccess();
  const [busy, setBusy] = useState(false);

  if (!access.adminAvailable) return null;

  const unlock = async () => {
    if (busy) return;
    setBusy(true);
    try {
      setRolloutAdmin(await adminModeUnlock());
      void showInfo("An administrator window has opened. Close it when you are done.");
    } catch (error) {
      const failure = unlockFailureMessage(error);
      if (!failure.cancelled) void showWarning(failure.text);
    } finally {
      setBusy(false);
    }
  };

  return (
    <button
      type="button"
      className="sidebar-item"
      data-testid="admin-unlock"
      onClick={unlock}
      disabled={busy}
      title={UNLOCK_HELP}
      aria-label={UNLOCK_LABEL}
    >
      <Icon icon="lock" size={17} className="item-icon" />
      {!collapsed && <span className="sidebar-label">{UNLOCK_LABEL}</span>}
    </button>
  );
}
