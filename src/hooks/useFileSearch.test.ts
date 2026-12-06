// SPDX-License-Identifier: AGPL-3.0-or-later
import { describe, expect, test } from "bun:test";
import { FILE_SEARCH_DEBOUNCE_MS, cancelPendingFileSearch } from "./useFileSearch";
import { orderFileNameRows } from "@/lib/fileNameSearch";
import type { SearchResult } from "@/lib/fileNameSearch";

const row = (name: string, size = "10", directory = "C:\\Users\\a"): SearchResult =>
  ({ name, directory, full_path: `${directory}\\${name}`, size, modified: "" });

describe("name result order", () => {
  const rows = [row("notes.txt"), row("zeta.lnk"), row("folder", "0"), row("app.exe", "10", "C:\\Program Files\\x")];

  test("index results keep the engine's order", () => {
    expect(orderFileNameRows(rows, "index").map((r) => r.name)).toEqual(["notes.txt", "zeta.lnk", "folder", "app.exe"]);
  });

  test("Everything results keep the client sort: shortcuts, apps, files, folders last", () => {
    expect(orderFileNameRows(rows, "everything").map((r) => r.name)).toEqual(["zeta.lnk", "app.exe", "notes.txt", "folder"]);
  });

  test("results with no recorded source are treated as Everything results", () => {
    expect(orderFileNameRows(rows, undefined)[0]?.name).toBe("zeta.lnk");
  });
});

describe("typing delay", () => {
  test("the index answers in milliseconds so typing settles after 80 ms", () => {
    expect(FILE_SEARCH_DEBOUNCE_MS).toBe(80);
  });
});

describe("filename search cancellation", () => {
  test("clear and mount changes cancel queued queries and invalidate late responses", async () => {
    let searches = 0;
    const timer = { current: setTimeout(() => { searches += 1; }, 1) as ReturnType<typeof setTimeout> | null };
    const request = { current: 1 };
    const responseRequest = request.current;
    cancelPendingFileSearch(timer, request);
    await new Promise((resolve) => setTimeout(resolve, 10));
    expect(searches).toBe(0);
    expect(timer.current).toBeNull();
    expect(request.current).not.toBe(responseRequest);
  });

});
