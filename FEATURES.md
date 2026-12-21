# Features — WinCommander

This is the public, user-visible capability and entitlement summary. The public
code is authoritative for Free behavior. Private implementation details,
internal plans, and acceptance evidence are intentionally omitted.

This page describes the current source, which is version 3.7.0 and **not yet
released**, plus the changes listed under "After 3.7.0" in
[CHANGELOG.md](CHANGELOG.md) (marked "After 3.7.0" below). The latest published
release is v3.6.9, so some of this page is not in it. The larger additions are
marked "3.7.0".

> **Reconciliation caveat:** this document was merged textually with the
> 2026-11-16 `dev` merge (859 commits) and was not reconciled feature by feature
> against them; see [STATUS.md](STATUS.md#the-2026-11-16-merge-of-dev). Treat rows for
> features that arrived with that merge as unverified.

## Editions

| Edition | Intended use | Source / access |
| :-- | :-- | :-- |
| Free | Local Windows visibility, baseline privacy and hardening controls, alerts, maintenance, and search | Public AGPL source in this repository |
| Pro | Advanced local automation, containment, secure cleanup, vault workflows, and premium safeguards | Proprietary; paid entitlement |
| Investigator | Isolated forensic acquisition, analysis, verification, and reporting workflow | Proprietary; separate Investigator entitlement |
| Fleet | Organization-managed policy, remote operations, reporting, integrations, and retention | Proprietary service entitlement |

An on-screen lock is not the security boundary. Paid operations are checked by
the backend and private component before execution.

## Free

### Windows privacy and posture

- Visible Windows privacy, telemetry, application, network, and security-posture
  controls where the public backend supports the operation.
- Additional account and PC app-permission defaults for presence sensing,
  passkeys and the passkey list, Bluetooth, human-interface devices, custom
  sensors, serial ports, USB, Wi-Fi information and Wi-Fi Direct. Availability
  depends on what Windows exposes. After 3.7.0, presence sensing is also
  reported unavailable (with a reason) for a single account, on Windows builds
  before 25000, on editions other than Pro, Enterprise, Education and IoT
  Enterprise, and when the build or edition cannot be read. The interface does
  not show the reason yet.
  Restoring a WinCommander change restores the prior default; individual app
  exceptions and administrator policies can affect access.
- Current-versus-intended state reporting so the UI can show whether Windows
  actually applied a requested setting.
- Fix All keeps supported Explorer preferences in the current Windows account,
  even when machine-wide fixes are selected. Machine protections still require
  elevation; mixed or application-defined actions retain their actual scope.
  Failed or pending changes remain actionable. Kernel DMA Protection requires
  confirmed Windows hardware status, not just a saved policy preference.
- Needs Attention, Fix All, automatic Fix All, drift repair, Auto Heal and the
  privacy/cleanup scores cover only settings shown in the panels for the
  current persona, Guided/Expert interface, selected feature areas and licence;
  a setting locked by managed organisation policy is still repaired.
- Safety metadata for administrative, security-reducing, and destructive
  operations.
- Optional policies to hide the Start recommended section and Settings Home
  on supported Windows 11 editions. Existing Settings page restrictions are
  retained, and WinCommander changes can be restored to their previous state.
- Separate controls for the Include in library, Give access to and Share
  right-click registrations when detected. They preserve other registry data
  and offer restoration from the account that made the change; Windows menus
  can vary by version and account.
- Optional Windows Update policy to avoid scheduled update restarts while a
  user is signed in. It requires Windows' scheduled-install setting; when no
  schedule is configured, users can explicitly add and later restore one. It
  does not prevent all restarts. Existing administrator policies are preserved.
- Dashboard Bluetooth uses Windows machine policy, with administrator approval
  and the matching local service. It does not disable adapters. Policy control
  checks eligible Windows client editions and Server 2025 or later against the
  installed policy provider and configured/effective results. A missing provider
  is reported explicitly; managed or uncertain policy is not overridden. Allow
  releases only a confirmed WinCommander restriction; it does not turn the radio
  on. The compact control checks status automatically and uses in-app notifications.
- 3.7.0: on a PC joined to an Active Directory domain, a policy value that a domain
  Group Policy Object controls is not written or removed by WinCommander's
  tweak and privacy controls; the change is refused and names the Group Policy
  Object. When the PC's Group Policy results cannot be read, the change is
  refused rather than assumed safe. Background Group Policy refresh cannot be
  turned off on a domain PC. PCs that are not on a domain behave as before.
  [WEAKNESSES.md](WEAKNESSES.md) lists what this does not cover.
- Export/import of non-secret application settings through validated backend
  paths.
- 3.7.0: clipboard history, cloud clipboard sync and Paste Monitor controls are
  offered to the Secure profile only.
- 3.7.0: the Dev Tools, Productivity, Saved Sites and Flows pages are hidden by
  default. They can be revealed from Secret Settings.
- 3.7.0: a Social media blocklist, and the EaseUS and Wondershare lists can be
  switched on from the Network panel.

### Managed deployment (3.7.0, not yet released)

- The Group Policy templates (ADMX and en-US ADML) in `resources/gpo/` gain
  many settings. Fleet can set most of the same values on a machine-mode PC.
  Group Policy wins.
- Policy can lock settings, hide pages, hold staff to the Casual persona and
  Guided interface, and hide Lockdown, Secure Shredder and trace wipes. Where
  allowed, an administrator can unlock hidden features for one session through
  the Windows prompt. That never changes a locked value.
- `EnforcedBlocklists` and `EnforcedPortBlocks` are applied by the service with
  nobody signed in. `EnforceWifiGuard` needs Pro and a running app.
- `wincommander-free.exe --policy-report` prints what policy sets and locks, as
  JSON.
- `wincommander-free.exe --provision` is an unattended run for Active Directory
  rollouts: update from a share, install Pro, activate a licence and enrol in
  Fleet. It needs an administrator or SYSTEM. Enrolment runs only after the
  licence step succeeds and Pro is present.

### Local alerts and visibility

- Active Ports can copy the currently visible connection snapshot as a text
  report. It reflects the selected filters and scan cap; it is not packet
  capture or a history of past connections.
- An optional Active Ports session report samples local and remote endpoints
  during refreshes, including rows hidden by filters. It can miss short-lived
  connections and does not show traffic contents or establish direction. It is
  memory-only, limited to 1,000 rows, and stops when the view closes.
- Port Guard can copy its retained inbound observation history with coverage,
  dropped-event and retention information. It covers watched ports rather than
  all network traffic, and repeated observations are not necessarily separate
  connections or logins.

- Local ransomware-style mass-change alerting.
- Basic USB attach/detach timeline, observed volume mounts/unmounts, and device
  visibility. Times reflect periodic observation, not a complete Windows history.
  Manual Pro block/allow actions appear with their Windows verification result.
- Local clipboard-risk warnings, scored secret/identifier detectors, catalog
  controls and content-free match explanations. Optional contact checks start
  off; detector scores are evidence, not proof of an active secret. Paid
  clipboard masking preserves text outside the matched spans.
- Optional background Bluetooth LE scan that warns when camera-capable smart
  glasses (Ray-Ban/Oakley Meta, Snap Spectacles, Vuzix and similar) are likely
  within roughly 10 m. It matches public Bluetooth vendor identifiers, so other
  devices from the same vendors can trigger it and switched-off glasses are not
  seen. A warning is not evidence of recording. Device addresses and names are
  not stored; it needs a working Bluetooth radio.
- Monitor Operations Center: one content-free view of Free and Pro monitor
  coverage, armed state, recent-event counts, cadence, stale/degraded health,
  unavailable services, and entitlement-locked capabilities.
- Local security and application status surfaces.
- Read-only trust-store audit for machine and current-user certificates, with a
  locally saved baseline and Windows AuthRoot comparison. Differences are
  review signals; they do not identify a certificate as malicious.
- Local productivity view backed by the user's local ActivityWatch instance
  when installed and enabled.

### Maintenance

- Scheduled cleanup tasks are named `WinCommander Cleanup <nn> <category>` (a
  trailing owner hash marks per-user tasks) in the `\WinCommander\` Task
  Scheduler folder. App updates migrate
  recognized legacy tasks while preserving their schedules and disabled state.
- Turning auto-start off removes the app's logon and elevated-launch tasks;
  turning it on recreates them as `WinCommander Sign-in Startup` and
  `WinCommander Administrator Launcher` under `\WinCommander\`.
  Installed sign-in startup uses the account's highest available token;
  standard users remain in their own limited session. Updates preserve OFF.
- Secret Settings includes **Start silently in tray** beside auto-start. It is
  one shared setting for everyone on the PC, changeable from an elevated app.
  It defaults to on when no machine choice is saved; old personal choices no
  longer override it. Turning it off opens sign-in launches maximized within
  the display's usable area; PIN and hide settings still apply.
- Secret Settings shows whether the running app is **Administrator (elevated)**
  or **Standard (not elevated)**. An unreadable privilege status is shown as
  unavailable, with a retry control.
- Calculator Lock uses the visible name **calculator.** for its shortcuts.
  Windows controls Search ranking and may also show Windows Calculator. With
  Hide mode also on, the calculator shortcuts stay as the cover while the
  WinCommander shortcuts stay hidden. With an
  elevated app and available local service, the two shared WinCommander links
  follow account claims for all users and are restored after all claims end;
  Stealth mode shows the shared calculator. cover there, and the lock also
  hides WinCommander from Installed apps. Updates add no WinCommander
  shortcut while Hide or the lock is on. Failures are reported; pinned
  shortcuts remain unchanged.
- Auto Heal checks observed drift every minute while the app is running and
  retries failed repairs. Unavailable Windows status is not treated as OFF;
  changes requiring administrator access remain blocked without that access.
  Dashboard action failures appear in Notifications, with unresolved findings
  kept available for retry.
- Preview-first maintenance flows for supported cleanup categories.
- Maintenance workspaces for Deep Cleanup, Windows Storage, duplicates, disk
  analysis, startup, and registry hygiene. Local maintenance results appear in
  Logs. Large Files and file-type breakdowns are available in Disk Space Analysis. The compact tab row stays
  visible while its content scrolls. System Cleanup retains Browser Audit,
  Editor History, Office Document History, Adobe Recent Files, Windows activity,
  clipboard, network and credential tools.
- System Cleanup distinguishes verified empty sources from unavailable or
  incomplete reads. Saved Credentials and Git Activity provide scan-only
  identity/configuration metadata with an explicit source scope. Amcache needs
  a readable Windows registry inventory; Resource Usage History currently
  reports SRUM database metadata rather than decoded historical records.
- Dedicated developer-tool and AI-cache categories. AI cache cleanup excludes
  user-managed models, datasets, credentials, and resumable upload staging.
- Deep Cleanup scans supported application cache locations automatically and
  shows only categories with discovered targets; selection totals and review
  actions sit beside the scan control. Windows
  Storage focuses on Windows-managed storage cleanup. Windows Spotlight,
  Legacy Icon Cache and BranchCache remain in System Cleanup alongside browser
  history, location traces, DNS and app activity.
- Disk analysis with synchronized folder results, treemap/sunburst charts,
  chart depth, navigation history, progress, and cancellation. Partial scans
  identify skipped entries and scan limits; charts show logical file sizes,
  not measured physical allocation or guaranteed reclaimable space.
- Space and Large Files share one Disk Space Analysis workspace.
  The selected-folder inspector has reserved space beside the chart; small
  or display-limited areas are represented by an explicit Other tile.
  File Types reports counts and logical sizes by category and extension in the current cached scope.
  Partial scans offer a fresh scan of a browsed subfolder for more detail.
- Large Files uses a selected minimum file size, type filters, search, and
  sorting. Results disclose the backend display limit and incomplete scans.
  Folder exploration and Open in Explorer are separate from confirmed file
  deletion; recursive folder deletion is unavailable in the analyzer.
- Duplicate Smart Select and an explicit copy-to-keep preference, with
  backend content and identity rechecks, retention checks, and a refreshed
  scan after removal. Repeated paths and hard links are not counted as extras.
  Protected application files and other user profiles are excluded from removal;
  Windows file ownership is checked before deletion. After 3.7.0, a standard
  user can remove files even when another profile's folder cannot be opened:
  that folder is checked from its parent's listing and stays protected, and
  anything that cannot be verified is still refused. A new scan also removes
  workspaces left by interrupted scans.
  Entering Duplicate Cleanup scans local fixed drives automatically; chosen
  folder scans remain available. A disk-backed inventory bounds memory use;
  paged groups disclose their result limits and partial-scan status.
  Files under literal `.git` directory components remain reviewable but are
  protected from duplicate removal; this does not identify bare repositories
  or external Git directories.
- Deep Cleanup expands application/category rows into backend-discovered
  folders and a bounded preview of exact files, with logical sizes and counts.
  Database-vacuum estimates are distinguished from measured file sizes.
- Startup review includes enabled/disabled filters, available publisher and
  launcher details, and exact-entry enable/disable controls. Startup delay
  and memory savings are not inferred from a running process's memory use.
- Application selection reveals available publisher, version, installed size
  and location beside the scrollable results. Unavailable metadata is labeled;
  protected or ambiguous program targets cannot be selected for removal.
- Local display history retains up to 100 supported maintenance results in
  the current application profile. It is clearable and is not an evidence
  receipt or a measurement of physical space recovered.
- Service Profile recommendations use current Windows service settings, not an
  expiring run timestamp. Already-applied settings stay resolved across restarts;
  changes and per-service failures remain actionable. From 3.7.0, Needs
  Attention and Fix All offer it only to the Secure persona with the Expert
  interface.
- Guided Routine Hygiene previews an exact, test-locked cache allowlist and
  refuses bulk clear when any category is missing, busy, failed, or unscanned.
  Clears run sequentially and publish an authoritative post-action rescan.
- Duplicate, empty-folder, broken-shortcut, package, registry, and firewall
  review surfaces where available in the current build.
- Backend-owned candidate identifiers and live revalidation before mutations;
  the frontend does not submit arbitrary filesystem targets.
- Explorer and search-result secure erase pins the selected object and its
  ancestors with Windows handles. Regular files are overwritten, read back and
  deleted through one handle; folders are inspected completely first and then
  erased entry by entry through pinned handles. Reparse points, hard-linked
  files, protected roots and objects replaced after selection are refused.
  Overwrite does not guarantee removal from SSD/NVMe remapped cells. Windows
  tests for these checks exist in `commander-context-shred`; live behavior on
  real Explorer selections is not verified here.

### Search and automation surface

- 3.7.0: local filename search from a built-in index of fixed NTFS volumes, held
  in memory by the WinCommander service: words in any order, words supplied by a
  parent folder, `*`/`?` patterns, kind, type, size and date limits, ranked
  results. The index follows the NTFS change journal, writes nothing to disk and
  is released after 30 idle minutes. A caller who is not an elevated
  administrator never receives names inside another user's profile folder, nor a
  name in a folder that caller cannot list (checked by Windows as that caller).
  A shown path can still name a parent folder the caller cannot list, and a
  word matching only such a folder can make a file match; see
  [SECURITY.md](SECURITY.md).
  Tests cover the engine, including a create/rename/move/delete round trip on a
  real volume; an installed release build is not verified here.
- When the built-in index cannot answer (service absent, no eligible volume),
  filename search uses the supported Everything integration. Everything is
  optional: the Search Files screen opens without it.
- Instant Search installation checks both Everything and its separate search CLI,
  repairs missing components, and verifies their presence before reporting success.
- Local keyword search inside supported document and text formats. All words are
  required; any-word matching is used only when that finds nothing. At start only
  new or changed files are re-read, and documents for removed files are deleted.
- The content index stays under a hard on-disk limit (2 GB by default; at least
  512 MB and no maximum, set in Search Files settings as a preset or a custom size). Only a short preview of each file is stored, large
  logs, data dumps and unknown-type files are capped tighter than documents, and
  dependency and build folders are excluded by default. When the index fills
  (new files stop at the limit; a warning shows from 90 percent), the app
  asks whether to keep the limit, raise it by 3 GB (13 to 16 GB, for example) or
  choose folders, and asks again at every later limit. Indexing also pauses, with a
  "not enough free disk space" message, when the disk would drop below 5 GB or 5
  percent free (the larger); file-name search is not affected by the limit. With more files than fit,
  the personal folders come first, then recent, small documents before old, large
  ones. Searching inside files is then partial; the status shows the share indexed.
- Selected VeraCrypt folders keep filename/content indexes inside their mounted
  volume. Existing indexes support read-only access; writable mounts reconcile
  changes. Private results disappear after locking. See the
  [security boundary](SECURITY.md#private-volume-search).
- Read-only production CLI for catalog and audit workflows.
- Public UI and typed bridges for paid automation without publishing the paid
  engine.

### Read-only paid-feature support

- Upgrade discovery and entitlement status.
- Signed installation/launch surface for separately entitled components.
- Read-only status or verification where exposing it does not perform a paid
  mutation.

## Pro

Pro is for advanced capability that has substantial local value, higher
operational risk, or proprietary enforcement logic.

- Advanced ransomware attribution and configured process response.
- USB/HID policy, device intelligence, transfer metering, quarantine, and
  reactive unknown-keyboard approval.
- Advanced automation rules and event-driven actions.
- Local Windows Firewall rules for a specific remote IPv4/IPv6 address or
  subnet, with separate inbound/outbound and allow/block choices. Rule status
  is read back from Windows; other firewall policies can affect connections.
- Encrypted-volume create, mount, dismount, recovery, and secure-erasure
  workflows. Personal and Quick Mount use the supplied password, PIM, and
  keyfile to select a standard, outer, or hidden volume automatically. Secure
  Storage and Quick Mount use machine-wide, writable mounts by default;
  Secure Storage also offers explicit read-only mounting. Existing file
  permissions remain unchanged. Automatic or prompted account-permission repair
  is unavailable; an inaccessible container reports an error without changing
  its permissions. Stego video backups can create, attach, restore, and refresh
  encrypted-container snapshots with explicit replacement confirmation; restoring
  a snapshot does not grant new Windows account permissions. Fleet-managed
  containers retain their separate selected-user and group permission checks.
  The service refuses another known mount with the same recorded container
  filename or file identity; different paths with the same filename are
  included. A file-container request is refused when an existing mount's
  recorded container path cannot be verified. This check covers service-known mounts.
- Secure Storage offers explicit encrypted-container copy, copy checking, and
  backed-up file recovery with local file/folder pickers. Normally dismount the
  container before copying its backing file to existing local or network storage.
  Restore checks the selected mounted generation and writes plaintext contents
  to a new folder; legacy recovery requires an explicit choice. These checks do
  not prove remote durability or retention. Requires a matching updated Pro;
  availability starts with a future release containing this paired app change
  (tracked in the private open-work ledger).
  Copy-check results identify the submitted folder and when the app received
  the result using this device's clock. They remain scoped to that check across
  picker changes and panel navigation; they do not track later file changes or
  establish the latest scheduled export. This result state clears on restart.
- Optional Pro Vault cloud backup to your own Proton Drive account (source
  integration; installed and real-account acceptance pending). Setup selects
  whole-Vault contents or child folders, stores the pinned CLI and saved login
  inside the Vault, and enables automatic additive uploads while mounted.
  Dismount stops uploads; remount reuses the saved session. Local deletions do
  not remove remote copies. This is separate from Syncthing and container-file
  export; it is not a two-way cloud drive.
- Personal Vault folder sync through Syncthing. Explicit setup installs a
  verified per-user engine if needed, retains existing sync identities, and
  follows the same container when its drive letter changes. After mounting,
  stopped folders get an automatic rescan; a remaining sync problem opens a
  dialog without dismounting the container. Manually paused folders stay paused.
  One Vault can bind multiple separate, non-overlapping child folders (for
  example `Phone\Camera`, `Phone\Documents`, and `Phone\WhatsApp`); each
  pauses independently without stopping Syncthing or the other folders. Bound
  folders pause before dismount and resume after mount; cold startup waits for
  folder readiness within a bounded deadline. New containers require their
  own setup; account/container bindings survive owner-only policy changes. Shared Vaults are
  excluded; connecting another device still requires Syncthing device pairing.
- Removing a bound folder from Syncthing does not block Vault dismount.
  A missing sync directory, safety marker, or configuration entry opens a
  recovery choice when the Vault mounts or sync is enabled again. Keep it paused,
  or explicitly recreate that folder's sync setup. Recreation preserves existing
  files, uses a fresh sync history, and resumes automatically; that folder must
  be shared with the other device again. Deleted files are not restored.
- Deep cleanup, secure deletion, metadata/privacy-clean operations, and
  evidence-grade receipts where supported.
- Signed evidence-vault export and advanced verification/reporting options.
- Deception and tripwire capabilities such as canaries or honeypots.
- VM/sandbox, backup, recovery, and premium monitoring capabilities.

Some Pro operations are intentionally unavailable without Administrator rights,
supported Windows features, or explicit destructive confirmation.

## Investigator

Investigator is a separate product boundary, not a hidden Pro panel.

- Free may install and launch a signed Investigator artifact only when the
  licence contains the Investigator entitlement.
- The acquisition, analysis, case, evidence, and report workflow is private and
  runs in the separate application.
- A normal Pro entitlement or trial does not imply Investigator access.

## Fleet

Fleet adds organization-managed behavior and server-backed operations:

- device enrollment and managed configuration;
- signed policy distribution and drift reporting;
- remote command approval, dispatch, result, and audit workflows;
- organization roles, device groups, reports, compliance views, and
  integrations;
- centrally managed Vault access for standard and outer+hidden file
  containers, including group-authorized entries and one-request mount roles;
- organization productivity and security reporting where configured.

Local Fleet Vault management uses machine-wide Windows access groups.
Administrators can assign a new private Vault directly to an enabled Windows
user. Editing saved Vault permissions requires an elevated administrator and
the existing per-Vault authorization; mounted Vaults cannot be edited.
Group membership changes remain
restricted to authorized administrators. Seeing a group does not grant access
to its Vaults.

Fleet enrollment is an administrative boundary. The device enrollment card
shows active agent retries with the last reported error, including from another
Windows account; terminal errors still allow explicit enrollment. Retrying does not
confirm a current connection or completed enrollment. The card
displays the last recorded signed Fleet contact when available. It is a
historical device-clock observation, not current link health.

On an enrolled device, the organization's configured productivity collection
can include application names, window titles, URLs/page titles, source-file paths, project/language
metadata, and the interactive username. Built-in ActivityWatch inputs use
aggregate key/click/scroll counts rather than keystroke content and do not
capture screenshots, webcam frames, or clipboard contents. A generic
watcher-data passthrough can carry any fields supplied by an installed watcher,
so administrators must assess their watcher configuration rather than rely on
an absolute no-content claim. There is no per-cycle in-app consent gate; the
deploying organization is responsible for a lawful basis, employee/user notice,
access control, and retention policy.

## Current limits and technical references

Post-quantum cryptography is not a shipped capability in current releases.
Classical public-key trust and external transport/platform dependencies remain,
so roadmap work, source scaffolding, or one migrated component must not be
listed as a product feature. The public status and the evidence required before
any scoped quantum-resistant claim are in
[SECURITY.md](SECURITY.md#cryptography-and-post-quantum-status).

Planned, deferred and partially implemented work is tracked in the
private open-work ledger. Current operational limits that qualify these
capabilities are in [SECURITY.md](SECURITY.md). Deliberate product exclusions are in
[NON-GOALS.md](NON-GOALS.md); source ownership and technical interfaces are in
[ARCHITECTURE.md](ARCHITECTURE.md).
