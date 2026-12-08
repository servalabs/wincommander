import { expect, test } from "bun:test";
import { spawnSync } from "node:child_process";

// Both scripts mock every Windows write; they never change this machine.
const runContract = (script: string) => spawnSync("powershell.exe", ["-NoProfile", "-NonInteractive", "-ExecutionPolicy", "Bypass", "-File", script], { encoding: "utf8", windowsHide: true });

test.skipIf(process.platform !== "win32")("Block Telemetry writes and undoes exactly its own values", () => {
  const result = runContract("tools/tests/block-telemetry-scope.test.ps1");
  expect(result.stderr.trim()).toBe("");
  expect(result.status).toBe(0);
  expect(result.stdout).toContain("PASS: Block Telemetry writes exactly the specified telemetry values, one service and seven tasks");
  expect(result.stdout).toContain("PASS: undo removes every value it wrote plus legacy values");
  expect(result.stdout).toContain("PASS: undo keeps values and tasks that a still-active sibling toggle shares");
}, 30_000);

test.skipIf(process.platform !== "win32")("privacy policies verify readback and Office logging skips a PC without Office", () => {
  const result = runContract("tools/test-privacy-policy-readback.ps1");
  expect(result.stderr.trim()).toBe("");
  expect(result.status).toBe(0);
  expect(result.stdout).toContain("PASS: Office logging is not applicable and writes nothing without Office");
}, 30_000);
