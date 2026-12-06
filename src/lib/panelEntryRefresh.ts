import type { PanelId } from "../types/panels";

// Navigation already refreshes the panel it opens; the poller's own entry
// refresh for the same panel would be a second identical backend read.
export const PANEL_PRIORITIZED_WINDOW_MS = 2_000;

const prioritizedAt = new Map<PanelId, number>();

export function markPanelPrioritized(panel: PanelId, now: number = Date.now()): void {
  prioritizedAt.set(panel, now);
}

export function wasPanelPrioritizedRecently(panel: PanelId, now: number = Date.now()): boolean {
  const at = prioritizedAt.get(panel);
  return at !== undefined && now - at >= 0 && now - at < PANEL_PRIORITIZED_WINDOW_MS;
}
