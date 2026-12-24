// tools/check-tier-invariants.ts
//
// ═══════════════════════════════════════════════════════════════════════
// CI INVARIANT — Tier + risk-axis correctness
// ═══════════════════════════════════════════════════════════════════════
//
// Loads the toggle + feature registries and asserts every entry obeys
// the tier and risk invariants described in ARCHITECTURE.md (Tier & risk model):
//
//   1. tier in {"free", "paid"}                         (TS already enforces)
//   2. irreversible: true   ⇒ needsAdmin: true
//   3. irreversible: true   ⇒ tier === "paid"
//   4. proOnly: true ⇒ tier === "paid"
//   5. reducesSecurity: true ⇒ tier === "paid"
//      (except REDUCES_SECURITY_FREE_EXEMPT — registry-only, see below)
//   6. tier === "free"      ⇒ !proOnly   (corollary of 4)
//
// Exit 0 = all pass. Exit 1 = at least one violation, with a printed
// summary listing every offending entry. Run via:
//
//   bun run tools/check-tier-invariants.ts
//
// Wired into CI by .github/workflows/invariants.yml.

import { ALL_TOGGLES } from "../src/registry";
import { BLOCKLISTS, FEATURES } from "../src/registry/features";
import type { ToggleDef, Tier } from "../src/types/toggles";

interface RegistryEntry {
  registry: string;
  id: string;
  tier: Tier;
  needsAdmin: boolean;
  irreversible: boolean;
  reducesSecurity: boolean;
  proOnly: boolean;
}

const VALID_TIERS: ReadonlySet<Tier> = new Set<Tier>(["free", "paid"]);

// ── Invariant 5 exemptions ─────────────────────────────────────────────
//
// reducesSecurity ⇒ paid exists because Free does not ship code that
// weakens a security feature (Defender disablement, VBS teardown, OOBE
// bypass). It is a proxy for "this needs the Pro sidecar", not a rule that
// every security-reducing setting must be sold.
//
// These entries are plain HKLM registry DWORD writes: nothing destructive,
// nothing irreversible, and the reducesSecurity flag still drives the
// warning dialog in the UI. They are Windows Server administration basics
// and shipping them behind the paywall would be arbitrary. Keep this list
// SHORT and registry-only — anything touching Defender, VBS, SmartScreen,
// or the OOBE flow belongs in the sidecar and must not be added here.
const REDUCES_SECURITY_FREE_EXEMPT: ReadonlySet<string> = new Set([
  "toggles/serverCtrlAltDel", // DisableCAD — drops the logon SAS requirement
  "toggles/serverIeEsc",      // IE ESC Active Setup IsInstalled=0
]);

function toEntry(registry: string, t: ToggleDef | { id: string; tier: Tier; needsAdmin: boolean; irreversible: boolean; reducesSecurity: boolean; proOnly: boolean }): RegistryEntry {
  return {
    registry,
    id: t.id,
    tier: t.tier,
    needsAdmin: t.needsAdmin,
    irreversible: t.irreversible,
    reducesSecurity: t.reducesSecurity,
    proOnly: t.proOnly,
  };
}

function checkAll(entries: RegistryEntry[]): string[] {
  const violations: string[] = [];

  for (const e of entries) {
    const where = `${e.registry}/${e.id}`;

    if (!VALID_TIERS.has(e.tier)) {
      violations.push(`${where}: tier="${e.tier}" must be "free" or "paid"`);
    }

    if (e.irreversible && !e.needsAdmin) {
      violations.push(`${where}: irreversible=true requires needsAdmin=true`);
    }

    if (e.irreversible && e.tier !== "paid") {
      violations.push(`${where}: irreversible=true requires tier="paid", got "${e.tier}"`);
    }

    if (e.proOnly && e.tier !== "paid") {
      violations.push(`${where}: proOnly=true requires tier="paid", got "${e.tier}"`);
    }

    if (e.reducesSecurity && e.tier !== "paid" && !REDUCES_SECURITY_FREE_EXEMPT.has(where)) {
      violations.push(`${where}: reducesSecurity=true requires tier="paid", got "${e.tier}"`);
    }

    if (e.tier === "free" && e.proOnly) {
      // Corollary of the above; surfaces as a clearer message in the
      // common case ("you put a Pro-only operation in the Free binary").
      violations.push(
        `${where}: tier="free" must not have proOnly=true (Free does not ship Pro-only operations)`,
      );
    }
  }

  return violations;
}

function main(): void {
  const entries: RegistryEntry[] = [
    ...ALL_TOGGLES.map((t) => toEntry("toggles", t)),
    ...BLOCKLISTS.map((b) => toEntry("blocklists", b)),
    ...FEATURES.map((f) => toEntry("features", f)),
  ];

  const violations = checkAll(entries);

  if (violations.length === 0) {
    console.log(
      `[invariants] OK — ${entries.length} entries (${ALL_TOGGLES.length} toggles, ${BLOCKLISTS.length} blocklists, ${FEATURES.length} features) pass all 6 tier+risk invariants.`,
    );
    process.exit(0);
  }

  console.error(
    `[invariants] FAIL — ${violations.length} violation(s) across ${entries.length} entries:`,
  );
  for (const v of violations) {
    console.error(`  - ${v}`);
  }
  console.error(
    "\nSee ARCHITECTURE.md (Tier & risk model) for the tier and risk rules.",
  );
  process.exit(1);
}

main();
