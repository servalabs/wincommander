// SPDX-License-Identifier: AGPL-3.0-or-later
import { describe, expect, test } from "bun:test";
import {
  BUILDING_MAX_RETRIES,
  BUILDING_RETRY_MS,
  FileSearchSupersededError,
  REPROBE_AFTER_MS,
  buildIndexQuery,
  createFileIndexSearch,
  indexFilterTokens,
} from "./fileIndexSearch";
import type { FileNameSearchRequest } from "./fileIndexSearch";
import type { SearchResponse } from "./fileNameSearch";

const row = (name: string) => ({ name, directory: "C:\\d", full_path: `C:\\d\\${name}`, size: "1", modified: "" });
const reply = (...names: string[]): SearchResponse => ({ results: names.map(row), total: names.length, query: "" });

type Handler = (command: string, args: Record<string, unknown>) => Promise<unknown>;

function harness(handler: Handler) {
  const calls: Array<{ command: string; args: Record<string, unknown> }> = [];
  const sleeps: number[] = [];
  let clock = 1_000;
  const search = createFileIndexSearch({
    invoke: (command, args) => { calls.push({ command, args }); return handler(command, args); },
    sleep: async (ms) => { sleeps.push(ms); clock += ms; },
    now: () => clock,
  });
  return { search, calls, sleeps, advance: (ms: number) => { clock += ms; } };
}

const request = (over: Partial<FileNameSearchRequest> = {}): FileNameSearchRequest => ({
  indexQuery: "budget 2024",
  maxResults: 50,
  everythingArgs: { query: "*budget*2024*", maxResults: 50 },
  ...over,
});

const commandsOf = (calls: Array<{ command: string }>) => calls.map((c) => c.command);

describe("index query building", () => {
  test("raw text is sent unchanged with filters as leading tokens", () => {
    expect(buildIndexQuery('  "annual report" 2024 ', ["ext:pdf;docx", "size:>1gb"]))
      .toBe('ext:pdf;docx size:>1gb "annual report" 2024');
  });

  test("text with wildcards and no filters is passed through untouched", () => {
    expect(buildIndexQuery("rep*rt?.pdf", [])).toBe("rep*rt?.pdf");
  });

  test("chip plan keeps filter tokens, drops wrapped words, and refuses tokens the index lacks", () => {
    expect(indexFilterTokens(["file:", "ext:pdf", "*budget*", "dm:thisweek"])).toEqual(["file:", "ext:pdf", "dm:thisweek"]);
    expect(indexFilterTokens(["empty:", "*a*"])).toBeNull();
    expect(indexFilterTokens(["<C:|D:>"])).toBeNull();
  });
});

describe("searching names", () => {
  test("a ready index answers with the engine order and sends the query it was given", async () => {
    const h = harness(async () => reply("z.txt", "a.txt"));
    const resp = await h.search(request({ scopePath: "D:\\Work" }));
    expect(resp.source).toBe("index");
    expect(resp.results.map((r) => r.name)).toEqual(["z.txt", "a.txt"]);
    expect(h.calls).toEqual([{ command: "search_files", args: { query: "budget 2024", maxResults: 50, scopePath: "D:\\Work" } }]);
  });

  test("FILE_INDEX_UNAVAILABLE falls back to Everything with the old query", async () => {
    const h = harness(async (command) => {
      if (command === "search_files") throw "FILE_INDEX_UNAVAILABLE";
      return reply("b.txt");
    });
    const resp = await h.search(request());
    expect(resp.source).toBe("everything");
    expect(h.calls[1]).toEqual({ command: "search_everything", args: { query: "*budget*2024*", maxResults: 50 } });
  });

  test("an unknown-command rejection falls back too", async () => {
    const h = harness(async (command) => {
      if (command === "search_files") throw "Command search_files not found";
      return reply("b.txt");
    });
    expect((await h.search(request())).source).toBe("everything");
  });

  test("a request the index cannot express goes straight to Everything", async () => {
    const h = harness(async () => reply("b.txt"));
    await h.search(request({ indexQuery: null }));
    expect(commandsOf(h.calls)).toEqual(["search_everything"]);
  });

  test("FILE_INDEX_BUILDING retries every 700 ms and then succeeds, showing the preparing state once", async () => {
    let attempts = 0;
    const preparing: boolean[] = [];
    const h = harness(async () => {
      attempts += 1;
      if (attempts < 4) throw new Error("FILE_INDEX_BUILDING");
      return reply("ready.txt");
    });
    const resp = await h.search(request({ onPreparing: (p) => preparing.push(p) }));
    expect(resp.source).toBe("index");
    expect(h.sleeps).toEqual([BUILDING_RETRY_MS, BUILDING_RETRY_MS, BUILDING_RETRY_MS]);
    expect(preparing).toEqual([true, false]);
  });

  test("gives up after 12 retries and falls back to Everything", async () => {
    const h = harness(async (command) => {
      if (command === "search_files") throw "FILE_INDEX_BUILDING";
      return reply("b.txt");
    });
    const resp = await h.search(request());
    expect(resp.source).toBe("everything");
    expect(commandsOf(h.calls).filter((c) => c === "search_files")).toHaveLength(BUILDING_MAX_RETRIES + 1);
    expect(h.sleeps).toHaveLength(BUILDING_MAX_RETRIES);
  });

  test("a newer search cancels an older retry loop", async () => {
    let newest = 1;
    let sleeps = 0;
    const search = createFileIndexSearch({
      invoke: async () => { throw "FILE_INDEX_BUILDING"; },
      sleep: async () => { sleeps += 1; newest = 2; },
      now: () => 1,
    });
    const outcome = await search(request({ isCancelled: () => newest !== 1 })).catch((e: unknown) => e);
    expect(outcome instanceof FileSearchSupersededError).toBe(true);
    expect(sleeps).toBe(1);
  });

  test("after a fallback the index is re-probed only after 60 seconds", async () => {
    let indexUp = false;
    const h = harness(async (command) => {
      if (command === "search_files") {
        if (!indexUp) throw "FILE_INDEX_UNAVAILABLE";
        return reply("idx.txt");
      }
      return reply("ev.txt");
    });
    await h.search(request());
    h.advance(REPROBE_AFTER_MS - 1);
    indexUp = true;
    expect((await h.search(request())).source).toBe("everything");
    expect(commandsOf(h.calls).filter((c) => c === "search_files")).toHaveLength(1);
    h.advance(2);
    expect((await h.search(request())).source).toBe("index");
    expect((await h.search(request())).source).toBe("index");
  });

  test("a failed re-probe waits another 60 seconds", async () => {
    const h = harness(async (command) => {
      if (command === "search_files") throw "FILE_INDEX_UNAVAILABLE";
      return reply("ev.txt");
    });
    await h.search(request());
    h.advance(REPROBE_AFTER_MS + 1);
    await h.search(request());
    await h.search(request());
    expect(commandsOf(h.calls).filter((c) => c === "search_files")).toHaveLength(2);
  });

  test("other errors are shown, not swallowed or retried through Everything", async () => {
    const h = harness(async () => { throw new Error("Access denied"); });
    const outcome = await h.search(request()).catch((e: unknown) => e);
    expect(String(outcome)).toContain("Access denied");
    expect(commandsOf(h.calls)).toEqual(["search_files"]);
  });
});
