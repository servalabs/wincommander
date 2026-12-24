// SPDX-License-Identifier: AGPL-3.0-or-later
import { describe, expect, test } from "bun:test";
import { PANEL_MANIFESTS } from "./panels";

describe("Search Files panel", () => {
  test("opens on a PC without Everything, because the service index answers", () => {
    const panel = PANEL_MANIFESTS.find((manifest) => manifest.id === "search-files");
    expect(panel?.id).toBe("search-files");
    expect(panel?.requiresDependency).toBeUndefined();
  });
});
