// SPDX-License-Identifier: AGPL-3.0-or-later
// State + IPC for the content half of Search Files (`wincmd-search` engine):
// debounced live content search, index-status polling, indexed-roots
// management, and per-row extracted-text expansion. Pure display transforms
// live in src/lib/contentSearch.ts.

import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { open as openFolderPicker } from "@tauri-apps/plugin-dialog";
import { useAppState } from "../context/AppContext";
import { buildContentQueryArgs, chunksToText, contentHitToDisplayRow, indexStatusErrorMessage } from "@/lib/contentSearch";
import { mergeIndexedRoots, removeIndexedRoot } from "@/lib/searchFilesPanel";
import { effectiveIndexBudget, effectiveIndexCeiling } from "@/lib/indexBudget";
import type { ContentDisplayRow } from "@/lib/contentSearch";
import type { Chunk, ContentHit, IndexStatus } from "@/types/wincmd-search";
import type { FileSearchSettings, SettingsPatch } from "@/types/settings";
import { refreshSearchPrivacy, useSearchPrivacy } from "./useSearchPrivacy";
import { mayShowSearchPath, searchPrivacyLease } from "@/lib/searchPrivacy";
import type { ContentPrivacyStatus } from "@/lib/searchPrivacy";

export interface ContentIndexState {
  privacyStatus: ContentPrivacyStatus | null;
  contentRows: ContentDisplayRow[];
  contentLoading: boolean;
  contentError: string | null;
  /** Raw query string the current `contentRows` were fetched for — null
   *  until the first content search lands (rows are stale while ≠ query). */
  contentQuery: string | null;
  clearContent: () => void;
  indexStatus: IndexStatus | null;
  indexStatusError: string | null;
  interruptedSearchCandidate: boolean;
  currentRoots: string[];
  foldersReindexing: boolean;
  managementError: string | null;
  reindexing: boolean;
  rescanning: boolean;
  addFolders: () => Promise<void>;
  removeFolder: (root: string) => Promise<void>;
  reindex: () => Promise<void>;
  rescan: () => Promise<void>;
  maxIndexBytes: number;
  setMaxIndexBytes: (bytes: number) => Promise<void>;
  indexCeilingBytes: number | undefined;
  keepIndexLimit: () => Promise<void>;
  raiseIndexLimit: (bytes: number) => Promise<void>;
  expandedDocId: string | null;
  expandedText: string | null;
  expandedLoading: boolean;
  expandedError: string | null;
  toggleExpand: (docId: string) => Promise<void>;
}

/**
 * `query` is the panel's single search box — content search follows it live.
 * `filterTokens` is the precomputed `ext:`/`size:`/`after:` token string built
 * from the Type/Size/Modified chips (see contentQueryFilters.ts) — the caller
 * owns memoizing it so this hook stays a plain consumer of both.
 */
export function useContentIndex(query: string, filterTokens: string): ContentIndexState {
  const { appSettings, refreshSettings, patchAppSettings } = useAppState();
  const privacy = useSearchPrivacy();
  const privacyReady = privacy.status !== null;
  const [rowsRevision, setRowsRevision] = useState(-1);
  const searchRequest = useRef(0);
  const searchInFlight = useRef(false);
  const previewRequest = useRef(0);

  const [contentRows, setContentRows] = useState<ContentDisplayRow[]>([]);
  const [contentLoading, setContentLoading] = useState(false);
  const [contentError, setContentError] = useState<string | null>(null);
  const [contentQuery, setContentQuery] = useState<string | null>(null);
  const [indexStatus, setIndexStatus] = useState<IndexStatus | null>(null);
  const [indexStatusError, setIndexStatusError] = useState<string | null>(null);
  const [interruptedSearchCandidate, setInterruptedSearchCandidate] = useState(false);
  const [foldersReindexing, setFoldersReindexing] = useState(false);
  const [reindexing, setReindexing] = useState(false);
  const [rescanning, setRescanning] = useState(false);
  const [managementError, setManagementError] = useState<string | null>(null);
  const [indexRefresh, setIndexRefresh] = useState(0);
  const [searchRefresh, setSearchRefresh] = useState(0);
  const managementBusy = useRef(false);
  // Expand/collapse full doc text per content hit row (keyed by docId string).
  const [expandedDocId, setExpandedDocId] = useState<string | null>(null);
  const [expandedText, setExpandedText] = useState<string | null>(null);
  const [expandedLoading, setExpandedLoading] = useState(false);
  const [expandedError, setExpandedError] = useState<string | null>(null);

  const debounceRef = useRef<ReturnType<typeof setTimeout> | null>(null);

  // ── Indexed folders management ────────────────────────────────────────
  const [optimisticRoots, setOptimisticRoots] = useState<string[] | null>(null);
  const settingsRoots = useMemo<string[]>(
    () => appSettings?.app?.fileSearch?.roots ?? [],
    [appSettings?.app?.fileSearch?.roots]
  );
  const currentExclusions = useMemo<string[]>(
    () => appSettings?.app?.fileSearch?.exclusions ?? [],
    [appSettings?.app?.fileSearch?.exclusions]
  );
  const currentRoots = optimisticRoots ?? settingsRoots;

  useEffect(() => {
    if (!optimisticRoots) return;
    if (JSON.stringify(optimisticRoots) === JSON.stringify(settingsRoots)) {
      setOptimisticRoots(null);
    }
  }, [optimisticRoots, settingsRoots]);

  const addFolders = useCallback(async () => {
    if (managementBusy.current) return;
    managementBusy.current = true;
    setManagementError(null);
    try {
      const selected = await openFolderPicker({ directory: true, multiple: true });
      if (!selected) return;
      const added = Array.isArray(selected) ? selected : [selected];
      if (added.length === 0) return;
      const merged = mergeIndexedRoots(currentRoots, added);
      setOptimisticRoots(merged);
      setFoldersReindexing(true);
      await invoke("content_index_configure", { roots: merged, exclusions: currentExclusions });
      await refreshSearchPrivacy(true);
      await refreshSettings();
      setIndexRefresh((value) => value + 1);
    } catch {
      setOptimisticRoots(null);
      setManagementError("Could not add the folder. Check that it is mounted and accessible, then try again.");
    } finally {
      managementBusy.current = false;
      setFoldersReindexing(false);
    }
  }, [currentRoots, currentExclusions, refreshSettings]);

  const removeFolder = useCallback(async (root: string) => {
    if (managementBusy.current) return;
    managementBusy.current = true;
    setManagementError(null);
    const next = removeIndexedRoot(currentRoots, root);
    setOptimisticRoots(next);
    setFoldersReindexing(true);
    try {
      await invoke("content_index_configure", { roots: next, exclusions: currentExclusions });
      await refreshSearchPrivacy(true);
      await refreshSettings();
      setIndexRefresh((value) => value + 1);
    } catch {
      setOptimisticRoots(null);
      setManagementError("Could not remove the folder. Try again.");
    } finally {
      managementBusy.current = false;
      setFoldersReindexing(false);
    }
  }, [currentRoots, currentExclusions, refreshSettings]);

  const reindex = useCallback(async () => {
    if (managementBusy.current) return;
    managementBusy.current = true;
    setManagementError(null);
    setReindexing(true);
    try {
      await invoke("content_reindex");
      setIndexRefresh((value) => value + 1);
    } catch {
      setManagementError("Could not rebuild the index. Check that indexed folders are mounted and writable, then try again.");
    } finally {
      managementBusy.current = false;
      setReindexing(false);
    }
  }, []);

  // Incremental rescan: re-crawl the roots to pick up new/missed/changed files
  // WITHOUT wiping the index, so results stay searchable throughout. The
  // background crawl continues after the invoke resolves; the status poller
  // reflects its progress via `is_indexing`.
  const rescan = useCallback(async () => {
    if (managementBusy.current) return;
    managementBusy.current = true;
    setManagementError(null);
    setRescanning(true);
    try {
      await invoke("content_rescan");
      setIndexRefresh((value) => value + 1);
    } catch {
      setManagementError("Could not rescan the folders. Check that they are mounted and accessible, then try again.");
    } finally {
      managementBusy.current = false;
      setRescanning(false);
    }
  }, []);

  // Saves limit settings; the backend clamps again and applies them on its next status poll.
  // Raising the limit rescans so the files that were left out are picked up.
  const saveIndexLimits = useCallback(async (patch: Partial<FileSearchSettings>, resume: boolean) => {
    setManagementError(null);
    try {
      // Only the changed keys: the backend also writes exclusions and the prompt choice itself.
      // The type wants the whole object; the backend merges a partial one.
      await patchAppSettings({ app: { fileSearch: patch } } as unknown as SettingsPatch);
      if (resume) await rescan();
      else setIndexRefresh((value) => value + 1);
    } catch {
      setManagementError("Could not save the index size limit. Try again.");
    }
  }, [patchAppSettings, rescan]);

  const indexCeilingBytes = appSettings?.app?.fileSearch?.indexCeilingBytes;
  const maxIndexBytes = effectiveIndexBudget(appSettings?.app?.fileSearch?.maxIndexBytes, indexCeilingBytes);

  const setMaxIndexBytes = useCallback(
    (bytes: number) => saveIndexLimits({ maxIndexBytes: effectiveIndexBudget(bytes, indexCeilingBytes) }, bytes > maxIndexBytes),
    [saveIndexLimits, indexCeilingBytes, maxIndexBytes],
  );

  // "Keep": remember the limit the user saw, so the prompt stays quiet until the index fills again.
  const keepIndexLimit = useCallback(
    () => saveIndexLimits({ indexCapAckBytes: indexStatus?.max_index_bytes ?? maxIndexBytes }, false),
    [saveIndexLimits, indexStatus?.max_index_bytes, maxIndexBytes],
  );

  // "Raise": the click is the approval that lifts the 3 GB ceiling to the chosen step.
  const raiseIndexLimit = useCallback(
    (bytes: number) => saveIndexLimits({
      maxIndexBytes: bytes,
      indexCeilingBytes: Math.max(effectiveIndexCeiling(indexCeilingBytes), bytes),
      indexCapAckBytes: 0,
    }, true),
    [saveIndexLimits, indexCeilingBytes],
  );

  // Toggle expand/collapse of full extracted text for a content hit.
  // docId is always a string (64-bit FNV hash serialised as decimal).
  const toggleExpand = useCallback(async (docId: string) => {
    const request = ++previewRequest.current;
    const lease = searchPrivacyLease();
    const live = () => lease() && request === previewRequest.current;
    if (!lease()) return;
    if (expandedDocId === docId) {
      // Collapse
      setExpandedDocId(null);
      setExpandedText(null);
      setExpandedError(null);
      return;
    }
    setExpandedDocId(docId);
    setExpandedText(null);
    setExpandedError(null);
    setExpandedLoading(true);
    try {
      // content_get_doc returns Vec<Chunk> (NOT a string) — join the body
      // chunks into readable text for the <pre> preview.
      const chunks = await invoke<Chunk[]>("content_get_doc", { docId });
      await refreshSearchPrivacy(true);
      if (!live()) return;
      setExpandedText(chunksToText(chunks));
    } catch (e) {
      if (live()) setExpandedError(String(e));
    } finally {
      if (live()) setExpandedLoading(false);
    }
  }, [expandedDocId]);

  // Poll content index status. Cheap by design: fast (3s) only while
  // indexing is actually in progress; once idle/complete, slow down to a
  // 15s heartbeat instead of hammering the backend.
  useEffect(() => {
    let id: ReturnType<typeof setTimeout> | null = null;
    let cancelled = false;
    const poll = async () => {
      const lease = searchPrivacyLease();
      try {
        const s = await invoke<IndexStatus>("content_index_status");
        if (cancelled) return;
        if (lease()) {
          setIndexStatus(s);
          setIndexStatusError(null);
          setInterruptedSearchCandidate(false);
          // Synced edits can change matches without changing the document count.
          if (!searchInFlight.current) setSearchRefresh((value) => value + 1);
        }
        id = setTimeout(poll, s.is_indexing ? 3000 : 15000);
      } catch (error) {
        if (!cancelled) {
          setIndexStatus(null);
          setIndexStatusError(indexStatusErrorMessage(error));
          setInterruptedSearchCandidate(String(error) === "SEARCH_INTERRUPTED_CANDIDATE");
          id = setTimeout(poll, 3000);
        }
      }
    };
    poll();
    return () => {
      cancelled = true;
      if (id) clearTimeout(id);
    };
  }, [indexRefresh, privacy.revision]);

  // On mount, nudge the backend to seed default roots
  // (Desktop/Downloads/Documents on first run) and pull them into appSettings,
  // so the folder list + onboarding reflect reality instead of flashing
  // "no folders indexed" while the defaults are already being indexed.
  useEffect(() => {
    let cancelled = false;
    (async () => {
      try {
        await invoke("content_index_status"); // triggers backend ensure_initialized
        if (!cancelled) await refreshSettings();
      } catch { /* ignore — the status poller will retry */ }
    })();
    return () => { cancelled = true; };
  }, [refreshSettings]);

  // Live content search follows the shared query. Debounced (~275ms) and
  // gated at 2+ chars so it doesn't fire invoke() on every keystroke;
  // contentRows is only cleared when the query is actually emptied, not on
  // every intermediate keystroke.
  useEffect(() => {
    if (debounceRef.current) clearTimeout(debounceRef.current);
    const request = ++searchRequest.current;
    const lease = searchPrivacyLease();
    const live = () => lease() && request === searchRequest.current;
    if (!privacyReady) { setContentRows([]); setContentLoading(false); return; }
    const trimmed = query.trim();
    if (!trimmed) { setContentRows([]); setContentLoading(false); setContentError(null); setContentQuery(query); return; }
    // KT: content search still needs a TEXT term even when filter chips are
    // set — "PDFs modified this week" with an empty box stays empty here on
    // purpose. The filename group already covers browse-by-filter with no
    // text, and running content search on chips alone would mean sending the
    // backend an arbitrary match-all query.
    if (trimmed.length < 2) {
      setContentRows([]);
      setContentLoading(false);
      setContentError(null);
      setContentQuery(query);
      return;
    }
    searchInFlight.current = true;
    setContentLoading(true);
    setContentError(null);
    // Chip state rides along as extra query-string tokens (ext:/size:/after:)
    // the backend's filters.rs already parses out of `terms` — see
    // contentQueryFilters.ts for the mapping.
    const terms = [trimmed, filterTokens].filter(Boolean).join(" ");
    debounceRef.current = setTimeout(() => {
      invoke<ContentHit[]>("search_content", buildContentQueryArgs(terms) as unknown as Record<string, unknown>)
        .then(async (hits) => {
          await refreshSearchPrivacy(true);
          if (!live()) return;
          setContentRows(hits.filter((hit) => mayShowSearchPath(hit.path)).map(contentHitToDisplayRow));
          setRowsRevision(privacy.revision);
          setContentQuery(query);
        })
        // On failure drop the previous query's rows too — keeping them would
        // let Enter open a stale row while the error box says "Search failed".
        .catch((e) => { if (live()) { setContentError(String(e)); setContentRows([]); setContentQuery(query); } })
        .finally(() => {
          if (request === searchRequest.current) searchInFlight.current = false;
          if (live()) setContentLoading(false);
        });
    }, 275);
    return () => {
      searchRequest.current += 1;
      searchInFlight.current = false;
      if (debounceRef.current) clearTimeout(debounceRef.current);
    };
    // KT: filterTokens is a dependency so toggling a chip while the text is
    // unchanged re-runs the search — without it, chip changes would silently
    // never reach the backend until the text query also changed.
  }, [query, filterTokens, privacy.revision, privacyReady, searchRefresh]);

  const clearContent = useCallback(() => {
    searchRequest.current += 1;
    searchInFlight.current = false;
    previewRequest.current += 1;
    if (debounceRef.current) clearTimeout(debounceRef.current);
    setContentRows([]);
    setContentLoading(false);
    setContentError(null);
    setContentQuery("");
    setExpandedDocId(null);
    setExpandedText(null);
    setExpandedError(null);
    setExpandedLoading(false);
  }, []);

  useEffect(() => {
    previewRequest.current += 1;
    setExpandedDocId(null);
    setExpandedText(null);
    setExpandedError(null);
    setExpandedLoading(false);
    setContentRows([]);
    setContentError(null);
    setIndexStatus(null);
  }, [privacy.revision]);

  useEffect(() => () => { previewRequest.current += 1; }, []);

  return {
    privacyStatus: privacy.status,
    contentRows: rowsRevision === privacy.revision ? contentRows.filter((row) => mayShowSearchPath(row.path)) : [],
    contentLoading,
    contentError,
    contentQuery,
    clearContent,
    indexStatus,
    indexStatusError,
    interruptedSearchCandidate,
    currentRoots,
    foldersReindexing,
    managementError,
    reindexing,
    rescanning,
    addFolders,
    removeFolder,
    reindex,
    rescan,
    maxIndexBytes,
    indexCeilingBytes,
    keepIndexLimit,
    raiseIndexLimit,
    setMaxIndexBytes,
    expandedDocId: rowsRevision === privacy.revision ? expandedDocId : null,
    expandedText: rowsRevision === privacy.revision ? expandedText : null,
    expandedLoading,
    expandedError,
    toggleExpand,
  };
}
