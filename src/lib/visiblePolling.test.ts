import { describe, expect, test } from "bun:test";
import { createVisiblePoller, isPollingSuspended, setPollingSuspended, subscribePollingSuspension } from "./visiblePolling";

function harness(startVisible = true) {
  let visible = startVisible;
  let listener: (() => void) | null = null;
  const timers = new Map<number, { run: () => void; ms: number }>();
  let nextId = 1;
  return {
    options: {
      isVisible: () => visible,
      onVisibilityChange: (changed: () => void) => {
        listener = changed;
        return () => { listener = null; };
      },
      setTimer: (run: () => void, ms: number) => {
        const id = nextId++;
        timers.set(id, { run, ms });
        return id as unknown as ReturnType<typeof setTimeout>;
      },
      clearTimer: (handle: ReturnType<typeof setTimeout>) => { timers.delete(handle as unknown as number); },
    },
    setVisible(value: boolean) { visible = value; listener?.(); },
    pendingTimers: () => timers.size,
    hasListener: () => listener !== null,
    /** Fires the single pending timer and lets the run settle. */
    async fire() {
      const [id, timer] = [...timers.entries()][0];
      timers.delete(id);
      timer.run();
      await Promise.resolve(); await Promise.resolve();
    },
  };
}

const settle = async () => { await Promise.resolve(); await Promise.resolve(); await Promise.resolve(); };

describe("visible poller", () => {
  test("runs at once, then once per interval while visible", async () => {
    const h = harness();
    let runs = 0;
    createVisiblePoller(() => { runs += 1; }, { intervalMs: 5000, ...h.options });
    await settle();
    expect(runs).toBe(1);
    expect(h.pendingTimers()).toBe(1);
    await h.fire(); await settle();
    expect(runs).toBe(2);
    expect(h.pendingTimers()).toBe(1);
  });

  test("a hidden page schedules nothing and a return to view reads once", async () => {
    const h = harness();
    let runs = 0;
    createVisiblePoller(() => { runs += 1; }, { intervalMs: 5000, ...h.options });
    await settle();
    h.setVisible(false);
    expect(h.pendingTimers()).toBe(0);
    h.setVisible(true);
    await settle();
    expect(runs).toBe(2);
    expect(h.pendingTimers()).toBe(1);
  });

  test("a poller started while hidden waits for the page to be shown", async () => {
    const h = harness(false);
    let runs = 0;
    createVisiblePoller(() => { runs += 1; }, { intervalMs: 5000, ...h.options });
    await settle();
    expect(runs).toBe(0);
    expect(h.pendingTimers()).toBe(0);
    h.setVisible(true);
    await settle();
    expect(runs).toBe(1);
  });

  test("a slow read never overlaps itself", async () => {
    const h = harness();
    let started = 0;
    let finish: () => void = () => {};
    createVisiblePoller(() => { started += 1; return new Promise<void>((resolve) => { finish = resolve; }); }, { intervalMs: 5000, ...h.options });
    await settle();
    expect(started).toBe(1);
    // Hidden and shown again while the first read is still running.
    h.setVisible(false); h.setVisible(true);
    await settle();
    expect(started).toBe(1);
    expect(h.pendingTimers()).toBe(0);
    finish(); await settle();
    expect(h.pendingTimers()).toBe(1);
  });

  test("a failed read keeps the loop alive", async () => {
    const h = harness();
    let runs = 0;
    createVisiblePoller(() => { runs += 1; throw new Error("backend unavailable"); }, { intervalMs: 5000, ...h.options });
    await settle();
    expect(runs).toBe(1);
    expect(h.pendingTimers()).toBe(1);
  });

  test("without an immediate run the first read waits one interval", async () => {
    const h = harness();
    let runs = 0;
    createVisiblePoller(() => { runs += 1; }, { intervalMs: 5000, immediate: false, ...h.options });
    await settle();
    expect(runs).toBe(0);
    expect(h.pendingTimers()).toBe(1);
  });

  test("stop cancels the timer, the listener and any reschedule", async () => {
    const h = harness();
    let runs = 0;
    let finish: () => void = () => {};
    const poller = createVisiblePoller(() => { runs += 1; return new Promise<void>((resolve) => { finish = resolve; }); }, { intervalMs: 5000, ...h.options });
    await settle();
    poller.stop();
    expect(h.hasListener()).toBe(false);
    finish(); await settle();
    expect(h.pendingTimers()).toBe(0);
    expect(runs).toBe(1);
  });
});

describe("resume jitter", () => {
  test("a return to view waits a random part of the jitter before reading", async () => {
    const h = harness();
    let runs = 0;
    createVisiblePoller(() => { runs += 1; }, { intervalMs: 5000, resumeJitterMs: 1500, random: () => 0.5, ...h.options });
    await settle();
    h.setVisible(false);
    h.setVisible(true);
    await settle();
    expect(runs).toBe(1);
    expect(h.pendingTimers()).toBe(1);
    await h.fire(); await settle();
    expect(runs).toBe(2);
  });

  test("hiding again during the jitter cancels the pending read", async () => {
    const h = harness();
    let runs = 0;
    createVisiblePoller(() => { runs += 1; }, { intervalMs: 5000, resumeJitterMs: 1500, random: () => 0.5, ...h.options });
    await settle();
    h.setVisible(false);
    h.setVisible(true);
    h.setVisible(false);
    expect(h.pendingTimers()).toBe(0);
    expect(runs).toBe(1);
  });
});

describe("app-wide suspension", () => {
  test("any reason suspends, and listeners hear only real changes", () => {
    let notifications = 0;
    const unsubscribe = subscribePollingSuspension(() => { notifications += 1; });
    setPollingSuspended("idle", true);
    setPollingSuspended("idle", true);
    setPollingSuspended("low-performance", true);
    expect(isPollingSuspended()).toBe(true);
    setPollingSuspended("idle", false);
    expect(isPollingSuspended()).toBe(true);
    setPollingSuspended("low-performance", false);
    expect(isPollingSuspended()).toBe(false);
    expect(notifications).toBe(4);
    unsubscribe();
    setPollingSuspended("idle", true);
    setPollingSuspended("idle", false);
    expect(notifications).toBe(4);
  });
});