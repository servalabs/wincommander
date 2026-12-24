// SPDX-License-Identifier: AGPL-3.0-or-later
// Shared Tauri-bound instance of the name-search helper. One instance so the
// Search Files panel and the chip search share the "index unavailable" memory.
// Lives in hooks/ because raw invoke() is only allowed there.

import { invoke } from "@tauri-apps/api/core";
import { createFileIndexSearch } from "@/lib/fileIndexSearch";

export const searchFileNames = createFileIndexSearch({
  invoke: (command, args) => invoke(command, args),
  sleep: (ms) => new Promise((resolve) => setTimeout(resolve, ms)),
  now: () => Date.now(),
});
