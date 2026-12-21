// runNow.ts — pure helpers for the flow card's "Run now" button.

import type { AppConfirmationRequest } from "@/components/shared/AppConfirmDialog";
import type { Action, Rule } from "./rules";

/** What `flow_fire_now` returns once the engine has admitted the run. */
export interface RunNowResult {
  started: boolean;
  ruleName: string;
  actionCount: number;
}

// Actions with no effect outside WinCommander's own window.
const HARMLESS_ACTIONS: ReadonlySet<Action["type"]> = new Set(["NotifyAction", "DelayAction"]);

/**
 * The confirmation shown before a manual run, or null when every action is
 * harmless and the run can start straight away.
 */
export function runNowConfirmation(rule: Rule): AppConfirmationRequest | null {
  const consequential = rule.actions.filter((action) => !HARMLESS_ACTIONS.has(action.type));
  if (consequential.length === 0) return null;
  const count = consequential.length;
  const paused = rule.enabled ? "" : " This flow is currently paused; this runs it once.";
  return {
    title: `Run "${rule.name}" now?`,
    description: `${count === 1 ? "Its action" : `Its ${count} actions`} will run immediately on this PC, exactly as if the trigger had fired.${paused}`,
    confirmLabel: "Run now",
  };
}

/** Confirm if needed, then run. Resolves true only when the run was requested. */
export async function runRuleNow(
  rule: Rule,
  confirm: (request: AppConfirmationRequest) => Promise<boolean>,
  run: (ruleId: string) => Promise<unknown>,
): Promise<boolean> {
  const request = runNowConfirmation(rule);
  if (request !== null && !(await confirm(request))) return false;
  await run(rule.id);
  return true;
}

export function runNowStarted(result: RunNowResult): string {
  const count = result.actionCount;
  return `Run now started "${result.ruleName}" (${count} action${count === 1 ? "" : "s"}); the result appears here when it finishes.`;
}

export function runNowFailure(error: unknown): string {
  const message = error instanceof Error ? error.message : String(error);
  return message || "Run now failed. No actions were run.";
}
