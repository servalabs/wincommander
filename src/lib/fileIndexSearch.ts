// SPDX-License-Identifier: AGPL-3.0-or-later
// One entry point for file-NAME search. Prefers the built-in index
// (`search_files`) and falls back to the Everything path (`search_everything`)
// exactly as before when the index is unavailable. Pure logic lives in
// createFileIndexSearch so it can be tested with an injected invoker and timer.

import type { SearchResponse } from "./fileNameSearch";

export const FILE_INDEX_BUILDING = "FILE_INDEX_BUILDING";
export const FILE_INDEX_UNAVAILABLE = "FILE_INDEX_UNAVAILABLE";
export const BUILDING_RETRY_MS = 700;
export const BUILDING_MAX_RETRIES = 12;
export const REPROBE_AFTER_MS = 60_000;

export class FileSearchSupersededError extends Error {
  constructor() {
    super("File search superseded by a newer search");
    this.name = "FileSearchSupersededError";
  }
}

export interface FileNameSearchRequest {
  /** Raw text plus filter tokens for the index; null when the index cannot express this search. */
  indexQuery: string | null;
  maxResults: number;
  scopePath?: string;
  /** Exact arguments for today's `search_everything` path. */
  everythingArgs: Record<string, unknown>;
  /** True once a newer search replaced this one; stops the retry loop. */
  isCancelled?: () => boolean;
  onPreparing?: (preparing: boolean) => void;
}

export interface FileIndexSearchDeps {
  invoke: (command: string, args: Record<string, unknown>) => Promise<unknown>;
  sleep: (ms: number) => Promise<void>;
  now: () => number;
}

function messageOf(error: unknown): string {
  return error instanceof Error ? error.message : String(error);
}

// Tauri rejects an unregistered command with "Command <name> not found".
function isUnknownSearchFilesCommand(message: string): boolean {
  return /command\s+search_files\s+not\s+found/i.test(message);
}

export function isIndexUnavailableError(error: unknown): boolean {
  const message = messageOf(error);
  return message.includes(FILE_INDEX_UNAVAILABLE) || isUnknownSearchFilesCommand(message);
}

export function isIndexBuildingError(error: unknown): boolean {
  return messageOf(error).includes(FILE_INDEX_BUILDING);
}

// Filters go first so an unbalanced quote in the user's text cannot swallow them.
export function buildIndexQuery(rawText: string, filterTokens: string[]): string {
  return [...filterTokens, rawText.trim()].filter(Boolean).join(" ");
}

const INDEX_FILTER_TOKEN = /^(file:|folder:|ext:|size:|dm:)/;
const WORD_TOKEN = /^\*.*\*$/;

/** Filter tokens of an Everything plan, or null when it holds one the index lacks. */
export function indexFilterTokens(planTokens: string[]): string[] | null {
  const filters: string[] = [];
  for (const token of planTokens) {
    if (INDEX_FILTER_TOKEN.test(token)) filters.push(token);
    else if (!WORD_TOKEN.test(token)) return null;
  }
  return filters;
}

export function createFileIndexSearch(deps: FileIndexSearchDeps) {
  // 0 = index in use; otherwise the time at which one probe may try it again.
  let reprobeAt = 0;

  async function viaEverything(request: FileNameSearchRequest): Promise<SearchResponse> {
    const response = await deps.invoke("search_everything", request.everythingArgs) as SearchResponse;
    return { ...response, source: "everything" };
  }

  return async function searchFileNames(request: FileNameSearchRequest): Promise<SearchResponse> {
    const { indexQuery } = request;
    if (indexQuery === null) return viaEverything(request);
    const now = deps.now();
    if (reprobeAt !== 0) {
      if (now < reprobeAt) return viaEverything(request);
      // Claim the probe slot so concurrent searches do not all re-probe.
      reprobeAt = now + REPROBE_AFTER_MS;
    }

    let retries = 0;
    let preparing = false;
    try {
      for (;;) {
        if (request.isCancelled?.()) throw new FileSearchSupersededError();
        try {
          const response = await deps.invoke("search_files", {
            query: indexQuery,
            maxResults: request.maxResults,
            scopePath: request.scopePath ?? null,
          }) as SearchResponse;
          reprobeAt = 0;
          return { ...response, source: "index" };
        } catch (error) {
          if (isIndexUnavailableError(error)) {
            reprobeAt = deps.now() + REPROBE_AFTER_MS;
            break;
          }
          if (!isIndexBuildingError(error)) throw error;
          if (retries >= BUILDING_MAX_RETRIES) {
            reprobeAt = deps.now() + REPROBE_AFTER_MS;
            break;
          }
          retries += 1;
          if (!preparing) {
            preparing = true;
            request.onPreparing?.(true);
          }
          await deps.sleep(BUILDING_RETRY_MS);
        }
      }
    } finally {
      if (preparing) request.onPreparing?.(false);
    }
    if (request.isCancelled?.()) throw new FileSearchSupersededError();
    return viaEverything(request);
  };
}
