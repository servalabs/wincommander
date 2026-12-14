// src/panels/search-files/index.tsx
//
// SearchFilesPanel — one search box drives BOTH file-name search
// (Everything-backed, everywhere) and inside-file content search
// (wincmd-search index). Results render as two groups in a single
// scroll container with one keyboard-first selection model: focus stays
// in the input; ↑/↓ select, Enter opens, Ctrl+Enter opens the folder,
// Esc clears. State + IPC live in useFileSearch / useContentIndex.

import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { Icon } from "@/components/ui/icon";
import { Spinner } from "@/components/ui/spinner";
import { Input } from "@/components/ui/input";
import { Button } from "@/components/ui/button";
import { Tooltip, TooltipContent, TooltipTrigger } from "@/components/ui/tooltip";
import { motion, AnimatePresence } from "framer-motion";
import { useFileSearch } from "@/hooks/useFileSearch";
import { useAppState } from "@/context/AppContext";
import { reportSettingsWriteFailure } from "@/lib/settingsWriteRecovery";
import { fileSearchDiagnostic } from "@/lib/fileSearchDiagnostics";
import { useContentIndex } from "@/hooks/useContentIndex";
import { useSearchHotkey } from "@/hooks/useSearchHotkey";
import { showIndexedSearchRow } from "@/lib/contentSearch";
import { getIndexDisplayError, getTabFilterSuggestion } from "@/lib/searchFilesPanel";
import { isEngineMissingError } from "@/lib/fileNameSearch";
import { buildContentFilterTokens } from "@/lib/contentQueryFilters";
import { areResultsFresh, buildSelectionEntries, currentQueryRows, normalizeResultLimit, stepSelection } from "@/lib/searchSelection";
import SearchHeader from "./SearchHeader";
import SearchEmptyState from "./SearchEmptyState";
import FilterBar from "./FilterBar";
import NameResultsSection from "./NameResultsSection";
import ContentResultsSection, { contentRowDir } from "./ContentResultsSection";
import IndexControls from "./IndexControls";
import "./index.css";

import { consumeSearchHandoff } from "@/lib/searchPrivacy";

export default function SearchFilesPanel() {
  const search = useFileSearch();
  const { resultLimit, setResultLimit } = search;
  const { appSettings, patchAppSettings } = useAppState();
  const setFileSearchQuery = search.setQuery;
  // KT: content search previously ignored the Type/Size/Modified chips
  // entirely — compose them into backend query tokens here so "Inside
  // files" results honor the same chips the filename group does.
  const filterTokens = useMemo(
    () => buildContentFilterTokens(search.searchTypes, search.sizeFilter, search.dateFilter),
    [search.searchTypes, search.sizeFilter, search.dateFilter],
  );
  const content = useContentIndex(search.query, filterTokens);
  const hotkey = useSearchHotkey();

  const [copiedPath, setCopiedPath] = useState<string | null>(null);
  // Index setup stays available independently of the query and result tab.
  const [showIndexSettings, setShowIndexSettings] = useState(false);
  const [recoveringIndex, setRecoveringIndex] = useState(false);
  const [recoveryNotice, setRecoveryNotice] = useState<string | null>(null);
  const recoverIndex = useCallback(async () => {
    setRecoveringIndex(true);
    setRecoveryNotice(null);
    try {
      await invoke("content_recover_interrupted_cache");
      setRecoveryNotice("Interrupted search data was kept. Search will retry the protected rebuild.");
    } catch {
      setRecoveryNotice("Search recovery could not finish. Existing search data was kept. Close other WinCommander windows and retry; further recovery may be needed.");
    } finally {
      setRecoveringIndex(false);
    }
  }, []);
  // Virtual selection across BOTH groups as one flat list; -1 = none.
  // Focus never leaves the input — rows are aria options, not tab stops.
  const [selected, setSelected] = useState(-1);
  const [activeResultTab, setActiveResultTab] = useState<"names" | "content">("names");
  const inputRef = useRef<HTMLInputElement>(null);
  const [scrollContainer, setScrollContainer] = useState<HTMLDivElement | null>(null);
  const tabFilter = useMemo(
    () => getTabFilterSuggestion(search.query, search.searchTypes, search.sizeFilter, search.dateFilter),
    [search.query, search.searchTypes, search.sizeFilter, search.dateFilter],
  );

  // Focus input on mount
  useEffect(() => {
    inputRef.current?.focus();
  }, []);

  const acceptHandoffQuery = useCallback((value: unknown) => {
    if (typeof value !== "string") return;
    const query = value.trim();
    if (!query) return;
    // setQuery schedules the normal file + content searches, so a handoff is
    // a real search rather than merely text prefilled into the input.
    setFileSearchQuery(query);
  }, [setFileSearchQuery]);

  // The compact Ctrl+Space launcher deliberately caps its visible rows. When
  // a query has more matches, it hands its text to this complete results view.
  useEffect(() => {
    const query = consumeSearchHandoff();
    if (query !== null) {
      acceptHandoffQuery(query);
    }

    // This also covers a second Ctrl+Space while Search Files is already the
    // active panel (there is no remount in that case), and avoids depending on
    // WebView localStorage sharing between the two native windows.
    const onHandoff = (event: Event) => {
      const detail = (event as CustomEvent<{ query?: unknown }>).detail;
      acceptHandoffQuery(detail?.query);
    };
    window.addEventListener("search-files-query-handoff", onHandoff);
    return () => window.removeEventListener("search-files-query-handoff", onHandoff);
  }, [acceptHandoffQuery]);

  // Keep private filename-only hits in their volume index's result tab;
  // Everything deliberately serves ordinary volumes only. Text matches stay
  // independent of filename results, including when their result page is full.
  const textContentRows = useMemo(
    () => content.contentRows.filter((row) => showIndexedSearchRow(row, content.privacyStatus?.privateRoots ?? [])),
    [content.contentRows, content.privacyStatus?.privateRoots],
  );
  // Results arrive asynchronously. Never leave the previous query's files on
  // screen under newly handed-off text: that makes an old search look current
  // and can let a click open the wrong file.
  const nameRowsCurrent = search.resultsQuery === search.query;
  const contentRowsCurrent = content.contentQuery === search.query;
  const nameRows = currentQueryRows(search.query, search.resultsQuery, search.results);
  const visibleContentRows = currentQueryRows(search.query, content.contentQuery, textContentRows);
  const trimmed = search.query.trim();
  const showContentSection = trimmed.length >= 2;
  const filenameSearchRequested = trimmed.length > 0
    || search.searchTypes.size > 0
    || search.sizeFilter !== "any"
    || search.dateFilter !== "any";
  const nameLoading = search.isSearching || (filenameSearchRequested && !nameRowsCurrent);
  const contentLoading = content.contentLoading || (showContentSection && !contentRowsCurrent);

  // Only the visible tab participates in arrow-key navigation. This keeps the
  // input's active descendant on a row the user can actually see.
  const entries = useMemo(
    () => activeResultTab === "names"
      ? buildSelectionEntries(nameRows.length, 0)
      : buildSelectionEntries(0, visibleContentRows.length),
    [activeResultTab, nameRows.length, visibleContentRows.length],
  );

  const savedResultLimit = appSettings?.app?.fileSearch?.resultLimit;
  const effectiveSavedResultLimit = normalizeResultLimit(savedResultLimit);
  const appliedSavedResultLimit = useRef<number | null>(null);
  const resultLimitLocked = (appSettings?.policy?.lockedPaths ?? []).some((path) => {
    const normalized = path.trim().replace(/(^|\.)result_limit$/, "$1resultLimit");
    return normalized.length > 0 && (
      "app.fileSearch.resultLimit".startsWith(normalized)
      || "fileSearch.resultLimit".startsWith(normalized)
    );
  });

  // Settings arrive after the panel mounts. Apply the saved/admin-provided
  // value then, rather than leaving this session on the old 200-row default.
  useEffect(() => {
    if (typeof savedResultLimit === "number" && (resultLimitLocked || appliedSavedResultLimit.current !== effectiveSavedResultLimit)) {
      appliedSavedResultLimit.current = effectiveSavedResultLimit;
      if (effectiveSavedResultLimit !== resultLimit) setResultLimit(effectiveSavedResultLimit);
    }
  }, [effectiveSavedResultLimit, resultLimit, resultLimitLocked, savedResultLimit, setResultLimit]);

  const changeResultLimit = useCallback((value: number) => {
    const next = normalizeResultLimit(value);
    setResultLimit(next);
    void patchAppSettings({
      app: {
        fileSearch: {
          ...(appSettings?.app?.fileSearch ?? { roots: [], exclusions: [], initialized: false }),
          resultLimit: next,
        },
      },
    }).catch(reportSettingsWriteFailure);
  }, [appSettings?.app?.fileSearch, patchAppSettings, setResultLimit]);

  // New query text = new list; drop the old selection.
  useEffect(() => { setSelected(-1); }, [search.query]);
  useEffect(() => { setSelected(-1); }, [activeResultTab]);
  // Clamp a stale selection when the list shrinks under it.
  useEffect(() => {
    setSelected((s) => (s >= entries.length ? (entries.length > 0 ? entries.length - 1 : -1) : s));
  }, [entries.length]);
  // Keep the selected row in view while arrowing.
  useEffect(() => {
    if (selected < 0) return;
    document.getElementById(`sfp-opt-${selected}`)?.scrollIntoView({ block: "nearest" });
  }, [selected]);

  const openFile = useCallback(async (path: string) => {
    try {
      await invoke("open_path", { path });
    } catch {
      // fallback: shell open via run_backend_script pattern
    }
  }, []);

  const openFolder = useCallback(async (dir: string) => {
    try {
      await invoke("open_path", { path: dir });
    } catch { }
  }, []);

  const copyPath = useCallback(async (path: string) => {
    try {
      await navigator.clipboard.writeText(path);
      setCopiedPath(path);
      setTimeout(() => setCopiedPath(null), 1500);
    } catch { }
  }, []);

  const openEntry = useCallback((flatIndex: number, folder: boolean) => {
    const entry = entries[flatIndex];
    if (!entry) return;
    if (entry.kind === "name") {
      const r = nameRows[entry.index];
      if (!r) return;
      if (folder) openFolder(r.directory);
      else openFile(r.full_path);
    } else {
      const row = visibleContentRows[entry.index];
      if (!row) return;
      if (folder) openFolder(contentRowDir(row.path));
      else openFile(row.path);
    }
  }, [entries, nameRows, visibleContentRows, openFile, openFolder]);

  const clearAll = useCallback(() => {
    search.clear();
    content.clearContent();
    setSelected(-1);
  }, [search, content]);

  const acceptTabFilter = useCallback(() => {
    if (!tabFilter) return;
    // Apply the filter before updating the text: setQuery clears the pending
    // filter-triggered debounce and schedules exactly one search without the
    // keyword, so `folder` becomes the Folders filter instead of a name term.
    switch (tabFilter.kind) {
      case "files": case "folders": case "documents": case "images": case "videos":
      case "audio": case "archives": case "apps": case "code":
        search.toggleSearchType(tabFilter.kind);
        break;
      case "big": search.setSizeFilter("large"); break;
      case "small": search.setSizeFilter("tiny"); break;
      case "today": search.setDateFilter("today"); break;
      case "thisWeek": search.setDateFilter("week"); break;
      case "last30Days": search.setDateFilter("month"); break;
      default: return;
    }
    search.setQuery(tabFilter.nextQuery);
    inputRef.current?.focus();
  }, [search, tabFilter]);

  const handleInputKeyDown = useCallback((e: React.KeyboardEvent) => {
    if (e.key === "Tab" && !e.shiftKey && !e.ctrlKey && !e.altKey && tabFilter) {
      e.preventDefault();
      acceptTabFilter();
    } else if (e.key === "ArrowDown" || e.key === "ArrowUp") {
      if (entries.length === 0) return;
      e.preventDefault();
      setSelected((s) => stepSelection(s, e.key === "ArrowDown" ? 1 : -1, entries.length));
    } else if (e.key === "Enter") {
      // Enter acts on an EXPLICIT selection immediately (the user picked a
      // visible row). With no selection it opens the first row — but only
      // when the rendered rows belong to the current query text; during the
      // debounce window the rows are still the previous query's, so Enter
      // re-searches instead (old-panel guarantee: Enter never acts on stale
      // results).
      const fresh = areResultsFresh(search.query, search.resultsQuery, content.contentQuery);
      if (selected >= 0) openEntry(selected, e.ctrlKey);
      else if (fresh && entries.length > 0) openEntry(0, e.ctrlKey);
      else search.rerunNow();
    } else if (e.key === "Escape") {
      clearAll();
    }
  }, [entries.length, selected, openEntry, search, content.contentQuery, clearAll, tabFilter, acceptTabFilter]);

  // A missing/stopped filename indexer must not scream over healthy content
  // results — it degrades to an inline notice under the File-names group.
  const currentFileError = nameRowsCurrent ? search.error : null;
  const currentContentError = contentRowsCurrent ? content.contentError : null;
  const engineMissing = isEngineMissingError(currentFileError);
  const activeError = (engineMissing ? null : currentFileError) ?? currentContentError;
  const indexDisplayError = content.indexStatusError ?? getIndexDisplayError(content.indexStatus?.last_error);

  const showNameSection = search.hasSearched || nameLoading;
  const showEmptyState = !showNameSection && !trimmed && content.currentRoots.length > 0 && !showIndexSettings;
  const anySearching = nameLoading || contentLoading;
  const showFooter = ((search.hasSearched && nameRowsCurrent) || visibleContentRows.length > 0) && !activeError;
  const canShowNameTab = showNameSection;
  const canShowContentTab = showContentSection;

  // If a tab becomes unavailable (for example before the first name search),
  // move to the tab that still has a meaningful surface.
  useEffect(() => {
    if (activeResultTab === "names" && !canShowNameTab && canShowContentTab) setActiveResultTab("content");
    if (activeResultTab === "content" && !canShowContentTab && canShowNameTab) setActiveResultTab("names");
  }, [activeResultTab, canShowContentTab, canShowNameTab]);

  const switchResultTab = useCallback((tab: "names" | "content") => {
    if ((tab === "names" && canShowNameTab) || (tab === "content" && canShowContentTab)) {
      setSelected(-1);
      setActiveResultTab(tab);
    }
  }, [canShowContentTab, canShowNameTab]);

  return (
    <div className="search-files-panel">
      <SearchHeader hotkey={hotkey} />
      {!content.privacyStatus && (
        <p className="sfp-indexing-note" role="status">Checking volume privacy. Search results are hidden until this check completes.</p>
      )}

      {/* Hero search input — one query drives BOTH result groups */}
      <div className="search-files-input-wrap">
        <div className="search-files-input-group">
          <Icon icon="search" size={16} className="search-files-input-icon" />
          <Input
            ref={inputRef}
            role="combobox"
            aria-expanded={entries.length > 0}
            aria-controls="sfp-results-listbox"
            aria-autocomplete="list"
            aria-activedescendant={selected >= 0 ? `sfp-opt-${selected}` : undefined}
            placeholder="Search file names and inside files…"
            value={search.query}
            onChange={(e) => search.setQuery(e.target.value)}
            onKeyDown={handleInputKeyDown}
            className="search-files-input"
          />
          <div className="search-files-input-right">
            {anySearching ? (
              <Spinner size={16} />
            ) : search.query ? (
              <Button
                variant="ghost"
                size="icon"
                className="search-files-input-clear"
                aria-label="Clear search"
                onClick={clearAll}
              >
                <Icon icon="cross" size={14} />
              </Button>
            ) : null}
          </div>
        </div>
        <label className="sfp-result-limit-control">
          <span>File-name results</span>
          <Input
            type="number"
            min={50}
            max={2000}
            step={50}
            value={search.resultLimit}
            disabled={resultLimitLocked}
            aria-label="Maximum file-name results"
            title={resultLimitLocked ? "Set by your administrator." : "Choose 50 to 2,000 file-name results."}
            onChange={(event) => {
              const value = Number(event.target.value);
              if (Number.isFinite(value)) changeResultLimit(value);
            }}
          />
          <span className="sfp-result-limit-suffix">maximum</span>
          {resultLimitLocked && <Icon icon="lock" size={12} title="Set by your administrator." />}
        </label>
        <div className="search-files-input-hint">
          <span>Matches file names everywhere, and text inside your indexed folders.</span>
          <Tooltip>
            <TooltipTrigger asChild>
              <button type="button" className="sfp-syntax-chip">Search tricks</button>
            </TooltipTrigger>
            <TooltipContent side="bottom" className="sfp-syntax-tip">
              <div><code>*.pdf</code> — only that file type</div>
              <div><code>report 2024</code> — names containing both</div>
              <div><code>size:&gt;100mb</code> — big files</div>
              <div><code>dm:today</code> — modified today</div>
              <div><code>regex:pattern</code> — full regex</div>
            </TooltipContent>
          </Tooltip>
        </div>
        {currentFileError && <p className="sfp-indexing-note" aria-live="polite">{fileSearchDiagnostic("filename_unavailable").message}</p>}
        {tabFilter && (
          <button type="button" className="sfp-tab-filter" onClick={acceptTabFilter}>
            <Icon icon="filter" size={13} />
            <span>Press <kbd>Tab</kbd> to filter by <strong>{tabFilter.label}</strong></span>
          </button>
        )}
        <FilterBar
          searchTypes={search.searchTypes}
          sizeFilter={search.sizeFilter}
          dateFilter={search.dateFilter}
          onToggleType={search.toggleSearchType}
          onClearTypes={search.clearSearchTypes}
          onSizeChange={search.setSizeFilter}
          onDateChange={search.setDateFilter}
        />
      </div>

      <IndexControls
        expanded={showIndexSettings}
        onToggle={() => setShowIndexSettings((value) => !value)}
        indexStatus={content.indexStatus}
        indexDisplayError={indexDisplayError}
        interruptedSearchCandidate={content.interruptedSearchCandidate}
        recoveringIndex={recoveringIndex}
        recoveryNotice={recoveryNotice}
        onRecoverIndex={recoverIndex}
        foldersReindexing={content.foldersReindexing}
        managementError={content.managementError}
        privacyStatus={content.privacyStatus}
        roots={content.currentRoots}
        reindexing={content.reindexing}
        rescanning={content.rescanning}
        onReindex={content.reindex}
        onRescan={content.rescan}
        maxIndexBytes={content.maxIndexBytes}
        indexCeilingBytes={content.indexCeilingBytes}
        onChangeMaxIndexBytes={(bytes) => void content.setMaxIndexBytes(bytes)}
        onKeepIndexLimit={() => void content.keepIndexLimit()}
        onRaiseIndexLimit={(bytes) => void content.raiseIndexLimit(bytes)}
        onAddFolders={content.addFolders}
        onRemoveFolder={content.removeFolder}
      />

      {/* Error (either engine) */}
      <AnimatePresence>
        {activeError && (
          <motion.div
            className="search-error-box"
            initial={{ opacity: 0, y: -8 }}
            animate={{ opacity: 1, y: 0 }}
            exit={{ opacity: 0 }}
          >
            <Icon icon="warning-sign" intent="danger" />
            <div>
              <strong>Search failed</strong>
              <p>{activeError}</p>
            </div>
          </motion.div>
        )}
      </AnimatePresence>

      {/* Initial empty state — nothing typed, nothing searched */}
      {showEmptyState && <SearchEmptyState indexStatus={content.indexStatus} />}

      {/* The two independent result sets share a tab strip instead of making
          text hits wait below a long filename list. */}
      {!showEmptyState && (showNameSection || showContentSection) && (
        <div className="sfp-results-card">
          <div className="sfp-result-tabs" role="tablist" aria-label="Search result type">
            <button
              type="button"
              role="tab"
              id="sfp-tab-names"
              aria-selected={activeResultTab === "names"}
              aria-controls="sfp-tabpanel-names"
              tabIndex={activeResultTab === "names" ? 0 : -1}
              disabled={!canShowNameTab}
              className="sfp-result-tab"
              onClick={() => switchResultTab("names")}
              onKeyDown={(event) => {
                if (event.key === "ArrowRight" && canShowContentTab) {
                  event.preventDefault();
                  switchResultTab("content");
                  document.getElementById("sfp-tab-content")?.focus();
                }
              }}
            >
              File names
              {!nameLoading && nameRows.length > 0 && <span>{nameRows.length.toLocaleString()}</span>}
            </button>
            <button
              type="button"
              role="tab"
              id="sfp-tab-content"
              aria-selected={activeResultTab === "content"}
              aria-controls="sfp-tabpanel-content"
              tabIndex={activeResultTab === "content" ? 0 : -1}
              disabled={!canShowContentTab}
              className="sfp-result-tab"
              onClick={() => switchResultTab("content")}
              onKeyDown={(event) => {
                if (event.key === "ArrowLeft" && canShowNameTab) {
                  event.preventDefault();
                  switchResultTab("names");
                  document.getElementById("sfp-tab-names")?.focus();
                }
              }}
            >
              Indexed files
              {!contentLoading && visibleContentRows.length > 0 && <span>{visibleContentRows.length.toLocaleString()}</span>}
            </button>
          </div>
          <div
            ref={setScrollContainer}
            className="sfp-results-scroll"
            role="tabpanel"
            id={activeResultTab === "names" ? "sfp-tabpanel-names" : "sfp-tabpanel-content"}
            aria-labelledby={activeResultTab === "names" ? "sfp-tab-names" : "sfp-tab-content"}
          >
            <div role="listbox" aria-label={`${activeResultTab === "names" ? "File-name" : "Indexed files"} search results`}>
              {activeResultTab === "names" && showNameSection && (
                <div>
                {search.isPreparing && (
                  <p className="sfp-indexing-note" role="status">Preparing search…</p>
                )}
                {nameRowsCurrent && search.resultsIncomplete && !nameLoading && !currentFileError && (
                  <p className="sfp-indexing-note" role="status">
                    Filename search is incomplete. Choose a specific folder or narrow your search, then try again.
                  </p>
                )}
                <NameResultsSection
                results={nameRows}
                query={search.query}
                isSearching={nameLoading}
                showNoMatches={search.hasSearched && nameRowsCurrent && !currentFileError && !search.resultsIncomplete && !nameLoading && nameRows.length === 0}
                engineMissing={engineMissing}
                selectedIndex={selected}
                onSelect={setSelected}
                onOpenFile={openFile}
                onOpenFolder={openFolder}
                onCopyPath={copyPath}
                copiedPath={copiedPath}
                scrollContainer={scrollContainer}
                loadNativeIcons={!nameLoading && nameRowsCurrent}
                headerless
                />
                </div>
              )}
              {activeResultTab === "content" && showContentSection && (
                <div>
                <ContentResultsSection
                rows={visibleContentRows}
                query={search.query}
                contentLoading={contentLoading}
                showNoMatches={contentRowsCurrent && !contentLoading && visibleContentRows.length === 0 && trimmed.length >= 2 && !currentContentError && content.currentRoots.length > 0}
                expandedDocId={content.expandedDocId}
                expandedText={content.expandedText}
                expandedLoading={content.expandedLoading}
                expandedError={content.expandedError}
                onToggleExpand={content.toggleExpand}
                flatOffset={0}
                selectedIndex={selected}
                onSelect={setSelected}
                onOpenFile={openFile}
                onOpenFolder={openFolder}
                onCopyPath={copyPath}
                copiedPath={copiedPath}
                loadNativeIcons={!contentLoading && contentRowsCurrent}
                headerless
                />
                </div>
              )}
            </div>
          </div>
        </div>
      )}

      {/* Footer — plain-language counts + Show more + the keyboard legend */}
      {showFooter && (
        <div className="sfp-footer">
          <div className="sfp-footer-counts">
            {search.hasSearched && nameRowsCurrent && !currentFileError && (
              <span className="result-count">
                {`Showing ${nameRows.length.toLocaleString()} name match${nameRows.length !== 1 ? "es" : ""}${search.resultsIncomplete ? " · search incomplete" : ""}`}
                {!contentLoading && visibleContentRows.length > 0 &&
                  ` · ${visibleContentRows.length.toLocaleString()} indexed matches`}
              </span>
            )}
            {nameRowsCurrent && search.canShowMore && (
              <Button size="sm" variant="ghost" onClick={search.showMore} disabled={nameLoading || resultLimitLocked}>
                Show more
              </Button>
            )}
          </div>
          {entries.length > 0 && (
            <div className="sfp-key-legend" aria-hidden="true">
              <span><kbd>↑</kbd><kbd>↓</kbd> select</span>
              <span><kbd>Enter</kbd> open</span>
              <span><kbd>Ctrl</kbd>+<kbd>Enter</kbd> open folder</span>
              <span><kbd>Esc</kbd> clear</span>
            </div>
          )}
        </div>
      )}
    </div>
  );
}
