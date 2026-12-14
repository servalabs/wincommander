import { Icon } from "@/components/ui/icon";
import { Button } from "@/components/ui/button";
import { Spinner } from "@/components/ui/spinner";
import { IndexedFoldersManager, type IndexedFoldersProps } from "./IndexedFolders";
import type { IndexStatus } from "@/types/wincmd-search";
import { useState } from "react";
import IndexLimitPrompt from "./IndexLimitPrompt";
import { indexBudgetLabel, indexBudgetNotice, indexBudgetOptions, indexCoverageSummary, indexUsageSummary } from "@/lib/indexBudget";

interface IndexControlsProps extends IndexedFoldersProps {
  expanded: boolean;
  onToggle: () => void;
  indexStatus: IndexStatus | null;
  indexDisplayError: string | null;
  interruptedSearchCandidate: boolean;
  recoveringIndex: boolean;
  recoveryNotice: string | null;
  onRecoverIndex: () => void;
  foldersReindexing: boolean;
  managementError: string | null;
  maxIndexBytes?: number;
  indexCeilingBytes?: number;
  onChangeMaxIndexBytes?: (bytes: number) => void;
  onKeepIndexLimit?: () => void;
  onRaiseIndexLimit?: (bytes: number) => void;
}

export default function IndexControls({ expanded, onToggle, indexStatus, indexDisplayError, interruptedSearchCandidate, recoveringIndex, recoveryNotice, onRecoverIndex, foldersReindexing, managementError, maxIndexBytes, indexCeilingBytes, onChangeMaxIndexBytes, onKeepIndexLimit, onRaiseIndexLimit, ...folders }: IndexControlsProps) {
  const showFolders = expanded || folders.roots.length === 0;
  const [foldersChosen, setFoldersChosen] = useState(false);
  const usage = [indexUsageSummary(indexStatus), indexCoverageSummary(indexStatus)].filter(Boolean).join(" · ");
  const askAboutLimit = indexStatus?.budget_state === "paused" && !foldersChosen;
  const budgetNotice = indexBudgetNotice(indexStatus, askAboutLimit && !!onKeepIndexLimit);
  return (
    <section className="sfp-index-controls" aria-label="Content search index">
      <div className="sfp-index-toolbar">
        <span className="sfp-index-status" role="status" aria-live="polite">
          {indexStatus?.is_indexing ? (
            <><Spinner size={12} /> Indexing… {indexStatus.indexed_docs.toLocaleString()} of {(indexStatus.indexed_docs + indexStatus.pending_docs).toLocaleString()} files</>
          ) : indexStatus && indexStatus.indexed_docs > 0 ? (
            `${indexStatus.indexed_docs.toLocaleString()} files indexed`
          ) : "Choose folders to search inside files"}
          {usage && ` · ${usage}`}
          {foldersReindexing && " · updating folders…"}
          {indexDisplayError && <span className="sfp-index-status__error"> · {indexDisplayError}</span>}
        </span>
        <Button
          size="sm"
          variant="ghost"
          aria-expanded={showFolders}
          aria-controls="sfp-indexed-folders"
          title="Choose which folders are indexed for inside-file search"
          onClick={onToggle}
        >
          <Icon icon="cog" size={14} />
          Indexed folders
        </Button>
      </div>
      {interruptedSearchCandidate && (
        <Button size="sm" variant="ghost" disabled={recoveringIndex} onClick={onRecoverIndex}>
          {recoveringIndex ? "Recovering search…" : "Recover interrupted search"}
        </Button>
      )}
      {recoveryNotice && <p className="sfp-index-status__error" role="status">{recoveryNotice}</p>}
      {managementError && <p className="sfp-index-status__error" role="alert">{managementError}</p>}
      {askAboutLimit && indexStatus && onKeepIndexLimit && onRaiseIndexLimit && (
        <IndexLimitPrompt
          status={indexStatus}
          onKeep={onKeepIndexLimit}
          onRaise={onRaiseIndexLimit}
          onChooseFolders={() => {
            setFoldersChosen(true);
            if (!showFolders) onToggle();
          }}
        />
      )}
      {budgetNotice && <p className="sfp-index-status__error" role="status">{budgetNotice}</p>}
      {showFolders && (
        <div id="sfp-indexed-folders" className="sfp-index-folders">
          <IndexedFoldersManager {...folders} foldersReindexing={foldersReindexing} />
          {maxIndexBytes && onChangeMaxIndexBytes && (
            <label className="sfp-folders-empty">
              Index size limit{" "}
              <select
                value={maxIndexBytes}
                aria-label="Index size limit"
                title="Most disk space all content indexes may use. At about 80% no new files are added."
                onChange={(event) => onChangeMaxIndexBytes(Number(event.target.value))}
              >
                {indexBudgetOptions(maxIndexBytes, indexCeilingBytes).map((bytes) => (
                  <option key={bytes} value={bytes}>{indexBudgetLabel(bytes)}</option>
                ))}
              </select>
            </label>
          )}
        </div>
      )}
    </section>
  );
}
