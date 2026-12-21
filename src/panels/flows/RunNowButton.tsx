// RunNowButton — manually runs one flow through the engine. The outcome (started,
// refused, finished) is reported in the flow's activity line, not here.

import { useState } from "react";
import { useAppConfirm } from "@/components/shared/AppConfirmDialog";
import { Icon } from "@/components/ui/icon";
import type { Rule } from "./rules";
import { runRuleNow } from "./runNow";

export default function RunNowButton({
  rule,
  onRun,
}: {
  rule: Rule;
  onRun: (ruleId: string) => Promise<unknown>;
}) {
  const [busy, setBusy] = useState(false);
  const confirm = useAppConfirm();

  const run = async () => {
    setBusy(true);
    try {
      await runRuleNow(rule, confirm, onRun);
    } finally {
      setBusy(false);
    }
  };

  return (
    <button
      type="button"
      disabled={busy}
      title={`Run ${rule.name} now`}
      aria-label={`Run ${rule.name} now`}
      onClick={() => void run()}
    >
      <Icon icon="play" size={13} />
    </button>
  );
}
