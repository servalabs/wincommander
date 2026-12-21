// runNow.ts — pure helpers for the flow card's "Run now" button.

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
 * Text for the confirmation shown before a manual run, or null when every
 * action is harmless and the run can start straight away.
 */
export function runNowConfirmation(rule: Rule): string | null {
  const consequential = rule.actions.filter((action) => !HARMLESS_ACTIONS.has(action.type));
  if (consequential.length === 0) return null;
  const count = consequential.length;
  return `Run "${rule.name}" now? ${count === 1 ? "Its action" : `Its ${count} actions`} will run immediately on this PC, exactly as if the trigger had fired.`;
}

export function runNowStarted(result: RunNowResult): string {
  const count = result.actionCount;
  return `Run now started "${result.ruleName}" (${count} action${count === 1 ? "" : "s"}); the result appears here when it finishes.`;
}

export function runNowFailure(error: unknown): string {
  const message = error instanceof Error ? error.message : String(error);
  return message || "Run now failed. No actions were run.";
}
