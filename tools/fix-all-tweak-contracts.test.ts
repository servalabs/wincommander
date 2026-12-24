import { expect, test } from "bun:test";
import { spawnSync } from "node:child_process";

// Both scripts mock every Windows write; they never change this machine.
const runContract = (script: string) => spawnSync("powershell.exe", ["-NoProfile", "-NonInteractive", "-ExecutionPolicy", "Bypass", "-File", script], { encoding: "utf8", windowsHide: true });

test.skipIf(process.platform !== "win32")("Remove Copilot & AI confirms the probed policy and names failed cleanup steps", () => {
  const result = runContract("tools/test-copilot-ai-removal.ps1");
  expect(result.stderr.trim()).toBe("");
  expect(result.status).toBe(0);
  expect(result.stdout).toContain("PASS: optional cleanup failure keeps a confirmed Copilot policy as removed and names the step");
  expect(result.stdout).toContain("PASS: policy write failure reports the Windows reason and stops");
}, 30_000);

test.skipIf(process.platform !== "win32")("Disable System Traces verifies boot configuration and reports service-owned sessions", () => {
  const result = runContract("tools/test-diagnostic-tracing.ps1");
  expect(result.stderr.trim()).toBe("");
  expect(result.status).toBe(0);
  expect(result.stdout).toContain("service-owned sessions and specific partial failures were verified with mocks");
}, 30_000);

test.skipIf(process.platform !== "win32")("Taskbar, Search, Consumer Features and browser extensions write only what their labels say", () => {
  const result = runContract("tools/test-fix-all-ui-items.ps1");
  expect(result.stderr.trim()).toBe("");
  expect(result.status).toBe(0);
  for (const check of [
    "Taskbar Debloat writes only the current user's button values, leaves alignment and Widgets policy alone",
    "Taskbar Debloat undo restores or removes every value it wrote",
    "Taskbar Debloat reaches other profiles only with the all-users scope",
    "End Task on Taskbar respects the requested scope",
    "Bing Search writes BingSearchEnabled and DisableSearchBoxSuggestions, and undo removes both",
    "Consumer Features works per user on Pro without the Enterprise-only policy",
    "Chromium hardening force-installs only the extensions the user selected",
    "Firefox hardening removes a deselected extension",
  ]) expect(result.stdout).toContain(`PASS: ${check}`);
}, 60_000);
