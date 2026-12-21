import { describe, expect, test } from "bun:test";
import { spawnSync } from "node:child_process";

// Both scripts are mocked: no Edge uninstall and no winget install runs. The
// winget script also drives harmless PowerShell children through a test-only
// named mutex to reproduce installs queueing behind winget's install lock.
function runPowerShellTest(path: string) {
  return spawnSync("powershell.exe", ["-NoProfile", "-NonInteractive", "-ExecutionPolicy", "Bypass", "-File", path], { encoding: "utf8", timeout: 180_000 });
}

describe("Packages & Apps backend outcomes", () => {
  test.skipIf(process.platform !== "win32")("Edge removal reports what Windows shows, not what setup.exe returned", () => {
    const result = runPowerShellTest("tools/tests/edge-removal-outcome.test.ps1");
    expect(`${result.stdout}\n${result.stderr}`).toContain("Passed: Edge removal");
    expect(result.stderr.trim()).toBe("");
    expect(result.status).toBe(0);
  }, 180_000);

  test.skipIf(process.platform !== "win32")("winget installs are not charged for time queued behind another install and verify unknown outcomes", () => {
    const result = runPowerShellTest("tools/tests/winget-install-outcome.test.ps1");
    expect(`${result.stdout}\n${result.stderr}`).toContain("Passed: winget installs");
    expect(result.stderr.trim()).toBe("");
    expect(result.status).toBe(0);
  }, 180_000);

  test.skipIf(process.platform !== "win32")("System Cleaner keeps the hash check and the OneDrive delete guard is removed", () => {
    const result = runPowerShellTest("tools/tests/dependency-safety.test.ps1");
    expect(`${result.stdout}\n${result.stderr}`).toContain("Passed: System Cleaner");
    expect(result.stderr.trim()).toBe("");
    expect(result.status).toBe(0);
  }, 180_000);
});
