import { describe, expect, test } from "bun:test";
import { createIdlePauseController } from "./idlePause";

const IDLE = 1000;

function setup() {
  let time = 0;
  let nextId = 1;
  const timers = new Map<number, { due: number; run: () => void }>();
  const changes: boolean[] = [];
  const controller = createIdlePauseController({
    idleMs: IDLE,
    onChange: (paused) => changes.push(paused),
    now: () => time,
    setTimer: ((run: () => void, ms: number) => {
      const id = nextId++;
      timers.set(id, { due: time + ms, run });
      return id;
    }) as never,
    clearTimer: ((id: number) => { timers.delete(id); }) as never,
  });
  const advance = (ms: number) => {
    const end = time + ms;
    for (;;) {
      const next = [...timers].filter(([, t]) => t.due <= end).sort((a, b) => a[1].due - b[1].due)[0];
      if (!next) break;
      time = next[1].due;
      timers.delete(next[0]);
      next[1].run();
    }
    time = end;
  };
  return { controller, changes, advance, timers };
}

describe("idle pause controller", () => {
  test("pauses after the idle time with no input", () => {
    const { controller, changes, advance } = setup();
    controller.start();
    advance(IDLE - 1);
    expect(changes).toEqual([]);
    advance(1);
    expect(changes).toEqual([true]);
  });

  test("input postpones the pause without re-arming a timer per event", () => {
    const { controller, changes, advance, timers } = setup();
    controller.start();
    advance(600);
    for (let i = 0; i < 50; i++) controller.activity();
    expect(timers.size).toBe(1);
    advance(IDLE - 1);
    expect(changes).toEqual([]);
    advance(1);
    expect(changes).toEqual([true]);
  });

  test("input un-pauses at once and restarts the countdown", () => {
    const { controller, changes, advance } = setup();
    controller.start();
    advance(IDLE);
    controller.activity();
    expect(changes).toEqual([true, false]);
    advance(IDLE);
    expect(changes).toEqual([true, false, true]);
  });

  test("a running operation blocks the pause until it ends, then pauses at once", () => {
    const { controller, changes, advance } = setup();
    controller.start();
    controller.setOperationsBusy(true);
    advance(IDLE * 5);
    expect(changes).toEqual([]);
    controller.setOperationsBusy(false);
    expect(changes).toEqual([true]);
  });

  test("an operation that ends before the idle time elapsed does not pause early", () => {
    const { controller, changes, advance } = setup();
    controller.start();
    advance(400);
    controller.setOperationsBusy(true);
    advance(100);
    controller.setOperationsBusy(false);
    advance(IDLE - 501);
    expect(changes).toEqual([]);
    advance(1);
    expect(changes).toEqual([true]);
  });

  test("an operation that starts while paused un-pauses", () => {
    const { controller, changes, advance } = setup();
    controller.start();
    advance(IDLE);
    controller.setOperationsBusy(true);
    expect(changes).toEqual([true, false]);
  });

  test("dispose cancels the pending timer", () => {
    const { controller, changes, advance } = setup();
    controller.start();
    controller.dispose();
    advance(IDLE * 2);
    expect(changes).toEqual([]);
  });
});
