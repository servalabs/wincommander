// winget runs installers one at a time machine-wide (its cross-process install
// lock); downloads and package resolution run in parallel. Four workers keep
// one installer busy while three more apps download or wait for the lock, so a
// large batch finishes no later than dispatching every app at once, without
// starting a PowerShell + winget process per selected app. Time an app spends
// waiting for the lock is not charged to its deadline (Install-WingetApps).
export const APP_INSTALL_CONCURRENCY = 4;

export interface InstallPool {
  /** Resolves once every worker has drained the queue and stopped. */
  done: Promise<void>;
  /** Starts idle workers (up to the limit) for items pushed after the start. */
  topUp: () => void;
}

/**
 * Drains `queue` with up to `limit` concurrent runs. Items pushed onto the
 * same array while it drains are picked up by running workers, and topUp()
 * adds workers for them when fewer than `limit` are running. A rejected run
 * never stops the others: each run owns its own failure reporting.
 */
export function startInstallPool<T>(
  queue: T[],
  run: (item: T) => Promise<unknown>,
  limit: number = APP_INSTALL_CONCURRENCY,
): InstallPool {
  let active = 0;
  let finished = false;
  let resolveDone: () => void = () => undefined;
  const done = new Promise<void>(resolve => { resolveDone = resolve; });
  const worker = async () => {
    try {
      while (queue.length > 0) {
        const item = queue.shift() as T;
        try {
          await run(item);
        } catch {
          // Reported by the step itself.
        }
      }
    } finally {
      active -= 1;
      if (active === 0) {
        finished = true;
        resolveDone();
      }
    }
  };
  const topUp = () => {
    if (finished) return;
    const extra = Math.min(Math.max(1, limit) - active, queue.length);
    for (let index = 0; index < extra; index += 1) {
      active += 1;
      void worker();
    }
  };
  topUp();
  if (active === 0) {
    finished = true;
    resolveDone();
  }
  return { done, topUp };
}

export function runInstallStepsConcurrently<T>(
  queue: T[],
  run: (item: T) => Promise<unknown>,
  limit: number = APP_INSTALL_CONCURRENCY,
): Promise<void> {
  return startInstallPool(queue, run, limit).done;
}

export type InstallResultStatus = "installed" | "installed-reboot-required" | "already-installed";

/** The backend's per-app status for a successful Install-WingetApps call. */
export function readInstallResultStatus(data: unknown, packageId: string): InstallResultStatus {
  const results = (data as { results?: Array<{ id?: string; status?: string }> } | null)?.results ?? [];
  const status = results.find(result => result?.id === packageId)?.status;
  return status === "already-installed" || status === "installed-reboot-required" ? status : "installed";
}

export function formatInstallSummary(
  counts: { installed: number; alreadyInstalled: number; rebootRequired: number },
  singleInstalledName?: string,
): string | null {
  const parts: string[] = [];
  if (counts.installed === 1) parts.push(`${singleInstalledName ?? "1 app"} installed successfully`);
  else if (counts.installed > 1) parts.push(`${counts.installed} apps installed successfully`);
  if (counts.alreadyInstalled > 0) parts.push(`${counts.alreadyInstalled} already installed`);
  if (parts.length === 0) return null;
  const restart = counts.rebootRequired > 0
    ? ` Restart Windows to finish ${counts.rebootRequired === 1 ? "1 install" : `${counts.rebootRequired} installs`}.`
    : "";
  return `${parts.join("; ")}.${restart}`;
}
