import { describe, expect, test } from "bun:test";
import { createElement, type ComponentProps } from "react";
import { renderToStaticMarkup } from "react-dom/server";
import IndexControls from "./IndexControls";

const defaults: ComponentProps<typeof IndexControls> = {
  expanded: false, onToggle: () => {}, indexStatus: null,
  indexDisplayError: null, foldersReindexing: false, managementError: null,
  interruptedSearchCandidate: false, recoveringIndex: false, recoveryNotice: null, onRecoverIndex: () => {},
  privacyStatus: null, roots: ["C:\\Documents"], reindexing: false, rescanning: false,
  onReindex: () => {}, onRescan: () => {}, onAddFolders: () => {}, onRemoveFolder: () => {},
};
const render = (props: Partial<typeof defaults> = {}) =>
  renderToStaticMarkup(createElement(IndexControls, { ...defaults, ...props }));

describe("always available index controls", () => {
  test("only offers recovery when an interrupted candidate is reported", () => {
    expect(render()).not.toContain("Recover interrupted search");
    expect(render({ interruptedSearchCandidate: true })).toContain("Recover interrupted search");
    expect(render({ interruptedSearchCandidate: true, recoveringIndex: true })).toContain("Recovering search");
  });
  test("existing folders keep an accessible settings button without a query or results", () => {
    const markup = render();
    expect(markup).toContain("Indexed folders");
    expect(markup).toContain('aria-expanded="false"');
    expect(markup).toContain('aria-controls="sfp-indexed-folders"');
    expect(markup).not.toContain('role="listbox"');
    expect(markup).not.toContain("Add folder to index");
  });

  test("opening settings exposes one add button and the configured folder", () => {
    const markup = render({ expanded: true });
    expect(markup).toContain('aria-expanded="true"');
    expect(markup).toContain('id="sfp-indexed-folders"');
    expect(markup).toContain("C:\\Documents");
    expect(markup.match(/title="Add folder to index"/g)?.length).toBe(1);
  });

  test("first-run setup opens automatically with a single add action", () => {
    const markup = render({ roots: [] });
    expect(markup).toContain('aria-expanded="true"');
    expect(markup).toContain("No folders indexed");
    expect(markup.match(/title="Add folder to index"/g)?.length).toBe(1);
  });

  test("folder updates prevent overlapping add, remove, rescan and rebuild requests", () => {
    const markup = render({ expanded: true, foldersReindexing: true });
    expect(markup.match(/disabled=""/g)?.length).toBe(4);
    expect(markup).toContain("updating folders");
  });

  test("shows used space against the budget and warns when the index is full", () => {
    const status = { indexed_docs: 10, pending_docs: 0, is_indexing: false, last_error: null, index_size_bytes: 120 * 1024 * 1024, max_index_bytes: 2 * 1024 ** 3, budget_state: "ok" as const, skipped_for_budget: 0, eligible_files: 0 };
    expect(render({ indexStatus: status })).toContain("120 MB of 2.0 GB");
    expect(render({ indexStatus: status })).not.toContain("not being added");
    expect(render({ indexStatus: { ...status, budget_state: "full" } })).toContain("new files are not being added");
  });

  test("asks what to do when the index is paused, with the raise steps and the real figures", () => {
    const paused = { indexed_docs: 900, pending_docs: 0, is_indexing: false, last_error: null, index_size_bytes: 1.6 * 1024 ** 3, max_index_bytes: 2 * 1024 ** 3, budget_state: "paused" as const, skipped_for_budget: 370, eligible_files: 1000 };
    const handlers = { onKeepIndexLimit: () => {}, onRaiseIndexLimit: () => {}, maxIndexBytes: 2 * 1024 ** 3 };
    const markup = render({ indexStatus: paused, ...handlers });
    expect(markup).toContain("Search index is full: 1.6 GB of its 2.0 GB limit used");
    expect(markup).toContain("63% of your files are indexed");
    expect(markup).toContain("Keep 2.0 GB");
    expect(markup).toContain("Raise by 3 GB (to 5 GB)");
    expect(markup).not.toContain("Raise limit to");
    expect(markup).toContain("Choose folders");
    expect(markup).toContain("File-name search is not affected");
    // Once decided ("full"), only the quiet notice remains.
    const kept = render({ indexStatus: { ...paused, budget_state: "full" }, ...handlers });
    expect(kept).not.toContain("Keep 2.0 GB");
    expect(kept).toContain("new files are not being added");
  });

  test("a 13 GB cap that fills up offers 16 GB, and low disk space blocks the raise and says so", () => {
    const GIB = 1024 ** 3;
    const paused = { indexed_docs: 900, pending_docs: 0, is_indexing: false, last_error: null, index_size_bytes: 13 * GIB, max_index_bytes: 13 * GIB, budget_state: "paused" as const, skipped_for_budget: 5, eligible_files: 1000 };
    const handlers = { onKeepIndexLimit: () => {}, onRaiseIndexLimit: () => {}, maxIndexBytes: 13 * GIB };
    const markup = render({ indexStatus: paused, ...handlers });
    expect(markup).toContain("Keep 13 GB");
    expect(markup).toContain("Raise by 3 GB (to 16 GB)");
    expect(markup).not.toContain("not enough free disk space");
    const tight = render({ indexStatus: { ...paused, disk_headroom_bytes: GIB }, ...handlers });
    expect(tight).toContain("Not enough free disk space to raise the limit to 16 GB");
    expect(tight).toMatch(/<button[^>]*disabled=""[^>]*>Raise by 3 GB/);
    const low = render({ indexStatus: { ...paused, budget_state: "low_disk" as const, disk_headroom_bytes: 0 }, ...handlers });
    expect(low).toContain("not enough free disk space");
    expect(low).not.toContain("Keep 13 GB");
    expect(low).toMatch(/<button[^>]*disabled=""[^>]*>Raise by 3 GB/);
    expect(low).toContain("Choose folders");
  });

  test("offers the size limit only inside the opened settings and keeps it usable while busy", () => {
    const props = { maxIndexBytes: 2 * 1024 ** 3, onChangeMaxIndexBytes: () => {} };
    expect(render(props)).not.toContain("Index size limit");
    const open = render({ ...props, expanded: true, foldersReindexing: true });
    expect(open).toContain('aria-label="Index size limit"');
    expect(open).toContain("2 GB");
    expect(open).toContain('aria-label="Custom index size limit in GB"');
    expect(open.match(/disabled=""/g)?.length).toBe(5);
  });

  test("management failures remain visible even with settings collapsed", () => {
    const markup = render({ managementError: "Could not add that folder. Try again." });
    expect(markup).toContain('role="alert"');
    expect(markup).toContain("Could not add that folder. Try again.");
  });
});
