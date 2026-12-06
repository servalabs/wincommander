type TimerHandle = ReturnType<typeof setTimeout>;

export interface IdlePauseOptions {
  idleMs: number;
  onChange: (paused: boolean) => void;
  now?: () => number;
  setTimer?: (run: () => void, ms: number) => TimerHandle;
  clearTimer?: (handle: TimerHandle) => void;
}

export interface IdlePauseController {
  /** User input happened: un-pauses and counts the idle time from now. */
  activity: () => void;
  /** A tracked operation is running; the pause must not engage while it is. */
  setOperationsBusy: (busy: boolean) => void;
  start: () => void;
  dispose: () => void;
}

/**
 * Idle countdown driven by user input only. Background backend calls never
 * reach it; a running operation holds the pause off and, once it ends, the
 * pause engages at once if the idle time has already elapsed. Input does not
 * re-arm the timer: it records the time and the timer re-checks when it fires.
 */
export function createIdlePauseController(options: IdlePauseOptions): IdlePauseController {
  const { idleMs, onChange } = options;
  const now = options.now ?? Date.now;
  const setTimer = options.setTimer ?? ((run, ms) => setTimeout(run, ms));
  const clearTimer = options.clearTimer ?? ((handle) => clearTimeout(handle));

  let lastActivity = now();
  let busy = false;
  let paused = false;
  let timer: TimerHandle | null = null;

  const setPaused = (next: boolean) => {
    if (paused === next) return;
    paused = next;
    onChange(next);
  };

  const clear = () => {
    if (timer === null) return;
    clearTimer(timer);
    timer = null;
  };

  const check = () => {
    timer = null;
    if (busy || paused) return;
    const remaining = idleMs - (now() - lastActivity);
    if (remaining <= 0) setPaused(true);
    else timer = setTimer(check, remaining);
  };

  return {
    activity() {
      lastActivity = now();
      setPaused(false);
      if (timer === null && !busy) check();
    },
    setOperationsBusy(next) {
      if (busy === next) return;
      busy = next;
      if (busy) {
        clear();
        setPaused(false);
      } else {
        check();
      }
    },
    start() {
      lastActivity = now();
      if (timer === null && !busy) check();
    },
    dispose: clear,
  };
}
