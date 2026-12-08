import { expect, test } from "bun:test";
import { readdirSync, readFileSync, statSync } from "node:fs";
import { join, relative } from "node:path";
import { BACKEND_STATUS_CONTRACT } from "../src/lib/backendStatusContract";

const SCRIPTS = join(import.meta.dir, "..", "src-tauri", "commander-free", "scripts");
// `status = 'x'` keys and `.status = 'x'` assignments; `$status` locals are not receipts.
const STATUS_LITERAL = /(?<![$\w])status\s*=\s*['"]([^'"\s]+)['"]/g;
const EXPLAINED = /\b(message|error|reason|warning)\s*=/;
// Failure receipts that predate the explanation rule; callers treat these as self-describing.
const UNEXPLAINED_FAILURES = new Set([
  "modules/apps/bcu-uninstaller.ps1:cancelled",
  "modules/privacy/cleanup.ps1:unsupported",
]);

function scripts(dir: string): string[] {
  return readdirSync(dir).flatMap(name => {
    const path = join(dir, name);
    return statSync(path).isDirectory() ? scripts(path) : name.endsWith(".ps1") ? [path] : [];
  });
}

const occurrences = scripts(SCRIPTS).flatMap(path => {
  const file = relative(SCRIPTS, path).replaceAll("\\", "/");
  return readFileSync(path, "utf8").split(/\r?\n/).flatMap((line, index) =>
    [...line.matchAll(STATUS_LITERAL)].map(match => ({ file, line: index + 1, text: line, status: match[1] })));
});
const tierOf = new Map<string, string>(
  Object.entries(BACKEND_STATUS_CONTRACT).flatMap(([tier, statuses]) => statuses.map(status => [status, tier] as [string, string])));

test("every status a backend script returns is classified by the receipt contract", () => {
  expect(occurrences.length).toBeGreaterThan(400);
  const unclassified = occurrences.filter(entry => !tierOf.has(entry.status))
    .map(entry => `${entry.file}:${entry.line} status '${entry.status}'`);
  expect(unclassified).toEqual([]);
});

test("receipt contract tiers are disjoint so one word cannot mean success and refusal", () => {
  const all = Object.values(BACKEND_STATUS_CONTRACT).flat();
  expect(new Set(all).size).toBe(all.length);
});

test("a failure status on a one-line receipt carries its reason, so success is never spelled as a refusal", () => {
  // Block-WDigestCredentials once returned @{ status = 'blocked' } on success; the
  // dashboard, Fix All and settings sync all read that as a refused change.
  const unexplained = occurrences.filter(entry =>
    (tierOf.get(entry.status) === "failed" || tierOf.get(entry.status) === "notApplied")
    && /@\{.*\}/.test(entry.text) && !EXPLAINED.test(entry.text)
    && !UNEXPLAINED_FAILURES.has(`${entry.file}:${entry.status}`))
    .map(entry => `${entry.file}:${entry.line} status '${entry.status}' has no message/error/reason/warning`);
  expect(unexplained).toEqual([]);
});

test("hardening Block-* commands report applied instead of the refusal status", () => {
  const blocked = occurrences.filter(entry => entry.status === "blocked" && entry.file.startsWith("modules/tweaks/"));
  expect(blocked.map(entry => `${entry.file}:${entry.line}`)).toEqual([]);
});
