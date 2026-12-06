import { useEffect, useRef } from "react";
import { useTaskStatus } from "../context/TaskStatusContext";
import { createIdlePauseController, type IdlePauseController } from "../lib/idlePause";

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
  onIdlePausedChange: (paused: boolean) => void;
}

/**
 * Owns the inactivity countdown. It lives in a leaf so a flip of the pause
 * flag or of a running operation never re-renders the app root. Only user
 * input restarts the countdown; background backend calls do not reach it.
 */
export default function IdlePauseMonitor({ idleMs, onIdlePausedChange }: IdlePauseMonitorProps) {
  // Pause must not engage while a task is running (app install, applying
  // toggles, self-destruct), and a task that starts while paused un-pauses.
  const { tasks } = useTaskStatus();
  const operationsBusy = tasks.some((t) => t.status === "running");
  const controllerRef = useRef<IdlePauseController | null>(null);
  const onChangeRef = useRef(onIdlePausedChange);
  onChangeRef.current = onIdlePausedChange;
  const busyRef = useRef(operationsBusy);
  busyRef.current = operationsBusy;

  useEffect(() => {
    const controller = createIdlePauseController({
      idleMs,
      onChange: (paused) => onChangeRef.current(paused),
    });
    controllerRef.current = controller;
    controller.setOperationsBusy(busyRef.current);
    controller.start();
    const onActivity = () => controller.activity();
    ACTIVITY_EVENTS.forEach((eventName) => {
      window.addEventListener(eventName, onActivity, { passive: true });
    });
    return () => {
      ACTIVITY_EVENTS.forEach((eventName) => {
        window.removeEventListener(eventName, onActivity as EventListener);
      });
      controller.dispose();
      controllerRef.current = null;
    };
  }, [idleMs]);

  useEffect(() => {
    controllerRef.current?.setOperationsBusy(operationsBusy);
  }, [operationsBusy]);

  return null;
}
