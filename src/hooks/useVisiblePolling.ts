import { useEffect, useRef } from "react";
import { createVisiblePoller } from "../lib/visiblePolling";

const subscribeToVisibility = (listener: () => void) => {
  document.addEventListener("visibilitychange", listener);
  return () => document.removeEventListener("visibilitychange", listener);
};

interface VisiblePollingOptions {
  /** False stops the loop without unmounting the caller. Default true. */
  enabled?: boolean;
  /** Run once on start. Default true. */
  immediate?: boolean;
}

/**
 * Polls `callback` every `intervalMs` while the window is visible. Use it for
 * readings that only feed what is on screen. A monitor that enforces or
 * records something while the app sits in the tray must keep its own timer.
 * The latest callback is always used; changing it does not restart the loop.
 */
export default function useVisiblePolling(
  callback: () => void | Promise<void>,
  intervalMs: number,
  options: VisiblePollingOptions = {},
): void {
  const { enabled = true, immediate = true } = options;
  const latest = useRef(callback);
  latest.current = callback;

  useEffect(() => {
    if (!enabled) return;
    const poller = createVisiblePoller(() => latest.current(), {
      intervalMs,
      immediate,
      isVisible: () => document.visibilityState === "visible",
      onVisibilityChange: subscribeToVisibility,
    });
    return () => poller.stop();
  }, [enabled, immediate, intervalMs]);
}
