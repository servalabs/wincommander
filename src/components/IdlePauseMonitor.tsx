import { useCallback, useEffect, useRef } from "react";
import { useHasActiveWork } from "../hooks/useHasActiveWork";

const ACTIVITY_EVENTS: Array<keyof WindowEventMap> = [
  "mousemove",
  "mousedown",
  "keydown",
  "wheel",
  "touchstart",
  "pointerdown",
];

interface IdlePauseMonitorProps {
  idleMs: number;
  isIdlePaused: boolean;
  onIdlePausedChange: (paused: boolean) => void;
}

/**
 * Owns the inactivity countdown. It lives in a leaf because every backend
 * call flips the active-work signal: subscribed at the app root, each flip
 * re-rendered the whole tree.
 */
export default function IdlePauseMonitor({ idleMs, isIdlePaused, onIdlePausedChange }: IdlePauseMonitorProps) {
  // Pause must not engage while a task is running (app install, applying
  // toggles, self-destruct): either signal blocks arming and un-pauses.
  const hasActiveWork = useHasActiveWork();
  const idleTimerRef = useRef<ReturnType<typeof setTimeout> | null>(null);

  const armIdleTimer = useCallback(() => {
    if (idleTimerRef.current) clearTimeout(idleTimerRef.current);
    if (hasActiveWork) return;
    idleTimerRef.current = setTimeout(() => onIdlePausedChange(true), idleMs);
  }, [hasActiveWork, idleMs, onIdlePausedChange]);

  useEffect(() => {
    if (hasActiveWork && isIdlePaused) onIdlePausedChange(false);
  }, [hasActiveWork, isIdlePaused, onIdlePausedChange]);

  useEffect(() => {
    const onActivity = () => {
      if (isIdlePaused) onIdlePausedChange(false);
      armIdleTimer();
    };
    ACTIVITY_EVENTS.forEach((eventName) => {
      window.addEventListener(eventName, onActivity, { passive: true });
    });
    armIdleTimer();
    return () => {
      ACTIVITY_EVENTS.forEach((eventName) => {
        window.removeEventListener(eventName, onActivity as EventListener);
      });
      if (idleTimerRef.current) clearTimeout(idleTimerRef.current);
    };
  }, [armIdleTimer, isIdlePaused, onIdlePausedChange]);

  return null;
}
