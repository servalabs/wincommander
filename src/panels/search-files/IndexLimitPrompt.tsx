import { Button } from "@/components/ui/button";
import type { IndexStatus } from "@/types/wincmd-search";
import { diskAllowsLimit, formatIndexBytes, indexLimitPromptText, indexRaiseLabel, indexRaiseTarget } from "@/lib/indexBudget";

interface IndexLimitPromptProps {
  status: IndexStatus;
  onKeep: () => void;
  onRaise: (bytes: number) => void;
  onChooseFolders: () => void;
}

/** Asked every time the content index reaches its cap. A raise is relative to the cap and needs an explicit click. */
export default function IndexLimitPrompt({ status, onKeep, onRaise, onChooseFolders }: IndexLimitPromptProps) {
  const target = indexRaiseTarget(status.max_index_bytes);
  const diskLow = status.budget_state === "low_disk";
  const raiseBlocked = !diskAllowsLimit(status, target);
  return (
    <section className="sfp-index-prompt" aria-label="Search index limit reached">
      <p className="sfp-index-prompt__text">{indexLimitPromptText(status)}</p>
      {!diskLow && raiseBlocked && (
        <p className="sfp-index-prompt__text" role="status">
          Not enough free disk space to raise the limit to {formatIndexBytes(target)}. Free up disk space first.
        </p>
      )}
      <div className="sfp-index-prompt__actions">
        {!diskLow && (
          <Button size="sm" variant="default" onClick={onKeep}>
            Keep {formatIndexBytes(status.max_index_bytes)}
          </Button>
        )}
        <Button size="sm" variant="outline" disabled={diskLow || raiseBlocked} onClick={() => onRaise(target)}>
          {indexRaiseLabel(status.max_index_bytes)}
        </Button>
        <Button size="sm" variant="ghost" onClick={onChooseFolders}>
          Choose folders
        </Button>
      </div>
    </section>
  );
}
