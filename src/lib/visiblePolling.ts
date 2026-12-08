type TimerHandle = ReturnType<typeof setTimeout>;

export interface VisiblePollerOptions {
  intervalMs: number;
  /** Run once when the poller starts, if the page is visible. Default true. */
  immediate?: boolean;
  isVisible: () => boolean;
  /** Subscribes to visibility changes; returns the unsubscribe function. */
  onVisibilityChange: (listener: () => void) => () => void;
  /**
   * Upper bound of a random delay before the read that follows a return to
   * view. Many pollers resume in the same instant when a window is restored;
   * spreading them keeps that moment from starting every backend read at once.
   */
  resumeJitterMs?: number;
  random?: () => number;
  setTimer?: (run: () => void, ms: number) => TimerHandle;
  clearTimer?: (handle: TimerHandle) => void;
}

// ── App-wide suspension ─────────────────────────────────────────────────────
// Reasons other than a hidden page for which on-screen readings should stop:
// the person has been idle, or chose low-performance mode. The app root sets a
// reason; every `useVisiblePolling` caller follows it without knowing why.
const suspensionReasons = new Set<string>();
const suspensionListeners = new Set<() => void>();

export function setPollingSuspended(reason: string, suspended: boolean): void {
  const changed = suspended ? !suspensionReasons.has(reason) : suspensionReasons.has(reason);
  if (!changed) return;
  if (suspended) suspensionReasons.add(reason);
  else suspensionReasons.delete(reason);
  suspensionListeners.forEach((listener) => listener());
}

export function isPollingSuspended(): boolean {
  return suspensionReasons.size > 0;
}

export function subscribePollingSuspension(listener: () => void): () => void {
  suspensionListeners.add(listener);
  return () => { suspensionListeners.delete(listener); };
}

/**
 * Repeats `run` while the page is visible. A hidden page schedules nothing;
 * becoming visible runs once at once and resumes the interval. The next run is
 * scheduled only after the previous one settles, so a slow backend read never
 * overlaps itself. For readings that only feed what is on screen: a monitor
 * that must keep working in the tray must not use this.
 */
export function createVisiblePoller(
  run: () => void | Promise<void>,
  options: VisiblePollerOptions,
): { stop: () => void } {
  const setTimer = options.setTimer ?? ((fn, ms) => setTimeout(fn, ms));
  const clearTimer = options.clearTimer ?? ((handle) => clearTimeout(handle));
  let stopped = false;
  let running = false;
  let timer: TimerHandle | null = null;

  const cancelTimer = () => {
    if (timer !== null) {
      clearTimer(timer);
      timer = null;
    }
  };

  const schedule = () => {
    cancelTimer();
    if (stopped || !options.isVisible()) return;
    timer = setTimer(() => {
      timer = null;
      void tick();
    }, options.intervalMs);
  };

  const tick = async () => {
    if (stopped || running || !options.isVisible()) return;
    running = true;
    try {
      await run();
    } catch {
      // A failed reading must not end the loop; callers report their own errors.
    } finally {
      running = false;
      schedule();
    }
  };

  const unsubscribe = options.onVisibilityChange(() => {
    if (stopped) return;
    cancelTimer();
    if (!options.isVisible()) return;
    const jitter = Math.floor((options.random ?? Math.random)() * (options.resumeJitterMs ?? 0));
    if (jitter <= 0) {
      void tick();
      return;
    }
    timer = setTimer(() => {
      timer = null;
      void tick();
    }, jitter);
  });

  if (options.immediate ?? true) void tick();
  else schedule();

  return {
    stop: () => {
      stopped = true;
      cancelTimer();
      unsubscribe();
    },
  };
}
