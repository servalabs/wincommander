# Weaknesses — WinCommander Free

Known engineering and product limits of the Free client that are not security
claims. Limits that qualify what users may rely on for security are owned by
[SECURITY.md](SECURITY.md#current-operational-limits) and
[NON-GOALS.md](NON-GOALS.md); unfinished features are in
the private open-work ledger. This is a public list: it holds only limits already
disclosed in public documentation or visible in public source, and no
vulnerability details (report those through [SECURITY.md](SECURITY.md)).

## Known regressions on main

- **Standard users cannot record evidence events.** The evidence-history
  migration stores the ledger and its key in the machine-state directory, which
  is protected to SYSTEM and Administrators, while the desktop runs as the
  invoking (standard) user. A standard-user session is expected to fail to
  record events and to persist the failure marker. Verified for the ACL
  mechanism on one synthetic standard account only; the installed application
  and real ledger were not exercised. Widening access to Users is not an
  acceptable fix, because it would let any user alter or delete device-wide
  evidence and the key. A service-mediated design is recorded in
  [RESEARCH.md](RESEARCH.md#conditional-future-opportunities); it is not
  implemented.
- The clippy and unit-test failures that came with the 2026-11-16 merge of `dev`
  were fixed the same day; see [STATUS.md](STATUS.md#the-2026-11-16-merge-of-dev).

## Fleet connect

- **Persistent-state rollback is not prevented.** The epoch floor and enrollment
  generation bound to it are persisted state with no independent anti-rollback
  anchor; restoring an older copy of that state is not detected. Replay and
  same-generation rollback are refused only against the state that is present.
- **Recovery and re-admission are disabled by design.** The panel does not offer
  them and the native commands refuse, so no recovery path ships
  (tracked in the private open-work ledger).
- **Commands still use the legacy check-in route**, not the v2 enrollment
  path (tracked in the private open-work ledger).
- **Identity history from an old Fleet database is not migrated.** There is no
  safe migration procedure.
- Trust repair, epoch adoption and dispatch changes are covered by automated
  tests; they were not exercised on an installed service against a live Fleet
  server.

## Validation gaps

Behaviour below is covered by source review and automated tests at most; it has
not been validated in the named environment. Acceptance work is tracked in
[USER-TASKS.md](USER-TASKS.md).

- Windows Server and RDS sessions (Server Core is not a GUI target).
- Installed-service behaviour for standard users, password resets and
  simultaneous users.
- Physical USB devices, hardware-backed keys and TPM paths.
- Signed installers, the installed update path and clean-machine installs.
- Windows-only automated tests (`#[cfg(windows)]` Rust tests and PowerShell
  suites) do not run on Linux or macOS; contributors without Windows cannot
  reproduce them locally.
- Irreversible actions leave no audit record of their own. The confirmation
  dialogs for secure shred (`src/components/ShredConfirmationDialog.tsx`),
  crypto-erase (`src/panels/vault/CryptoEraseConfirmDialog.tsx`) and the
  network-maintenance resets (`src/panels/network/DangerConfirmDialog.tsx`)
  call no evidence-ledger write, and no backend code outside the optional
  developer tools and the paid-sidecar bridge writes to the ledger. The user
  sees a result in the dialog; no ledger entry records that the action was
  confirmed or run. The local operation history is a clearable
  display aid, not an audit log ([SECURITY.md](SECURITY.md)). Checked by
  reading the source; not exercised on Windows.
- **Index format change (schema 8).** An ordinary index from an older build is
  rebuilt once when the app next opens it for writing. Until then, and for any
  reader that opens it without writing, the old index is reported as needing a
  rebuild: this includes the Pro Fleet content-search reader, so Pro must be
  built from a Free checkout at or after this change, and a VeraCrypt volume
  mounted read-only keeps an index that cannot be read until one writable mount
  rebuilds it. Checked in the source and the unit tests, not on an installed
  upgrade.
- **Content-index limit is local, and full means partial search.** The limit
  (default 2 GB, minimum 512 MB, no maximum) is a per-PC setting, not a Fleet policy.
  New files stop being added at the limit (less a flush reserve of about 2 percent);
  files that were left out are only indexed after the user raises the limit (each
  raise is 3 GB and is asked for again at the next limit) or frees space, and a file that is more important than ones
  already indexed does not replace them. The ordering across a very large file tree
  is exact only within each ten-minute crawl window and each pass keeps at most
  100,000 candidates in memory. Candidate ordering uses modified time, because access
  times are unreliable on NTFS. Not measured on a real multi-terabyte machine.
  The size is held at or under the limit in steady state (tested), but this is not a
  guarantee at every instant: a merge writes its new segment next to the old ones,
  and Windows cannot delete mapped files until the reader reloads. Merges are only
  started when their inputs fit beside the existing files under the limit (a
  mostly-deleted segment may use the last bytes), merges already running are
  counted for a few seconds, and files written between two size checks are covered by
  the 2 percent reserve. The stress runs stayed under a 20 MB limit (peaks 19.7 and
  19.9 MB), but they are two synthetic workloads; an index of several GB that is
  rewritten heavily has not been sampled. Free disk space is checked on the index volume at most every
  few seconds, and only from the ordinary index; private (VeraCrypt) volumes are not
  checked. The free-space reserve is not tested on a real full disk.

## Build and release

- Release builds are not byte-reproducible: the encrypted PowerShell modules use
  a per-build random salt (`tools/encrypt.ts`, `commander-free/build.rs`), and
  the drafted reproducible-build job in `invariants.yml` is disabled. Provenance
  rests on the SLSA attestation and SBOM published with each release. That the
  salt alone prevents identical rebuilds is inferred, not tested.
- The root `latest.*.json` update manifests all record version `3.2.8` (dated
  2026-08-06) while the app is `3.7.0` (latest release `3.6.9`). (`latest.investigator.json` holds a
  signed payload that also records `3.2.8`.) No script in this repository reads them; who owns them is an open
  question ([USER-TASKS.md](USER-TASKS.md)).
- The Markdown link check runs only when code paths change, because the CI
  path filters exclude `*.md`. Documentation-only changes are checked locally
  (`bun run lint:docs`).
- `gen:types:check` and Rust checks need a Rust toolchain; the repository's
  development flow targets Windows PowerShell.

## Domain-joined PCs

These limits apply to the Group Policy guard, which is new in 3.7.0 (not yet
released).

- The Group Policy guard covers the policy writes and removals made by Free's
  PowerShell modules, the shared app-access module and the Remote Desktop
  redirection controls. It does not cover the local service, which writes
  Remote Desktop policy values without checking who owns them. A new write
  that calls the registry cmdlets directly is not guarded unless it asks the
  guard first; no automated check enforces this.
- The guard only looks at keys under a `Policies` path. A Group Policy Object
  that sets a value elsewhere in the registry is not detected.
- Under `HKEY_USERS`, only domain and local accounts are checked. The default
  profile and service accounts are not.
- A change that covers several values can stop at the first one a Group Policy
  Object owns and leave the earlier ones applied. Some removals leave an owned
  value in place without reporting it.
- The "Post-update cleanup" task carries its own copy of the guard. A task
  created by an earlier version keeps its unguarded script until the option is
  turned on again.
- A toggle whose value comes from a Group Policy Object still shows as turned
  on, and is not marked as managed by the organization until someone tries to
  change it.
- Several tweaks run `gpupdate /force` after a change. On a domain PC that is
  away from its domain controllers this can be slow.
- The guard has been tested against modelled Group Policy results and against
  a real PC that is not on a domain. It has not been run on a domain-joined PC.

## Code health

- Twenty source files that arrived with the 2026-11-16 merge are over the
  changed-file size guard (new files over 320 lines, grown files over 360), for
  example `commander-svc/src/fleet_handoff_confirmation.rs` (about 3,300 lines),
  `commander-free/src/evidence_storage.rs` (about 1,900) and
  `commander-free/src/disk_tree_delete.rs` (about 1,700). The guard only
  inspects additions since its base, so it passes for new changes; splitting
  these files by responsibility is open work.
- More than 150 items across about 75 files are marked `#[allow(dead_code)]`
  (most in `license.rs`, then `licence_release_guard.rs`, `settings.rs` and
  `explorer_context.rs`) because they are unused in
  some feature or build combinations; they should be gated with `cfg` or removed
  when those paths settle.
- Several legacy files are far above the 300-line guideline in
  [AGENTS.md](AGENTS.md), for example `commander-free/src/backend.rs`
  (about 11,000 lines), `commander-svc/src/vault_access.rs` (about 10,000) and
  `commander-svc/src/pipe.rs` (about 7,500). The quality guard only blocks new
  large files and growth of small ones, so existing giants stay.
- Some source comments cite internal audit finding IDs (for example F-1, F-3)
  whose reports are not in this repository.
- One runtime message (`flow_capabilities.rs`) still says CameraTrigger is
  "tracked as `flows.fix-camera` in the roadmap"; no such tracker exists here
  (tracked in the private open-work ledger).

## Optional third-party components

Components fetched on demand are not all pinned or verified by WinCommander
([INTEGRATIONS.md](INTEGRATIONS.md)):

- ImDisk installer: downloaded over HTTPS from a third-party host and
  Authenticode-checked before it runs (`core/utils.ps1`,
  `Test-ImDiskInstallerSignature`). The signature must be valid and name the
  expected publisher subject; there is no certificate-thumbprint or hash pin.
- The ransomware monitor counts write events only; the pure entropy helpers
  in `wincmd-shared/src/entropy.rs` are not yet used by it.
- Privacy Shield Python packages (`pip` itself, mediapipe, numpy, protobuf and
  related) are installed by `dependencies.ps1` without version or hash pins.
- Privacy Shield detector models are fetched from Google's public model
  storage; only a minimum-size check was found, no hash pinning.
- Firefox extensions are installed by add-on slug through Firefox policy;
  WinCommander does not pin their hashes.
- winget packages rely on winget's own verification, and winget is absent on
  Windows Server 2019/2022.

## Review depth of public claims

- The network-use list in [README.md](README.md) and
  [INTEGRATIONS.md](INTEGRATIONS.md) comes from a source review, not a traffic
  audit.
- [PERFORMANCE.md](PERFORMANCE.md) describes responsiveness design and some
  figures from single development machines. No reproducible baseline or
  installed-application timing exists.
