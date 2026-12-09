// Plain-language text for administrator mode. Kept out of the components so it is tested as text.
import type { AdminModeStatus } from "../types/rollout";

export const UNLOCK_LABEL = "Unlock as administrator";
export const UNLOCK_HELP =
  "Windows asks an administrator to approve. A separate window then opens and runs as that administrator account. "
  + "Settings set by Group Policy or Fleet stay locked there too.";

export function bannerHeadline(): string {
  return "Administrator mode";
}

export function bannerDetail(status: AdminModeStatus): string {
  const minutes = status.idleMinutes ?? 10;
  return `This window runs as the administrator account that approved it, not as the signed-in user. `
    + `It closes when you close the window, lock the PC, or leave it idle for ${minutes} ${minutes === 1 ? "minute" : "minutes"}.`;
}

/** Errors worth showing as they are; a cancelled prompt is not an error worth a red toast. */
export function unlockFailureMessage(error: unknown): { text: string; cancelled: boolean } {
  const text = error instanceof Error ? error.message : String(error);
  return { text, cancelled: /cancel/i.test(text) };
}
