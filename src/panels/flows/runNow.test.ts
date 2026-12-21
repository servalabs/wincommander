import { describe, expect, test } from "bun:test";
import { emptyRule, type Action, type Rule } from "./rules";
import { runNowConfirmation, runNowFailure, runNowStarted, runRuleNow } from "./runNow";

function ruleWith(actions: Action[]): Rule {
  return { ...emptyRule(), name: "Night guard", actions };
}

describe("flow Run now", () => {
  test("a flow that only notifies or waits starts without a prompt", () => {
    const rule = ruleWith([
      { type: "NotifyAction", message: "hi", severity: "info" },
      { type: "DelayAction", seconds: 3 },
    ]);
    expect(runNowConfirmation(rule)).toBeNull();
  });

  test("a flow that changes the PC asks first and names it", () => {
    const prompt = runNowConfirmation(
      ruleWith([
        { type: "NotifyAction", message: "hi", severity: "info" },
        { type: "SetToggleAction", toggleId: "cap-webcam", on: true },
      ]),
    );
    expect(prompt?.title).toContain('"Night guard"');
    expect(prompt?.description).toContain("Its action will run immediately");
  });

  test("several consequential actions are counted", () => {
    const prompt = runNowConfirmation(
      ruleWith([
        { type: "CommandAction", command: "Cmd" },
        { type: "SignalAction", targetRole: "admins", signalType: "distress" },
      ]),
    );
    expect(prompt?.description).toContain("Its 2 actions");
  });

  test("a lockdown action is never treated as harmless", () => {
    expect(runNowConfirmation(ruleWith([{ type: "LockdownAction" }]))).not.toBeNull();
  });

  test("the started message reports admission, not completion", () => {
    const message = runNowStarted({ started: true, ruleName: "Night guard", actionCount: 1 });
    expect(message).toContain("started");
    expect(message).toContain("1 action)");
    expect(message).not.toContain("completed");
  });

  test("a refusal keeps the engine's reason and never claims a start", () => {
    expect(runNowFailure("Nothing was run: the conditions for 'X' are not met right now.")).toContain("Nothing was run");
    expect(runNowFailure(new Error("boom"))).toBe("boom");
    expect(runNowFailure("")).toContain("No actions were run");
  });

  test("a paused flow's prompt says that running it is a one-off", () => {
    const rule = { ...ruleWith([{ type: "CommandAction", command: "Cmd" }]), enabled: false };
    expect(runNowConfirmation(rule)?.description).toContain("currently paused");
    expect(runNowConfirmation({ ...rule, enabled: true })?.description).not.toContain("paused");
  });

  test("cancelling the confirmation never runs the flow", async () => {
    const rule = ruleWith([{ type: "CommandAction", command: "Cmd" }]);
    const ran: string[] = [];
    const started = await runRuleNow(rule, async () => false, async (id) => void ran.push(id));
    expect(started).toBe(false);
    expect(ran).toEqual([]);
  });

  test("accepting the confirmation runs exactly that flow", async () => {
    const rule = ruleWith([{ type: "CommandAction", command: "Cmd" }]);
    const ran: string[] = [];
    expect(await runRuleNow(rule, async () => true, async (id) => void ran.push(id))).toBe(true);
    expect(ran).toEqual([rule.id]);
  });

  test("a harmless flow runs without asking", async () => {
    const rule = ruleWith([{ type: "NotifyAction", message: "hi", severity: "info" }]);
    let asked = false;
    const ran: string[] = [];
    await runRuleNow(rule, async () => ((asked = true), true), async (id) => void ran.push(id));
    expect(asked).toBe(false);
    expect(ran).toEqual([rule.id]);
  });
});