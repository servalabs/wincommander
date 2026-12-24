# AGENTS.md — WinCommander public repository

This repository is public and AGPL-3.0 licensed. Keep every committed file safe
for public disclosure. Private Pro implementation, commercial planning, release
operations, acceptance evidence, internal audits, credentials, and vulnerability
ledgers belong in the sibling private `wincommander-pro` repository.

Before making changes, read [BESTPRACTICES.md](BESTPRACTICES.md). Apply the
stricter rule when instructions conflict.

## Public documentation

- [README.md](README.md) — install, usage, and public product overview
- [FEATURES.md](FEATURES.md) — user-visible Free/Pro/Fleet/Investigator boundary
- [ARCHITECTURE.md](ARCHITECTURE.md) — public architecture and source map
- [SECURITY.md](SECURITY.md) — disclosure policy, threat model, and public limits
- [TRANSPARENCY.md](TRANSPARENCY.md) — what runs on the PC, what Fleet can and
  cannot do, anti-coercion defaults
- [PERFORMANCE.md](PERFORMANCE.md) — responsiveness design and measurement status
- [OPEN_CORE.md](OPEN_CORE.md) — licensing and public/private source boundary
- [NON-GOALS.md](NON-GOALS.md) — deliberate product boundaries
- [POSITIONING.md](POSITIONING.md) — intended audience and product stance
- [CHANGELOG.md](CHANGELOG.md) — public release-facing changes
- [STATUS.md](STATUS.md) — current state of `main`, and how it was
  checked
- [WEAKNESSES.md](WEAKNESSES.md) — known engineering and product limits
- [USER-TASKS.md](USER-TASKS.md) — manual acceptance runs and owner decisions
- [RESEARCH.md](RESEARCH.md) — measured findings, rejected options, conditional
  opportunities
- [INTEGRATIONS.md](INTEGRATIONS.md) — external services, optional components
  and their trust boundaries
- [CONTRIBUTING.md](CONTRIBUTING.md), [CLA.md](CLA.md),
  [CODE_OF_CONDUCT.md](CODE_OF_CONDUCT.md) — contribution process and legal terms
- [BESTPRACTICES.md](BESTPRACTICES.md) — engineering baseline that applies to
  every change (`CLAUDE.md` is only a pointer to this file)
- Crate- and tool-local references, kept next to what they describe:
  `src-tauri/wincmd-pq-experiment/` (experimental post-quantum rehearsal
  tooling), `src-tauri/wci-verify/README.md`,
  `tools/import-secret-rules/README.md`

The public code and these root documents are the source of truth for public
interfaces. Detailed design references, plans, runbooks, mockups, private
implementation, commercial work, and acceptance records live in
`wincommander-pro`.

## Documentation ownership

- `README.md` is the concise public front door; it links to detail rather than
  reproducing feature, security, or technical reference material.
- `FEATURES.md` owns current user-visible capabilities and tiers;
  `POSITIONING.md` owns audience and differentiation; `NON-GOALS.md` owns
  deliberate exclusions; `OPEN_CORE.md` owns the licence boundary.
- `ARCHITECTURE.md` owns components, control/data flow, interfaces, and trust
  boundaries. `SECURITY.md` owns the threat model and disclosure policy.
  `TRANSPARENCY.md` owns the plain-language account of what runs on the PC and
  what Fleet can do; keep it consistent with the code and `SECURITY.md`.
- `PERFORMANCE.md` owns responsiveness design, budgets, baselines, and
  measurement evidence. `CHANGELOG.md` owns shipped historical changes.
- Living status documents (root Markdown, each fact in exactly one place):
  `STATUS.md` owns the current state of `main` and how it was
  checked; open work is tracked only in the private `wincommander-pro`
  `ROADMAP.md` (this repository has no roadmap file); completed work moves to
  `CHANGELOG.md` and the capability docs, and gated, disabled or unaccepted work
  is never described as shipped; `WEAKNESSES.md` owns known engineering and
  product limits that are not security claims; `USER-TASKS.md` owns manual
  acceptance runs and owner decisions; `RESEARCH.md` owns measured findings,
  rejected options and conditional opportunities; `INTEGRATIONS.md` owns
  external-service and optional-component boundaries.
- Public-appropriate content only in those files. Vulnerability details,
  private Pro/Fleet planning and internal audits stay in `wincommander-pro`;
  a limitation users must rely on belongs in `SECURITY.md` or `NON-GOALS.md`.
  Describe only limits already public in this repository's docs or source.
- Documentation structure: root Markdown only (plus the crate/tool-local
  references listed above). Do not add dated plans, audits, handoffs, redirect
  stubs or `docs/` trees; git history is the archive.

## Repository shape

- `src/` — React/TypeScript frontend
- `src/registry/` — public feature/toggle metadata and tier labels
- `src-tauri/commander-free/` — public Tauri/Rust desktop backend
- `src-tauri/wincmd-shared/` — neutral data-only inter-process contracts
- `src-tauri/wincmd-search/` — public local content-search engine
- `src-tauri/fleet-proto/` and `src-tauri/fleet-agent-core/` — neutral shared
  fleet wire types and client primitives
- `src-tauri/` also holds the SYSTEM service, helper executables and shared
  crates; [ARCHITECTURE.md](ARCHITECTURE.md) lists the workspace members and
  `src-tauri/Cargo.toml` is authoritative
- `tools/` — public build, encryption, code-generation, tier, and release checks

The private sibling provides paid implementations. Never copy private source,
comments, tests, strings, or internal documentation into this repository.

## Working here

Run commands from the repository root in PowerShell on Windows.

- Setup: `powershell -NoProfile -ExecutionPolicy Bypass -File .\tools\dev.ps1`
- Development: `bun run dev:tauri`
- Type-check: `bun x tsc --noEmit`
- Frontend lint: `bun run lint`
- Tier invariants: `bun run lint:tiers`
- Documentation links and anchors: `bun run lint:docs`
- Changed-file quality guards: `bun run lint:quality`
- Release Free: `.\tools\start-free-release.ps1 -Version X.Y.Z` bumps versions, tags, and
  starts `release.yml` with `release_profile=classical` (the default; `-ReleaseProfile hybrid`
  stops at the unconfigured post-quantum gate). Classical builds carry no `experimental-*`
  features; select it by `WINCMD_RELEASE_PROFILE=classical` or `--release-profile=classical`
  in the build tools.
- Generated type drift: `bun run gen:types:check`
- Free-binary string boundary: `bun run lint:strings-free`
- Rust checks: from `src-tauri`, run `cargo check --all-targets` and
  `cargo test --workspace`
- Rust lint: from `src-tauri`, run
  `cargo clippy --workspace --all-targets -- -D warnings`
- Repository validation: `bun run validate`
- Install the optional pre-push gate: `bun run hooks:install`; remove it with
  `bun run hooks:uninstall`. The hook runs repository-owned validation, but CI
  remains authoritative because local hooks can be bypassed.

The Rust toolchain is pinned in `rust-toolchain.toml`. Bun is the package
manager and task runner.

Shared React components, including Risk Matrix, come from the pinned `assets`
submodule. Initialize it with `git submodule update --init --recursive -- assets`;
source archives must include its contents. Local build/dev entry points check
essential shared assets before compiling or starting the app.

## Public-repository rules

- Use `rg`/`rg --files` for search.
- Preserve unrelated working-tree changes.
- Keep product Markdown in the public root; do not add dated plans, readiness
  ledgers, internal audits, or private runbooks here. Open work belongs in
  the living files above.
- Do not commit `.env`, credentials, signing material, internal endpoints,
  private design URLs, local capture paths, or customer/employee data.
- Keep paid enforcement server-side/backend-side. UI visibility is not an
  entitlement boundary.
- Do not widen Tauri filesystem or shell capabilities without a narrow,
  reviewed requirement.
- Do not accept arbitrary shell commands, executable paths, URLs, hosts, or
  integrity hashes from the frontend.
- Keep `wincmd-shared`, `fleet-proto`, and `fleet-agent-core` neutral: data and
  protocol contracts only, never proprietary implementation logic.
- New public source must remain compatible with the AGPL boundary described in
  [OPEN_CORE.md](OPEN_CORE.md).
- New files should stay under roughly 300 lines. Put state/IPC in hooks or
  services and pure logic in `src/lib/`.
- Never use `dangerouslySetInnerHTML`. Never invoke PowerShell directly from
  JavaScript.

## Required generated artifacts

- After editing any plaintext backend `.ps1`, run `bun run encrypt-backend`.
- After editing shared Rust wire types, run `bun run gen:types`, then
  `bun run gen:types:check`.
- Backend command changes must preserve tier and module registration; run the
  tier and CLI-catalog checks defined in `package.json`.

## Before finishing

Run the smallest relevant checks plus the documentation/link checks for the
files changed. Do not claim live Windows, Server/RDS, physical-device, signed
release, browser, or field behavior unless it was actually exercised in that
environment. Record internal failures and follow-up work in the private repo,
not in public documentation.
