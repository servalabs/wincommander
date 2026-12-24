import { useState } from "react";
import { Button } from "@/components/ui/button";
import type { IndexStatus } from "@/types/wincmd-search";
import { diskAllowsLimit, indexBudgetLabel, indexBudgetOptions, MIN_INDEX_BUDGET_BYTES, parseCustomIndexLimit } from "@/lib/indexBudget";

interface IndexLimitFieldProps {
  maxIndexBytes: number;
  status: IndexStatus | null;
  onChange: (bytes: number) => void;
}

/** Size limit for the content index: preset sizes plus any custom size of at least 512 MB. */
export default function IndexLimitField({ maxIndexBytes, status, onChange }: IndexLimitFieldProps) {
  const [custom, setCustom] = useState("");
  const [problem, setProblem] = useState<string | null>(null);

  // Growing the limit needs free disk space beyond the reserve; shrinking never does.
  const apply = (bytes: number) => {
    if (bytes > maxIndexBytes && !diskAllowsLimit(status, bytes)) {
      setProblem("Not enough free disk space for that limit. Free up disk space or pick a smaller size.");
      return;
    }
    setProblem(null);
    onChange(bytes);
  };

  const applyCustom = () => {
    const bytes = parseCustomIndexLimit(custom);
    if (bytes === null) {
      setProblem(`Enter a size in GB of at least ${indexBudgetLabel(MIN_INDEX_BUDGET_BYTES)}.`);
      return;
    }
    apply(bytes);
    setCustom("");
  };

  return (
    <div className="sfp-folders-empty">
      <label>
        Index size limit{" "}
        <select
          value={maxIndexBytes}
          aria-label="Index size limit"
          title="Most disk space all content indexes may use. New files stop at the limit and you are asked before it grows."
          onChange={(event) => apply(Number(event.target.value))}
        >
          {indexBudgetOptions(maxIndexBytes).map((bytes) => (
            <option key={bytes} value={bytes}>{indexBudgetLabel(bytes)}</option>
          ))}
        </select>
      </label>{" "}
      <label>
        or custom (GB){" "}
        <input
          type="text"
          inputMode="decimal"
          size={5}
          value={custom}
          aria-label="Custom index size limit in GB"
          onChange={(event) => setCustom(event.target.value)}
          onKeyDown={(event) => event.key === "Enter" && applyCustom()}
        />
      </label>{" "}
      <Button size="sm" variant="outline" disabled={!custom.trim()} onClick={applyCustom}>Set</Button>
      {problem && <p className="sfp-index-status__error" role="alert">{problem}</p>}
    </div>
  );
}
