// SPDX-License-Identifier: AGPL-3.0-or-later
// State + IPC for the filename half of Search Files (Everything-backed
// `search_everything`). Debounced live search, multi-select type filters,
// and the Show-more result-limit ladder. Pure query/filter logic lives in
// src/lib/fileNameSearch.ts.

import { useCallback, useEffect, useRef, useState } from "react";
import { buildIndexQuery } from "@/lib/fileIndexSearch";
import { searchFileNames } from "./useFileSearchEngine";
import { buildSearchQuery, fileSearchPageStatus, formatFileSearchError, orderFileNameRows } from "@/lib/fileNameSearch";
import type { DateFilter, SearchResult, SearchType, SizeFilter } from "@/lib/fileNameSearch";
import { DEFAULT_RESULT_LIMIT, nextResultLimit, normalizeResultLimit } from "@/lib/searchSelection";
import { refreshSearchPrivacy, useSearchPrivacy } from "./useSearchPrivacy";
import { mayShowSearchPath, searchPrivacyLease } from "@/lib/searchPrivacy";

/** The built-in index answers in milliseconds, so typing needs little settling time. */
export const FILE_SEARCH_DEBOUNCE_MS = 80;

export function cancelPendingFileSearch(
  timer: { current: ReturnType<typeof setTimeout> | null },
  request: { current: number },
): void {
  request.current += 1;
  if (timer.current !== null) clearTimeout(timer.current);
  timer.current = null;
}

export interface FileSearchState {
  query: string;
  results: SearchResult[];
  isSearching: boolean;
  /** The name index is still being prepared; the search retries on its own. */
  isPreparing: boolean;
  error: string | null;
  hasSearched: boolean;
  totalCount: number;
  resultLimit: number;
  canShowMore: boolean;
  resultsIncomplete: boolean;
  /** Raw query string the current `results` were fetched for — null until
   *  the first search lands. Rows are STALE while this ≠ `query` (debounce
   *  window); Enter must re-search then, not open a stale row. */
  resultsQuery: string | null;
  searchTypes: Set<SearchType>;
  sizeFilter: SizeFilter;
  dateFilter: DateFilter;
  setQuery: (value: string) => void;
  rerunNow: () => void;
  clear: () => void;
  setResultLimit: (limit: number) => void;
  showMore: () => void;
  toggleSearchType: (t: SearchType) => void;
  clearSearchTypes: () => void;
  setSizeFilter: (s: SizeFilter) => void;
  setDateFilter: (d: DateFilter) => void;
}

export function useFileSearch(): FileSearchState {
  const privacy = useSearchPrivacy();
  const previousPrivateRoots = useRef(false);
  const repeatCurrentSearch = useRef<() => void>(() => {});
  const [rowsRevision, setRowsRevision] = useState(-1);
  const [query, setQueryState] = useState("");
  const [results, setResults] = useState<SearchResult[]>([]);
  const [isSearching, setIsSearching] = useState(false);
  const [isPreparing, setIsPreparing] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [hasSearched, setHasSearched] = useState(false);
  const [totalCount, setTotalCount] = useState(0);
  const [resultLimit, setResultLimit] = useState<number>(DEFAULT_RESULT_LIMIT);
  const [pageStatus, setPageStatus] = useState(() => fileSearchPageStatus(null, DEFAULT_RESULT_LIMIT));
  // Multi-select set. Empty = "All". See SearchType for membership semantics.
  const [searchTypes, setSearchTypes] = useState<Set<SearchType>>(() => new Set());
  const [sizeFilter, setSizeFilterState] = useState<SizeFilter>("any");
  const [dateFilter, setDateFilterState] = useState<DateFilter>("any");
  const [resultsQuery, setResultsQuery] = useState<string | null>(null);
  // A privacy-status update can land between setQuery() and React's next
  // render. Keep the newest text outside that render cycle so recovery does
  // not replay the previous (often empty) query and cancel the new debounce.
  const queryRef = useRef("");

  const debounceRef = useRef<ReturnType<typeof setTimeout> | null>(null);
  // Tauri invokes cannot be cancelled once sent.  A broad earlier query can
  // therefore time out after a later, narrower query already succeeded; only
  // the newest run is allowed to update the panel state.
  const runIdRef = useRef(0);
  useEffect(() => () => {
    if (debounceRef.current) clearTimeout(debounceRef.current);
  }, []);

  const performSearch = useCallback(async (
    q: string,
    limit: number,
    types = searchTypes,
    size = sizeFilter,
    date = dateFilter,
  ) => {
    const runId = ++runIdRef.current;
    const lease = searchPrivacyLease();
    const isCurrent = () => runIdRef.current === runId && lease();
    await refreshSearchPrivacy(true);
    if (!isCurrent()) return;
    setIsPreparing(false);
    const hasActiveFilters = types.size > 0 || size !== "any" || date !== "any";
    const effectiveQuery = q.trim();
    if (!effectiveQuery && !hasActiveFilters) {
      if (!isCurrent()) return;
      setResults([]);
      setPageStatus(fileSearchPageStatus(null, limit));
      setTotalCount(0);
      setHasSearched(false);
      setError(null);
      setResultsQuery(q);
      return;
    }
    if (isCurrent()) {
      setIsSearching(true);
      setError(null);
    }
    try {
      // KT: filters now go to the backend even when a text query is present.
      // The old code sent the bare query, over-fetched 5x, and filtered
      // client-side because "Everything's operators and a free-text query
      // don't compose reliably" — they compose fine; the real cause was
      // `search_everything` passing the whole query as ONE argv entry, which
      // es.exe reads as a quoted phrase, so every multi-token query returned
      // zero rows (see backend.rs::tokenize_es_query). Filtering after a
      // limit meant "folders named assets" could report NO results while
      // thousands existed, because the first 50 rows happened to be files.
      // Client-side re-filtering is deliberately NOT reapplied here: it
      // disagrees with the engine (its "last 7 days from local midnight" vs
      // Everything's `dm:thisweek` = since the start of this week) and would
      // discard rows the backend correctly returned.
      const resp = await searchFileNames({
        // The index takes the user's text unchanged; only Everything needs wildcard wrapping.
        indexQuery: buildIndexQuery(effectiveQuery, buildSearchQuery("", types, size, date).split(" ").filter(Boolean)),
        maxResults: limit,
        everythingArgs: {
          query: buildSearchQuery(effectiveQuery, types, size, date),
          maxResults: limit,
        },
        isCancelled: () => !isCurrent(),
        onPreparing: (preparing) => { if (isCurrent()) setIsPreparing(preparing); },
      });
      await refreshSearchPrivacy(true);
      const sorted = orderFileNameRows(resp.results.filter((row) => mayShowSearchPath(row.full_path)), resp.source);
      if (isCurrent()) {
        setResults(sorted);
        setRowsRevision(privacy.revision);
        setTotalCount(resp.total);
        setPageStatus(fileSearchPageStatus(resp, limit));
        setHasSearched(true);
        setResultsQuery(q);
      }
    } catch (err) {
      if (isCurrent()) {
        // A failed engine request cannot establish that the file is absent.
        // Keep the error visible so the panel never presents it as no matches.
        setError(formatFileSearchError(err));
        setResults([]);
        setTotalCount(0);
        setPageStatus(fileSearchPageStatus(null, limit));
        setHasSearched(true);
        setResultsQuery(q);
      }
    } finally {
      if (isCurrent()) {
        setIsSearching(false);
        setIsPreparing(false);
      }
    }
  }, [dateFilter, searchTypes, sizeFilter, privacy.revision]);

  repeatCurrentSearch.current = () => {
    const currentQuery = queryRef.current;
    if (currentQuery.trim() || searchTypes.size > 0 || sizeFilter !== "any" || dateFilter !== "any") {
      void performSearch(currentQuery, resultLimit);
    }
  };

  const setQuery = useCallback((value: string) => {
    // Invalidate in-flight work immediately, not after the debounce delay.
    runIdRef.current += 1;
    queryRef.current = value;
    setQueryState(value);
    if (debounceRef.current) clearTimeout(debounceRef.current);
    debounceRef.current = setTimeout(() => performSearch(value, resultLimit), FILE_SEARCH_DEBOUNCE_MS);
  }, [performSearch, resultLimit]);

  const rerunNow = useCallback(() => {
    if (debounceRef.current) clearTimeout(debounceRef.current);
    performSearch(query, resultLimit);
  }, [performSearch, query, resultLimit]);

  const clear = useCallback(() => {
    cancelPendingFileSearch(debounceRef, runIdRef);
    queryRef.current = "";
    setQueryState("");
    setResults([]);
    setTotalCount(0);
    setPageStatus(fileSearchPageStatus(null, DEFAULT_RESULT_LIMIT));
    setIsSearching(false);
    setIsPreparing(false);
    setHasSearched(false);
    setError(null);
    setResultsQuery("");
  }, []);

  useEffect(() => {
    cancelPendingFileSearch(debounceRef, runIdRef);
    setResults([]);
    setTotalCount(0);
    setPageStatus(fileSearchPageStatus(null, DEFAULT_RESULT_LIMIT));
    setIsSearching(false);
    setError(null);
    setResultsQuery(null);
    // Clear potentially sensitive query text when a private mount changes.
    // An initial successful policy check can instead finish a query typed
    // during startup, without requiring the user to type it again.
    if (previousPrivateRoots.current) {
      queryRef.current = "";
      setQueryState("");
    }
    else repeatCurrentSearch.current();
    previousPrivateRoots.current = (privacy.status?.privateRoots.length ?? 0) > 0;
  }, [privacy.revision, privacy.status?.privateRoots.length]);

  const showMore = useCallback(() => {
    const next = nextResultLimit(resultLimit);
    if (!next) return;
    setResultLimit(next);
    if (debounceRef.current) clearTimeout(debounceRef.current);
    performSearch(query, next);
  }, [performSearch, query, resultLimit]);

  const updateResultLimit = useCallback((value: number) => {
    const next = normalizeResultLimit(value);
    setResultLimit(next);
    if (debounceRef.current) clearTimeout(debounceRef.current);
    if (query.trim() || searchTypes.size > 0 || sizeFilter !== "any" || dateFilter !== "any") {
      performSearch(query, next);
    }
  }, [dateFilter, performSearch, query, searchTypes, sizeFilter]);

  const updateFilters = useCallback((next: Partial<{ types: Set<SearchType>; size: SizeFilter; date: DateFilter }>) => {
    const types = next.types ?? searchTypes;
    const size = next.size ?? sizeFilter;
    const date = next.date ?? dateFilter;
    runIdRef.current += 1;
    if (next.types) setSearchTypes(next.types);
    if (next.size) setSizeFilterState(next.size);
    if (next.date) setDateFilterState(next.date);
    if (debounceRef.current) clearTimeout(debounceRef.current);
    if (query.trim() || types.size > 0 || size !== "any" || date !== "any") {
      debounceRef.current = setTimeout(() => performSearch(query, resultLimit, types, size, date), 120);
    } else {
      setResults([]);
      setTotalCount(0);
      setPageStatus(fileSearchPageStatus(null, resultLimit));
      setHasSearched(false);
      setError(null);
    }
  }, [dateFilter, searchTypes, performSearch, query, resultLimit, sizeFilter]);

  /** Toggle a single SearchType in/out of the multi-select set. Files and
   *  Folders are mutually exclusive (file vs folder scope); the extension
   *  categories combine freely. */
  const toggleSearchType = useCallback((t: SearchType) => {
    const next = new Set(searchTypes);
    if (next.has(t)) {
      next.delete(t);
    } else {
      if (t === "files") next.delete("folders");
      if (t === "folders") next.delete("files");
      next.add(t);
    }
    updateFilters({ types: next });
  }, [searchTypes, updateFilters]);

  const clearSearchTypes = useCallback(() => updateFilters({ types: new Set() }), [updateFilters]);
  const setSizeFilter = useCallback((s: SizeFilter) => updateFilters({ size: s }), [updateFilters]);
  const setDateFilter = useCallback((d: DateFilter) => updateFilters({ date: d }), [updateFilters]);

  return {
    query,
    results: rowsRevision === privacy.revision ? results.filter((row) => mayShowSearchPath(row.full_path)) : [],
    isSearching,
    isPreparing,
    error,
    hasSearched,
    totalCount,
    resultLimit,
    canShowMore: rowsRevision === privacy.revision && nextResultLimit(resultLimit) !== null && pageStatus.hasMore,
    resultsIncomplete: rowsRevision === privacy.revision && pageStatus.resultsIncomplete,
    resultsQuery,
    searchTypes,
    sizeFilter,
    dateFilter,
    setQuery,
    rerunNow,
    clear,
    setResultLimit: updateResultLimit,
    showMore,
    toggleSearchType,
    clearSearchTypes,
    setSizeFilter,
    setDateFilter,
  };
}
