import { describe, expect, test } from "bun:test";
import {
  APP_INSTALL_CONCURRENCY,
  formatInstallSummary,
  readInstallResultStatus,
  runInstallStepsConcurrently,
  startInstallPool,
} from "./installQueue";

const tick = (ms = 1) => new Promise(resolve => setTimeout(resolve, ms));

describe("app install pool", () => {
  test("dispatches installs in parallel up to the concurrency limit", async () => {
    let active = 0;
    let maxActive = 0;
    const queue = Array.from({ length: 21 }, (_, index) => `app-${index}`);
    const started: string[] = [];
    await runInstallStepsConcurrently(queue, async (id) => {
      started.push(id);
      active += 1;
      maxActive = Math.max(maxActive, active);
      await tick(3);
      active -= 1;
    });
    expect(maxActive).toBe(APP_INSTALL_CONCURRENCY);
    expect(maxActive).toBeGreaterThan(1);
    expect(started).toHaveLength(21);
    expect(queue).toHaveLength(0);
  });

  test("one app's failure or timeout never stops or fails the others", async () => {
    const completed: string[] = [];
    await runInstallStepsConcurrently(["vcredist", "git", "7zip", "vlc", "obs"], async (id) => {
      await tick();
      if (id === "vcredist") throw new Error("timed out");
      completed.push(id);
    });
    expect(completed.sort()).toEqual(["7zip", "git", "obs", "vlc"]);
  });

  test("apps added mid-run start on a free slot instead of waiting for a busy worker", async () => {
    const queue = ["slow"];
    const started: string[] = [];
    let releaseSlow: () => void = () => undefined;
    const pool = startInstallPool(queue, async (id) => {
      started.push(id);
      if (id === "slow") await new Promise<void>(resolve => { releaseSlow = resolve; });
    });
    queue.push("late");
    pool.topUp();
    await tick();
    expect(started).toEqual(["slow", "late"]);
    releaseSlow();
    await pool.done;
  });

  test("topUp after the pool finished is a no-op; the caller's loop owns leftovers", async () => {
    const queue = ["a"];
    const pool = startInstallPool(queue, async () => undefined);
    await pool.done;
    queue.push("b");
    pool.topUp();
    await tick();
    expect(queue).toEqual(["b"]);
  });
});

describe("install result summary", () => {
  test("already-installed apps are not counted as installed", () => {
    expect(readInstallResultStatus({ results: [{ id: "Microsoft.VCRedist.2015+.x64", status: "already-installed" }] }, "Microsoft.VCRedist.2015+.x64")).toBe("already-installed");
    expect(readInstallResultStatus({ results: [{ id: "Git.Git", status: "installed" }] }, "Git.Git")).toBe("installed");
    expect(formatInstallSummary({ installed: 20, alreadyInstalled: 1, rebootRequired: 0 })).toBe("20 apps installed successfully; 1 already installed.");
  });

  test("a single fresh install is named and a restart requirement is surfaced", () => {
    expect(readInstallResultStatus({ results: [{ id: "Microsoft.VCRedist.2015+.x64", status: "installed-reboot-required" }] }, "Microsoft.VCRedist.2015+.x64")).toBe("installed-reboot-required");
    expect(formatInstallSummary({ installed: 1, alreadyInstalled: 0, rebootRequired: 1 }, "Visual C++ 2015-2022 (x64)"))
      .toBe("Visual C++ 2015-2022 (x64) installed successfully. Restart Windows to finish 1 install.");
  });

  test("no summary when nothing succeeded", () => {
    expect(formatInstallSummary({ installed: 0, alreadyInstalled: 0, rebootRequired: 0 })).toBeNull();
  });
});
