import { expect, test } from "bun:test";
import { spawnSync } from "node:child_process";

// Unlike the mocked contracts, this one writes real registry values, but only
// under one throwaway HKCU:\Software\WC_EraseTest_<guid> key it removes itself.
test.skipIf(process.platform !== "win32")("Invoke-7Erase really removes registry values and keys and reports a failed erase", () => {
  const result = spawnSync("powershell.exe", ["-NoProfile", "-NonInteractive", "-ExecutionPolicy", "Bypass", "-File", "tools/tests/registry-erase.test.ps1"], { encoding: "utf8", windowsHide: true });
  expect(result.stderr.trim()).toBe("");
  expect(result.stdout).not.toContain("FAIL:");
  expect(result.status).toBe(0);
  expect(result.stdout).toContain("PASS: registry erase removes what it reports removing");
}, 60_000);
