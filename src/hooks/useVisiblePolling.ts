import { useEffect, useRef } from "react";
import { createVisiblePoller, isPollingSuspended, subscribePollingSuspension } from "../lib/visiblePolling";

const RESUME_JITTER_MS = 1500;

// "Visible" here means shown and not suspended by the app (idle, low-performance).
const subscribeToVisibility = (listener: () => void) => {
  document.addEventListener("visibilitychange", listener);
  const unsubscribeSuspension = subscribePollingSuspension(listener);
  return () => {
    document.removeEventListener("visibilitychange", listener);
    unsubscribeSuspension();
  };
};

interface VisiblePollingOptions {
  /** False stops the loop without unmounting the caller. Default true. */
  enabled?: boolean;
  /** Run once on start. Default true. */
  immediate?: boolean;
}

/**
 * Polls `callback` every `intervalMs` while the window is visible and the app
 * has not suspended on-screen readings. Use it for readings that only feed
 * what is on screen. A monitor that enforces or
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
      isVisible: () => document.visibilityState === "visible" && !isPollingSuspended(),
      onVisibilityChange: subscribeToVisibility,
      resumeJitterMs: RESUME_JITTER_MS,
    });
    return () => poller.stop();
  }, [enabled, immediate, intervalMs]);
}
