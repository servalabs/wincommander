import { Button } from "@/components/ui/button";
import type { IndexStatus } from "@/types/wincmd-search";
import { formatIndexBytes, indexBudgetLabel, indexLimitPromptText, indexRaiseSteps } from "@/lib/indexBudget";

interface IndexLimitPromptProps {
  status: IndexStatus;
  onKeep: () => void;
  onRaise: (bytes: number) => void;
  onChooseFolders: () => void;
}

/** Asked when the content index fills up. Raising the limit always needs an explicit click. */
export default function IndexLimitPrompt({ status, onKeep, onRaise, onChooseFolders }: IndexLimitPromptProps) {
  return (
    <section className="sfp-index-prompt" aria-label="Search index limit reached">
      <p className="sfp-index-prompt__text">{indexLimitPromptText(status)}</p>
      <div className="sfp-index-prompt__actions">
        <Button size="sm" variant="default" onClick={onKeep}>
          Keep {formatIndexBytes(status.max_index_bytes)}
        </Button>
        {indexRaiseSteps(status.max_index_bytes).map((bytes) => (
          <Button key={bytes} size="sm" variant="outline" onClick={() => onRaise(bytes)}>
            Raise limit to {indexBudgetLabel(bytes)}
          </Button>
        ))}
        <Button size="sm" variant="ghost" onClick={onChooseFolders}>
          Choose folders
        </Button>
      </div>
    </section>
  );
}
