// The backend refuses policy-hidden trace wipes from its own list
// (src-tauri/commander-free/src/rollout_admin/trace_wipes.rs). This test keeps that list and the
// screens' TRACE_WIPE_IDS from drifting apart.
import { describe, expect, test } from "bun:test";
import { readFileSync } from "node:fs";
import { ALL_CATEGORIES } from "./cleanupCategories";
import { TRACE_WIPE_IDS } from "./traceWipePolicy";

const root = new URL("../../../", import.meta.url);
const read = (relative: string) => readFileSync(new URL(relative, root), "utf8");

const rust = read("src-tauri/commander-free/src/rollout_admin/trace_wipes.rs");
const listIn = (name: string): string[] => {
  const start = rust.indexOf(`pub const ${name}:`);
  const open = rust.indexOf("= &[", start);
  const close = rust.indexOf("];", open);
  if (start < 0 || open < 0 || close < 0) throw new Error(`${name} not found in trace_wipes.rs`);
  return [...rust.slice(open, close).matchAll(/"([^"]+)"/g)].map((m) => m[1]);
};
const RUST_COMMANDS = new Set(listIn("TRACE_WIPE_COMMANDS"));
const RUST_CATEGORIES = new Set(listIn("TRACE_WIPE_CATEGORY_IDS"));

const SOURCES = [read("src/hooks/useBackend.ts"), read("src/lib/searchMaintenanceClient.ts")];

/** The backend command a Cleanup clear wrapper sends: `key: (...) => execute<...>("Command-Name"`. */
function commandFor(clearDataKey: string): string | undefined {
  for (const source of SOURCES) {
    const at = source.search(new RegExp(`\\b${clearDataKey}\\s*:`));
    if (at < 0) continue;
    // The wrapper may wrap onto the next line; the command is the first quoted name after execute(.
    const named = /execute(?:<[^\n]*?>)?\(\s*"([A-Za-z-]+)"/.exec(source.slice(at, at + 300));
    if (named) return named[1];
  }
  return undefined;
}

describe("backend trace-wipe guard list", () => {
  test("covers exactly the Cleanup categories that HideTraceWipes hides", () => {
    expect([...RUST_CATEGORIES].sort()).toEqual([...TRACE_WIPE_IDS].sort());
  });

  test("names the backend command behind every hidden category that has one", () => {
    const missing: string[] = [];
    for (const category of ALL_CATEGORIES.filter((c) => TRACE_WIPE_IDS.has(c.id) && c.clearDataKey)) {
      const command = commandFor(category.clearDataKey);
      if (!command) missing.push(`${category.id}: no backend command found for ${category.clearDataKey}`);
      else if (!RUST_COMMANDS.has(command)) missing.push(`${category.id} -> ${command}`);
    }
    expect(missing).toEqual([]);
  });
});
