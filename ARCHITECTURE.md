# Architecture — WinCommander

> How it's built. Code blocks and diagrams welcome. Facts here are derived from the source under
> `src-tauri/` and `src/`; the code is authoritative. The root documentation
> describes the public architecture, product boundary, and security limits.
> It describes the current source (3.7.0, not yet released, plus the changes
> under "After 3.7.0" in [CHANGELOG.md](CHANGELOG.md)), not the latest
> published release (v3.6.9).

> **Reconciliation caveat:** this document was not reconciled feature by feature
> against the 859 commits merged on 2026-11-16; see
> [STATUS.md](STATUS.md#the-2026-11-16-merge-of-dev). The code remains authoritative.

## Overview

WinCommander is a Tauri v2 desktop app: a React/TypeScript frontend in a WebView2 window driving a Rust backend over Tauri IPC. The backend executes Windows operations through PowerShell modules; release builds embed them AES-256-GCM-encrypted and decrypt them in memory per command. The plaintext source of every Free module is in this repository under `src-tauri/commander-free/scripts/`; see [Key decisions & trade-offs](#key-decisions--trade-offs) for what the encryption does and does not protect. Its desktop executables are `wincommander-free.exe` (open-source primary, AGPL) and `wincommander-pro.exe` (paid sidecar, governed by the [WinCommander EULA](https://servalabs.com/eula)), which talk over a Windows named pipe. The normal NSIS setup is machine-wide and includes `wincommander-svc.exe` for SID-owned personal settings and Fleet Vault authorization and mount lifecycle decisions. The service is intended to own more of the endpoint control plane (desired/observed state reconciliation, command execution), but those tasks are idle placeholders today; tracked in the private open-work ledger. A third crate, `wincmd-shared`, defines the pure-data IPC types both link; a fourth crate, `wincmd-search`, is the reusable content-search engine owned in-process by `commander-free`. Two more crates, `fleet-proto` and `fleet-agent-core` (both `AGPL-3.0-or-later` in their `Cargo.toml`), hold the fleet wire-protocol SSOT and the generic fleet-client loop respectively — both are shared with TuxCommander (and, for the wire contract, with the Android agent via a golden-vector conformance fixture), not WinCommander-specific. The user sees one window with every panel; paid rows render locked until a licence/trial entitlement is present.

`wincmd-clip-rules` is the shared, I/O-free content detector. It compiles bounded
rules and returns scored categories, counts and fixed reasons. Matched spans
stay in process and are not serializable. The clipboard watcher keeps personal
and managed rules separate; paid mutation uses a conditional write and verified
read-back. Alert cooldowns never suppress protection of a newly copied value.

```mermaid
flowchart LR
  subgraph window["WebView2 window (one window, every panel)"]
    UI["React UI (src/)<br/>panels, hooks, registries"]
  end

  subgraph binaries["Per-user desktop installation"]
    direction TB
    FREE["wincommander-free.exe<br/>(commander-free, AGPL)<br/>UI · free tier · licence · broker<br/>asInvoker: caller token"]
    PRO["wincommander-pro.exe<br/>(commander-pro, paid)<br/>headless, paid-tier handlers"]
    SVC["wincommander-svc.exe<br/>Machine-wide service<br/>Fleet Vault lifecycle + personal settings"]
  end

  subgraph crates["Linked crates (no side effects)"]
    direction TB
    SHARED["wincmd-shared<br/>IPC types, framing, HMAC"]
    SEARCH["wincmd-search<br/>content search<br/>tantivy BM25 + notify"]
    FILEINDEX["wincmd-fileindex<br/>file name index<br/>NTFS file table + change journal"]
  end

  subgraph ops["Windows operations"]
    PS["PowerShell 5/7<br/>(.enc modules, in-memory)"]
  end

  subgraph endpoints["External (pinned host + DoH)"]
    direction TB
    UPD[("winupdates.servalabs.com<br/>updater + minisign")]
    LIC[("wincommander-licensing<br/>Cloudflare Worker + D1")]
  end

  subgraph storage["Local storage"]
    direction TB
    STORE[("%ProgramData%\\WinCommander\\<br/>settings · PIN hashes · licence · hide flag<br/>(machine-wide)")]
    USTORE[("%LOCALAPPDATA%\\WinCommander\\<br/>logs · search index<br/>(per-user)")]
    PSTORE[("%ProgramData%\\WinCommanderPersonalSettings\\<br/>SID-owned preferences + protected secret envelope")]
  end

  UI -- "Tauri IPC · invoke()" --> FREE
  FREE -- "decrypt + spawn" --> PS
  FREE == "require_paid + named pipe<br/>HMAC-signed frames" ==> PRO
  FREE == "Vault + personal settings requests<br/>authenticated Windows peer" ==> SVC
  SVC -- "authenticated caller SID · revision-checked atomic save" --> PSTORE
  PRO -- "paid PowerShell" --> PS
  PRO -. "signed Notification frames" .-> FREE
  FREE -- "DoH update check" --> UPD
  FREE -- "licence (paid only)" --> LIC
  FREE --> STORE
  FREE --> USTORE
  SHARED -.-> FREE
  SHARED -.-> PRO
  SHARED -.-> SVC
  SEARCH -.-> FREE
```

## Components

The Maintenance frontend separates navigation in
`src/panels/maintenance/workspace/`, analyzer state and views in
`src/panels/maintenance/disk-analyzer/`, and pure chart/selection logic in
`src/lib/diskAnalyzer.ts`, `diskAnalyzerLayout.ts`, and
`maintenanceSelection.ts`. Existing typed hooks remain the operation entry
points; application removal and privacy cleanup retain their existing backends.
`useMaintenanceHistory` stores bounded local display summaries, independently
of authorization and evidence workflows.

The native disk walker skips reparse points and bounds traversal to 128 levels
and two million entries. Progress and partial-result metadata accompany its
process-local scan cache. Large-file threshold queries count all scanned
matches before returning at most 5,000 files. Explorer actions resolve a
current scan identifier and entry identifier in the backend, then validate
the path and reject links; the frontend supplies no executable to launch.
The routine cleaner uses one owner per overlapping target. Deep Cleanup scans
supported application cache locations, displays only populated categories, and
reviews selected targets from its header. The bounded project-artifact command
remains available to CLI clients;
the Maintenance UI does not offer arbitrary folder or drive cleanup. Admission
and mutation recheck plain path components and existing handle-based identity
constraints before deletion. Windows-managed storage cleanup has its own
Maintenance workspace; Windows Spotlight, Legacy Icon Cache and BranchCache
remain among the existing System Cleanup categories with their review and
confirmation flow.

| Component | Responsibility | Location |
| :-- | :-- | :-- |
| Frontend SPA | UI, panel routing, state, IPC wrappers | `src/` (`App.tsx`, `main.tsx`) |
| Startup and live UI state | Commits splash content before native reveal; stalled renderer readiness triggers one automatic document reload before a persistent-failure diagnostic, never a blank-window fallback. Main-window reveals clamp minimum size to the monitor work area and verify maximization on the event loop. Coordinates cached settings hydration, launch probes, panel warming, shared metric snapshots, and a privacy-bounded native trace. See [PERFORMANCE.md](PERFORMANCE.md) for responsiveness behavior and measurement status. | `src/startup.tsx`, `src-tauri/commander-free/src/startup_window.rs`, `src-tauri/commander-free/src/window_placement.rs`, `src/context/AppContext.tsx`, `src/services/startupCoordinator.ts`, `src/events/startup.ts`, `src-tauri/commander-free/src/system_metrics.rs`, `src-tauri/commander-free/src/startup_trace.rs` |
| External alert window | A dedicated transparent, borderless Tauri WebView renders the branded alert stack outside the main shell. The main-window bridge selects the monitor under the cursor (then the app/primary monitor), clamps the physical window to that monitor's DPI-aware work area, and positions it at the bottom-right without covering the taskbar. The alert WebView owns stacking, deduplication, timeout, dismissal, pointer passthrough while hidden, and light/dark rendering. | `src/components/ExternalNotificationBridge.tsx`, `src/components/CustomNotificationWindow.tsx`, `src/lib/notificationWindowPosition.ts`, `src-tauri/commander-free/src/native_notify.rs`, `src-tauri/commander-free/capabilities/notification-alerts.json` |
| Panel manifest | Single source of truth for panels: routing, sidebar order (`order`), nav groups (`NAV_GROUP_ORDER`), polling and prefetch. | `src/types/panels.ts` |
| Visibility resolver | UI placement contract: density, threat persona, capability bundles, dependencies, and cover unlock; one toggle gate shared by panels, search, Needs Attention, Fix All, drift repair, Auto Heal and the scores | `src/lib/visibility.ts`, `src/hooks/useVisibility.ts`, `src/lib/personaMigration.ts`, `src/lib/panelSurfaces.ts`, `src/lib/toggleAudience.ts`, `src/lib/toggleScore.ts` |
| In-app guide and onboarding tour | One content SSOT (`GuideTopic[]`) drives the spotlight tour (highlights `data-tour` anchors). The Setup Wizard, the help-center article system and the per-panel contextual "?" are gone; the title-bar "?" starts the contextual tour. `GuideHost` (mounted in `App.tsx`) auto-starts the full onboarding tour while `app.firstRunComplete` is not true (mandatory until completed once) and listens for the `start-tour` window event. Pure tour ordering is in `lib/tour.ts`. | `src/content/guide/`, `src/components/guide/`, `src/hooks/useTour.ts`, `src/lib/tour.ts` |
| Toggle registries | Declarative toggle/feature defs with tier + risk flags | `src/registry/*.toggles.ts`, `src/registry/features.ts`, `src/types/toggles.ts` |
| IPC wrapper layer | Typed `invoke()` calls + command dispatch | `src/hooks/useBackend.ts` |
| Entitlement (UI) | UI-only licence gating (`hasPaid`) | `src/hooks/useEntitlements.ts`, `LockedToggle.tsx`, `TierGate.tsx` |
| Free binary entry | Tauri builder, tray, hotkeys, window, command registration | `src-tauri/commander-free/src/lib.rs`, `main.rs` |
| Identity helpers | `app_display_name`, `app_display_name_with_edition`, `scheduled_task_launch_name`, `hidden_marker_suffix`, `hide_flag_path`, `firewall_rule_name` — single chokepoint so P4 can flip identity in one place | `src-tauri/commander-free/src/paths.rs` |
| Backend dispatcher | AES decrypt, data-driven tier registry (`COMMAND_REGISTRY`) with match fallback, module gate, PS dispatch, settings sync | `src-tauri/commander-free/src/backend.rs` |
| Service changes | Existing service controls share an ordered dependency plan. Administrator-owned, machine-bound plan identifiers expire after ten minutes and are consumed once under a writer lock. Execution revalidates the plan, saves a snapshot, checks each step and stops on failure. Snapshots distinguish service configuration from running state; drivers remain outside mutation scope. | `src/hooks/useServiceChanges.tsx`, `src-tauri/commander-free/scripts/modules/tweaks/service-plan.ps1`, `service-execution.ps1`, `service-snapshots.ps1`, `service-store.ps1` |
| App-data store | Per-section at-rest encrypted persistence; `load`/`save`/`load_profile`/`save_profile`; current `enc:v2:` + base64(nonce∥ciphertext), Argon2id KDF, AES-256-GCM and authenticated storage context; legacy `enc:v1:` remains read-only compatible and upgrades on the next save; per-install `.install.material` | `src-tauri/commander-free/src/datastore.rs` |
| Settings engine | `ideal`/`current` model, drift, patch, locked paths; `load_profile_section`/`save_profile_section` seams (P1 wires them) | `src-tauri/commander-free/src/settings.rs` |
| Personal settings service | Ordinary preferences are independent of Windows password-derived keys. The authenticated pipe token selects the owner; a revision-checked atomic record contains preferences and a separately AES-GCM-protected secret envelope using the existing profile key. Machine policy/PIN settings remain outside this record. See [security boundaries](SECURITY.md). | `src-tauri/commander-free/src/personal_settings.rs`, `src-tauri/commander-svc/src/personal_settings.rs`, `src-tauri/wincmd-shared/src/personal_settings.rs` |
| Quick Mount preferences | Explicit picker/save reads reload persisted personal settings under the native writer gate. Saved letters reserve preferences across pickers; deleting one shortcut releases only its preference after persisted and Windows readback. Latest-state edits, revision checks, and synchronous operation guards reject duplicate allocation and preserve concurrent changes. The per-user Explorer preference changes only on an explicit toggle. Automatic and manual opening require desktop readiness and a fresh service receipt for the exact mounting account, session, logon and native instance; the receipt extension is opt-in for installed-reader compatibility. | `src/components/RightSidebar.tsx`, `src/hooks/useQuickMountExplorerPreference.ts`, `src/lib/quickMountObservation.ts`, `src/hooks/useVaultDriveLetters.ts`, `src/lib/quickMountSlots.ts`, `src-tauri/commander-free/src/settings.rs`, `src-tauri/commander-free/src/vault_inventory.rs` |
| Vault policy rollback recovery | Failed edits retain the previous revision and draft. Recovery verifies protected persisted state, file identity, original permissions and group membership; refresh retries verification without replaying a save or changing permissions. Unconfirmed commits or restoration stay blocked. Unavailable policy reads never masquerade as deletion. | `src-tauri/commander-svc/src/vault_access.rs`, `src-tauri/commander-svc/src/pipe.rs`, `src/panels/fleet/VaultAccessTab.tsx` |
| Explorer metadata scrub feedback | The headless paid scrub runs before the main-instance guard and preserves originals. A bounded notification-only host reuses the bottom-right renderer without starting main-window features. Completed, partial and failed outcomes use verified counts and value-free summaries; absent or unverified notification preferences suppress display. | `src-tauri/commander-free/src/context_menu_scrub.rs`, `src-tauri/commander-free/src/context_scrub_outcome.rs`, `src-tauri/commander-free/src/context_scrub_notification.rs`, `src-tauri/commander-free/src/native_notify.rs` |
| Personal Vault Sync setup | Existing dialog and form components provide responsive labeled fields, selected-Vault context, wrapped errors/actions, and Radix focus restoration. Busy operations retain existing close protection. Mount receipts, folder validation, loopback setup URLs, per-folder recovery, and backend-confirmed success remain authoritative. | `src/components/shared/PersonalVaultSyncDialog.tsx`, `src/components/shared/PersonalVaultSyncDialog.css`, `src/components/ui/bp.tsx` |
| Licence layer | Ed25519 JWT verify, device binding, trial, grace, entitlement | `src-tauri/commander-free/src/license.rs` |
| Pro broker | Spawn Pro, handshake, signed dispatch, notifications | `src-tauri/commander-free/src/sidecar.rs` |
| Vault recovery and development startup | An authenticated owner can dismount their private Vault across sign-ins; browsing remains bound to its original logon. Cleanup verifies native identity, Syncthing pause, exact owned aliases and durable retirement. Current shared-machine policy members may dismount without administrator membership; another account's private Vault remains denied. A stopped private Syncthing profile can recover only Windows-denied TCP endpoints, preserving identity, folders, bindings and loopback GUI access. Development startup selects a preserved frontend when mounts exist or state is uncertain; service replacement and desktop cleanup remain blocked until safe. | `src-tauri/commander-svc/src/vault_mount.rs`, `src-tauri/commander-svc/src/vault_logon_links.rs`, `tools/dev-server.ts`, `tools/dev-vault-state.ps1`, `tools/kill-dev.ps1` |
| Endpoint management integration | Endpoint responsibilities are split between session-bound and service-owned components. `commander-svc` (LocalSystem) owns selected machine functions, a durable signed-policy store and optional Fleet reachability (`fleet_transport.rs`, which never polls commands or acts on silence). Its `reconciler` and `command_worker` tasks are idle placeholders, so drift repair and command execution still run in the session-bound app (`useAutoHeal`, Pro sidecar). Managed settings with a mapped enable/disable command have a probe-and-reapply path; coverage and evidence freshness vary by control. See [SECURITY.md](SECURITY.md) for the operational limits and the private open-work ledger for the unfinished service ownership. | `src-tauri/commander-svc/`, `src-tauri/commander-free/src/settings.rs`, `src/hooks/useAutoHeal.ts` |
| Fleet Vault service | Service-owned authorization, policy, and mount lifecycle. Apply/mount/unmount share one policy generation; durable recovery failures are scoped per entry; boot cleanup dismounts by internal slot in SYSTEM context; and private cleanup requires the recorded owner while shared machine cleanup requires current policy authorization. Across sign-ins, owner recovery verifies the native mount identity and clears the old logon's exact encrypted drive mapping before retiring its record. Drive-letter repair also checks ended logons; retained login tokens alone do not establish a live desktop session. Client mutations use unique request IDs and verb-specific deadlines; owner-policy saves use the 90-second mutation deadline. Interrupted saves remain outcome-unknown and use bounded, read-only revision/intent confirmation without replay. An uncertain removal requires a terminal save receipt; caller visibility alone cannot confirm revocation. Letter cleanup holds the broker operation and personal-settings writer gates and requires a durable caller/session-owned record, absent native slot, exact alias identity, and repeated native readback; saved or duplicate shortcuts, protected letters, foreign mappings, and unresolved recovery remain reserved. The renderer receives caller-authorized edit projections and bounded operation outcomes. Errors and operation diagnostics omit protected paths, passwords, sensitive identities, and ACLs. | `src-tauri/commander-svc/`, `src-tauri/commander-free/src/svc_client.rs`, `src-tauri/commander-free/src/vault_access.rs`, `src/hooks/useVaultAccess.ts` |
| Pro installer | Pinned-host download, SHA-256 verify, atomic install | `src-tauri/commander-free/src/pro_install.rs` |
| Shared IPC types | Envelope/Hello/Request/Response, framing, HMAC helpers | `src-tauri/wincmd-shared/src/lib.rs` |
| Fleet wire-protocol SSOT (`fleet-proto`) | Pure-data crate: fleet wire types (`ConfigEpoch`, `SignedCommand`, `ResolvedPolicy`, `ArgusSignal`, …) plus the canonical signing preimage builders (`epoch_preimage`, `canonical_command_bytes`, `policy_preimage`) and `verify_signature_b64`. Byte layout is pinned by frozen golden-vector tests — any change requires a coordinated deploy of every consumer (the Fleet service, WinCommander, TuxCommander) plus re-signing outstanding epochs. `ts-codegen` feature (optional, build-only) drives the ts-rs → `bindings/fleet.ts` export; disabled by default so no production binary links `ts-rs`. Remote actions reference a `catalog_id`, not the Pro handler name. | `src-tauri/fleet-proto/` |
| Fleet agent client (`fleet-agent-core`) | Generic fleet-client loop shared by every ServaLabs product's fleet agent (WinCommander Pro, TuxCommander): enroll → HMAC-authenticated check-in → ed25519 command verify → dispatch, plus dead-man accounting. Ships as a `types`/`transport` feature split: `types` (default-features off) re-exports `fleet-proto` and the pure `verify::verify_command`/`dispatch::process_checkin` path with **zero `reqwest`/`tokio`** in the dependency closure, so a binary can verify a signed command locally without linking any transport code. Today only `commander-svc` depends on this crate (features `types` and `required-hybrid-tls`); `commander-free` does not; `transport` (default) adds the background enroll/check-in HTTP loop, exponential-backoff-with-jitter, and optional SPKI TLS pinning. After 3.7.0, `spawn_fleet_client` built with `required-hybrid-tls` uses the hybrid-only client (TLS 1.3, `X25519MLKEM768` only, HTTPS only, no redirects) and does not start the loop if that client cannot be built; without the feature it is unchanged. Platforms implement the `FleetActions` trait (`raise_posture`/`duress_seal`/`duress_wipe`/`all_clear`/`dead_man_miss`/`record_trigger_source`) and a `SecretStore` for the check-in secret; the five destruction/trigger gates stay platform-owned — this crate only requests actions through the same authenticated path as any other trigger source. | `src-tauri/fleet-agent-core/src/{lib,config,state,verify,dispatch,transport,pinning,util}.rs` |
| Fleet alert fan-in | One signed SystemState leaf (`security.requireAllDeviceAlertsInFleet`) is the master policy. Device producers resolve `master OR local preference`, normalize to a closed PII-free alert schema, queue through the paid component, and batch into the authenticated check-in. Clipboard Guard uses stable event IDs so Free-to-Pro retries are idempotent. | `commander-free/src/{settings,net_traffic_alert,fleet_agent,paste_monitor}.rs` |
| Pro sidecar | Headless paid-command handlers and watchers, built from a separate private repository; dispatched by `feature_id`. Its source is not part of this repository; see [OPEN_CORE.md](OPEN_CORE.md) and [FEATURES.md](FEATURES.md#pro). | Private repository |
| Shared services | One `WH_KEYBOARD_LL` hook + one `notify` watcher per root, fan-out | `src-tauri/commander-free/src/services/` |
| File-name index (`wincmd-fileindex`, hosted by `commander-svc`) | Reads each eligible volume's NTFS file table once into a compact in-memory table and answers ranked name queries by a parallel scan. Change-journal records append rows, mark rows dead and forward a renamed folder's row; each touched name is confirmed against the disk. The journal is only read, never created. The service decides eligibility (fixed, NTFS, not private per `wincmd-volume`, bound to the volume identity) and removes other users' profile folders and results whose parent folder the caller cannot list (an impersonated open as the caller, `file_index_host_access.rs`, through the engine's `FolderGate`) for callers who are not elevated administrators, inside the engine before paging. Verb `svc.file_index.search` (`InteractiveSession`); wire types in `wincmd-shared/src/file_index.rs`; the reply has no match count. The desktop command `search_files` applies the public-search row policy and refill exactly as the Everything path does. | `src-tauri/wincmd-fileindex/`, `src-tauri/commander-svc/src/file_index_host*.rs`, `src-tauri/commander-free/src/backend/file_index_search*.rs`, `src/lib/fileIndexSearch.ts` |
| Content-search engine (`wincmd-search`) | Schema v8 Tantivy index: the full text is indexed, only a 64 KB preview is stored, and a schema change rebuilds once. All content indexes (ordinary plus private volumes) share one on-disk budget, 2 GiB by default (minimum 512 MiB, no maximum; free disk space is the only hard blocker: a reserve of the larger of 5 GiB and 5 percent of the volume): new files stop at the cap less a flush reserve of about 2 percent, the user is asked at every cap hit (keep, raise by 3 GiB, choose folders), merges that would not fit are not started (only a mostly-deleted segment may briefly pass the cap to reclaim space), an index found over budget at open is rebuilt, and new files are indexed best-first (first roots, recent, small, documents) up to per-root and total document ceilings. Ordinary folders use a start-up reconcile (unchanged files skipped, removed files' documents deleted) and a watcher in the per-user host index; superseded segment files are collected after the reader reloads, and unreferenced ones are removed at open under the writer lock; private folders use incremental reconciliation and short-lived readers/writers inside each mounted volume. Restricted APIs intersect query scope with current configured roots and apply a native path policy; an empty allowed-root set denies all results and previews. Read-only private opens neither create files nor migrate schema. Ordinary shared readers retain metadata locking. | `src-tauri/wincmd-search/` |
| File-search IPC (Free) | `file_search` routes ordinary/private shards and publishes an ordinary-only scope manifest. `content_privacy_status` exposes a mount generation for frontend response validation. Settings retain native stable-volume bindings; private job/index handles are short-lived. Everything rows require a currently verified ordinary path; unverified aggregate totals are unavailable. Native volume inspection and the dismount operation gate live in `wincmd-volume`. Search handoff is memory-only; private paths are excluded from persistent frecency. | `src-tauri/commander-free/src/file_search/`, `src-tauri/wincmd-volume/`, `src-tauri/commander-free/src/backend.rs` |
| Basic USB timeline (Free) | Neutral WMI attach/detach history, optional local notification, and read-only mounted-volume discovery. It performs no attack classification, timing analysis, trust scoring, transfer intelligence, or device enforcement. | `src-tauri/commander-free/src/usb_guard.rs` |
| USB Guard bridge (Free UI + paid IPC) | Typed `require_paid` wrappers and UI for Pro-owned transfer metering, low-confidence HID timing alerts, trust/policy, reactive isolation, and unknown-keyboard approval. Positive approval is sent one click at a time; the WebView never receives a raw PnP InstanceId for the decision. Expiry-safe stop calls remain available after entitlement loss. | `src-tauri/commander-free/src/usb_guard.rs`; `src/hooks/usbHidApprovalIpc.ts`; `src/context/UsbHidApprovalContext.tsx`; `src/components/shared/UsbHidApprovalDialog.tsx` |
| Monitor Operations Center | One bounded, content-free device snapshot combines local monitor status with the authenticated Pro monitor inventory. It reports running/alert/degraded/stale/unavailable/locked state, recent and active counts, cadence, and generic error codes; it never forwards raw event payloads, paths, usernames, processes, or peers. A local status probe has a five-second deadline and the Pro inventory has a ten-second deadline; timed-out checks become unavailable rather than delaying the whole view. Stateful Pro lifecycle/history/config calls require the durable Fleet-agent session so status and collector state remain co-located; an unavailable agent is reported explicitly, never replaced with a non-authoritative pool worker. | `src-tauri/commander-free/src/monitoring*.rs`, `src-tauri/commander-free/src/sidecar.rs` |
| Storage capability probe (Free, read-only) | `probe_drive_capabilities` Tauri command: for each fixed `\\.\PhysicalDriveN`, detects which hardware secure-erase paths the drive advertises (ATA Security/Sanitize, NVMe Sanitize/Format crypto-erase) and blocking state (USB bridge, ATA security-frozen). Opens the device handle with `GENERIC_READ` only (no `GENERIC_WRITE`) and issues only `IOCTL_STORAGE_QUERY_PROPERTY` and ATA IDENTIFY DEVICE (0xEC, DATA_IN) — no destructive opcode is ever assembled. Byte-offset parsing (NVMe Identify Controller OACS/SANICAP, ATA IDENTIFY words 59/82/128) is pulled into pure functions, unit-tested against fixture buffers with no hardware; a short/truncated buffer reports "nothing supported" rather than panicking. DETECTION ONLY; no erase feature is built on it in this repository; ground truth it encodes is that hardware secure-erase is not universal (WinPE-only on a live Windows install) and crypto-erase is the only drive-agnostic guarantee. | `src-tauri/commander-free/src/storage_probe.rs` |
| USB selective + full destruct pipeline (F6 extension) | Reboot-to-USB wipe environment (SystemRescue-based) that always destroys encryption keys first (LUKS keyslots / BitLocker FVE metadata / VeraCrypt headers — keys-before-bulk, power-loss-safe), then runs a firmware sanitize ladder (NVMe/ATA) with exact/degraded confidence grading, then verifies and signs a per-device wipe result. Supports selective (named containers/disks, OS stays bootable) and full wipe modes, gated by a device-bound Ed25519 token. Ships as a signed Pro artifact, not a buildable path in this repo. | Free-side triggers: `wincmd-shared/src/wipe_auth.rs`, `reboot_usb.rs` |
| VeraCrypt system-encryption handoff | Free PowerShell performs a read-only fail-closed preflight; the paid Pro sidecar repeats it before launching the installed IDRIX-signed `VeraCrypt.exe` with no arguments. No password crosses IPC and no bootloader operation is automated; system encryption remains in VeraCrypt’s user-directed `System > Encrypt System Partition/Drive` flow. | `vault/volumes.ps1` (Free side) |
| Bluetooth machine policy (Free) | Administrator-confirmed requests use the authenticated SYSTEM-service pipe and a fixed Windows policy provider. Protected ownership records and fresh Config/Result read-back gate changes; unsupported/managed systems refuse mutation. The dashboard observes policy automatically. No adapter operations or background enforcement worker are used. | `src/hooks/useBluetoothControl.ts`, `src-tauri/commander-free/src/bluetooth_control.rs`, `src-tauri/commander-svc/src/bluetooth_control.rs`, `src-tauri/runtime-support/bluetooth_control.rs` |
| VPN kill-switch (Free) | Polls Tailscale (`tailscale.exe ip`) + ProtonVPN (`netsh interface`); fires the existing internet kill switch on a genuine UP→DOWN transition; re-armed on startup | `src-tauri/commander-free/src/vpn_kill_switch.rs` |
| Canary tokens (Free) | TCP beacon listener + `.docx`/`.url` artifact generators; 60s per-token debounce, 50-hit ring; a paid extension adds HTTP canary deployment; DNS canaries are not planned | `src-tauri/commander-free/src/canary_tokens.rs` |
| GPO / managed policy (Free) | Reads `HKLM\SOFTWARE\Policies\ServaLabs\WinCommander` and, below it in precedence, `HKLM\SOFTWARE\ServaLabs\WinCommander\FleetPolicy` (3.7.0; windows-sys, read-only). `get_managed_policy` and `get_policy_lock` commands; `--policy-report` prints the result. Hook `useManagedPolicy` + `LOCK_MAP` + `isToggleLocked`; `ToggleSection` renders policy-locked toggles disabled, and backend writers refuse locked values. ADMX and en-US ADML templates are in `resources/gpo/` | `src-tauri/commander-free/src/gpo_policy.rs`, `gpo_policy/`, `rollout_policy.rs`, `rollout_admin.rs`, `src/hooks/useManagedPolicy.ts` |
| AD rollout and network policy (3.7.0) | `--provision` is the unattended update, Pro install, licence and enrolment pass. The service applies `EnforcedBlocklists` (hosts file) and `EnforcedPortBlocks` (firewall rules) with nobody signed in. | `src-tauri/commander-free/src/rollout_provision/`, `src-tauri/wincmd-rollout/`, `src-tauri/wincmd-netpolicy/`, `src-tauri/commander-svc/src/network_enforcer.rs` |
| evidence.vault (Investigator workflow) | `export_evidence_vault` / `export_evidence_affidavit` / TPM-key deletion require Investigator mode; `verify_evidence_vault` remains ungated so any holder can validate a bundle. The workflow is not part of the main Privacy UI. | `src-tauri/commander-free/src/evidence_vault.rs` |
| Session Assurance (Free wrappers + UI) | 5 Free wrappers for start/stop/status/score/alerts (start/stop call `require_paid`; the rest dispatch through the paid sidecar, which enforces entitlement); `SessionAssuranceSection.tsx` — enrollment fields plus the monitor start/stop switch (no consent checkbox in this panel) | `src-tauri/commander-free/src/session_assurance.rs`, `src/panels/privacy/SessionAssuranceSection.tsx` |
| Argus — App-usage / idle (Free wrappers + UI) | Free wrappers `argus_app_usage_start/stop/status/recent` (`require_paid`); `ArgusAppUsageSection.tsx` (entitlement + disclosed enrollment-based reporting, start/stop, recent-windows view, aggregate-only). Toggle `argus-app-usage` (tier:paid, proOnly, cleanupScoreCategory:"surveillance"). Collectors retain the active monitoring identity; Fleet reporting requires current enrollment and the signed reporting settings. | `src-tauri/commander-free/src/argus.rs`, `src/panels/privacy/ArgusAppUsageSection.tsx`, `src/registry/argus.toggles.ts` |
| Argus — DLP / Tamper / Print (Free wrappers + UI) | Free wrappers for three collectors (`require_paid`); toggles `argus-dlp` / `argus-tamper` / `argus-print-usb` (tier:paid, proOnly); UI sections `ArgusDlpSection.tsx` / `ArgusTamperSection.tsx` / `ArgusPrintUsbSection.tsx`. Pro→Free evidence bridge over the `argus-evidence` notification channel: Pro sends `{ source, severity, summary, detail? }`; Free's sidecar reader calls `evidence::evidence_record` — best-effort, never drops the frontend event. PRIVACY INVARIANT: window titles / exe paths / URLs / filenames / printer / document / user names never leave the device; only aggregate scalars reach the fleet. | `src-tauri/commander-free/src/argus.rs`, `src/panels/privacy/Argus{Dlp,Tamper,PrintUsb}Section.tsx`, `src/registry/argus.toggles.ts` |
| ArgusSignal fleet channel | Unified aggregate-only `ArgusSignal` wire struct with no names/paths, carried in the body-bound-HMAC check-in. Disclosure-version mismatch is retained as reported state and surfaced by read-time coverage; it is not a 403 ingest gate. Server-side storage and the paid component's enqueue/drain path are private and not documented here. | `src-tauri/fleet-proto/src/lib.rs` |
| Fleet in-app onboarding | The device enrollment card stores the Fleet connection settings. Fleet connection changes check the signed Fleet service entitlement and delegate agent operations to the Pro sidecar. For managed Privacy Shield, the protected service verifies signed policy before managed changes. Connection, policy delivery, and fresh device-observed application are distinct states. | `src-tauri/commander-free/src/fleet_agent.rs`, `src/panels/fleet/FleetConnectView.tsx` |
| Startup auth | Calculator PIN gate: PIN hashing (**Argon2id keyed by the per-machine `device_hash`**, constant-time compare via `subtle`), three-mode verify (real/decoy/destroy/open/wrong), Tauri window-resize commands (`enter_calculator_mode` → 402×660 logical pixels, "Calculator"; `exit_calculator_mode` → 1200×800 "WinCommander"). Gate engages only when a **Real PIN** is set and `startupPin.enabled !== false`; `lib.rs::set_calculator_taskbar_identity` sets a "Calculator" AppUserModelID before first paint so the taskbar hover matches | `src-tauri/commander-free/src/startup_auth.rs` |
| Calculator gate UI | Pixel-accurate Windows 11 Calculator clone; reducer state machine; on `=` calls `verify_startup_pin` and routes to auth mode | `src/components/startup/CalculatorGate.tsx`, `CalculatorGate.css` |
| Auth mode context | `AuthMode = "real" \| "decoy"` React context; `AppContext` returns `null` for `appSettings` when `mode === "decoy"`. A backend guard (`set_decoy_mode` → `DECOY_MODE`) also makes `write_settings_internal` — the single choke point every settings writer funnels through — **refuse all writes** in decoy, so even a direct/programmatic call can't persist over the real config | `src/context/AuthModeContext.tsx`, `settings.rs` |
| Feature modules | Monitors, network defense, Lockdown Words, dead-man's switch, disk/metrics | `src-tauri/commander-free/src/*.rs` |
| Hosts protection | The existing PowerShell dispatcher composes bundled lists, hosts verification, an administrator-owned single-use undo receipt beside the hosts file, and fixed-destination connection diagnostics. Mutations share a named mutex, atomically replace the file while retaining its ACL, and verify independent readback. Undo replaces only the recorded managed section after checking it still matches; unrelated entries are preserved. Status reads never apply updated lists. | `src-tauri/commander-free/scripts/modules/network/hosts.ps1`, `src-tauri/commander-free/scripts/modules/network/hosts-state.ps1`, `src-tauri/commander-free/scripts/modules/network/hosts-verification.ps1`, `src-tauri/commander-free/scripts/modules/network/connection-check.ps1`, `src/panels/network/ConnectionCheckCard.tsx` |
| Investigator product | Free exposes only an `advanced`-licence-gated installer/launcher. It verifies a Tauri/Minisign manifest with the existing WinCommander updater public key, then checks the host-pinned app/sidecar hashes before an air-gapped launch. The workflow UI, WebView2 PDF host, and authenticated Pro-sidecar client live in the standalone private app; forensic logic remains in the private engine crate | Free `src-tauri/commander-free/src/investigator_install.rs`, `src/hooks/useInvestigatorInstall.ts`; the Investigator application is private |
| PowerShell modules | The actual Windows operations. Release builds bundle AES-256-GCM `.enc` blobs (generated, gitignored); debug builds embed the plaintext `.ps1` sources directly. | `src-tauri/commander-free/scripts/**` (`.ps1` sources; `.enc` generated by `bun run encrypt-backend`) |

## Executable open-core model

The Auto Start switch reads actual enabled, owned automatic Windows routes,
not merely the saved preference or the health of the separate manual elevation
launcher. Repair validates one sign-in trigger, no restart/repetition/catch-up
policy, and no automatic triggers on the manual launcher. The installed sign-in task runs
directly at the signed-in account's highest available privilege level: elevated
for administrators, normal for standard users. Background launches never request
UAC or a second elevation handoff. Machine installations store
`app.startSilentlyAtSignIn` in the shared settings partition: ON keeps sign-in
launches hidden; OFF reveals the ready interface maximized within the work area.
Old personal overlays cannot override this choice, and changing it requires an
elevated process. PIN and hide policies continue to apply.
A duplicate logon launch does not reveal or replace an existing window.
Portable/development startup tasks retain normal privileges. A foreground launch
by a split-token administrator focuses a verified elevated desktop when one is
already running. Otherwise it requests Windows elevation directly: UAC
consent for a split-token administrator, the administrator-credential prompt
for a standard account (only when no instance is running, since the copy then
runs as another account). Nothing is asked when UAC is off, the process is
already elevated, or policy auto-denies standard requests. Declining or a
failed request keeps the current session and is not repeated. If the new
copy's token cannot be read, a copy still alive after a short grace period is
trusted. Calculator PIN, helper, and background launches retain their existing
startup rules.
Native startup runs the integrity check once on a background thread. Autostart
IPC operations use blocking workers rather than the window event thread; the
renderer does not launch a duplicate startup repair.
Both manual setup and in-app updates preserve an explicit startup OFF choice.
Upgrade migration removes owned legacy Run/RunOnce entries (including the
historical `WinCommander Pro` value), Startup shortcuts, and exact owned
automatic tasks that were incorrectly created without their background marker.
Those repaired tasks are recreated with `--autostart`, so they cannot be
mistaken for an interactive elevated launch at sign-in. Migration uses each
Windows account's profile, including expandable registry values and
both historical per-user install directories. Loaded profiles are repaired during
setup; inaccessible profiles defer their registry cleanup to their next launch.
The canonical launcher reconciler owns startup task migration so a later general
task migration cannot recreate a retired launcher.

| Scheduled task | Purpose | Scope |
| --- | --- | --- |
| `\WinCommander\WinCommander Sign-in Startup` | Sign-in startup using the shared silent preference | One all-user logon trigger; highest available token in the signed-in session |
| `\WinCommander\WinCommander Administrator Launcher` | Installer-owned administrator task retained for compatibility | No automatic trigger; current interactive administrator session |
| `\WinCommander\WinCommander Cleanup <nn> <category> <owner hash>` | Scheduled personal cleanup | Exact owning Windows account |
| `\WinCommander\WinCommander Cleanup <nn> <category>` | Scheduled machine cleanup | SYSTEM |
| `\WinCommander\WinCommander Shell Priority` | Apply configured desktop-shell priority | Machine logon helper |

Task migration checks the executable/action identity before changing or removing
an existing task. Similar names alone do not prove that a task belongs to this
installation. Task Scheduler names are not a security or concealment boundary.
On Windows, a failed installer launch leaves the desktop's resources and tray
available for retry. The updater exits only after Windows accepts the installer
launch; this does not by itself establish that installation completed.
WebView2 renderer exit invalidates the main window's readiness before any later
tray reveal. An unlocked document gets one generation-checked reload within the
existing recovery budget, preserving whether it was open or hidden. Browser
process failure, a locked session, exhausted recovery, or failed recovery keeps
the empty window hidden and provides native restart guidance when opened. These
paths are exercised by `tools/test-renderer-recovery.ps1` using an isolated
WebView profile and actual rendered-pixel checks.

Early open requests remain queued until the startup content has painted.

The Pro updater holds a machine-wide maintenance reservation while replacing
the shared component. Desktop and service brokers pause new calls, active
requests drain, and only processes verified against the target executable are
stopped. Replacement retains the previous image on failure. Because Windows'
NSIS updater exits the desktop, the combined update flow persists a bounded
continuation request before handoff and rechecks entitlement, elevation and
the compatible published Pro release after restart. The saved request does
not grant installation authority or contain credentials.

- **`wincommander-free.exe`** — the general desktop UI, all `free`-tier backend, encrypted free PowerShell modules, the licence/entitlement layer, Privacy Shield orchestration, and the broker that spawns the Pro sidecar. Its `asInvoker` manifest always inherits the signed-in user's token; machine-wide operations must request their own explicit administrator approval. Its explicit `commands` / `audit` / `run` / `help` verbs reuse the same executable for one-shot JSON automation. Backend calls use a windowless Tauri context; native calls use an invisible `cli-runtime.html` WebView bound to the production invoke handler, never the React dashboard, tray, hotkeys, ambient monitors, autostart, or updater loop. The CLI preserves dispatcher enforcement, exact risk-confirmation tokens and mutating/destructive cross-process serialization; risk classification is bound to the `authz::DESTRUCTIVE_COMMANDS` registry rather than command names alone. The generated catalog owns command counts and the automation contract. It does not embed the Investigator workflow.
- **`wincommander-pro.exe`** — headless, no UI of its own; built from a separate private repository and started on demand by Free. It contains the `paid`-tier handlers, dispatched by `feature_id`, and the behavioural monitors and deep-clean/secure-erase/encrypted-volume engines described at capability level in [FEATURES.md](FEATURES.md#pro). It pushes signed `Notification` frames to Free over the pipe; the Free-side wrappers are thin `require_paid` + `dispatch_paid_command` stubs. Its internal structure is not documented publicly.
- **`wincommander-investigator.exe`** — a separate private Tauri application downloaded only for verified licences carrying the literal `advanced` entitlement. It owns the case workflow UI and PDF renderer, and calls a version-matched `wincommander-pro.exe` through the authenticated named-pipe protocol.
- **`wci-verify.exe`** — an independently distributable CLI verifier for case bundles, delivery receipts, and detached report-integrity signatures.

  The paid sidecar's internal module layout is private and intentionally not documented here; user-visible paid capabilities are listed in [FEATURES.md](FEATURES.md#pro).

  **BCU/Appx/Teams debloat and Packages & Apps run in Free. Lockdown Words remains in the Free binary's process** (local keyboard-hook watcher), paid-gated but not in the Pro sidecar. The Pro crate was split out of this workspace and is built from a separate private repository.
- **`wincmd-shared`** — pure data, no side effects; defines the wire format both binaries link. A byte-identical copy lives in the Pro repo so it builds standalone.
- **`wincmd-search`** — AGPL reusable content-search engine; `commander-free` owns it in-process. It extracts supported text and office formats into a keyword index, applies an enforced folder scope, parses supported query filters before Tantivy, and reuses a reader for queries. The current scope of search capabilities is in [FEATURES.md](FEATURES.md).

The workspace (`src-tauri/Cargo.toml`) builds `commander-free`, `commander-svc` (the SYSTEM service), `commander-context-shred` and `commander-calculator-launcher` (small helper executables), `clipboard-guard-helper`, `wincmd-shared`, `wincmd-search`, `wincmd-volume`, `wincmd-service-auth`, `wincmd-clip-rules` (shared clipboard detector), `wincmd-filetype` (the Share Safely file-type table, shared with the Pro cleaner), `wincmd-fileindex` (file-name index hosted by the service), `wincmd-rollout` (AD rollout contract and policy merge rule), `wincmd-netpolicy` (rules for policy-enforced hosts and firewall blocks), `fleet-proto`, `fleet-agent-core`, `wci-verify` (a standalone legacy bundle-signature verification utility, AGPL-3.0; see `src-tauri/wci-verify/README.md`) and `wincmd-pq-experiment` (opt-in post-quantum rehearsal tooling, not enabled in releases; tracked in the private open-work ledger). Workspace profiles are shared at the root; their performance rationale and public verification status are documented in [PERFORMANCE.md](PERFORMANCE.md).

### Tier & risk model

Every toggle/feature carries a `tier` (`free`/`paid`) plus four orthogonal operational booleans that drive UX, not placement: `needsAdmin`, `irreversible`, `reducesSecurity`, `proOnly` (`src/types/toggles.ts`). CI invariants (`bun run lint:tiers`, `tools/check-tier-invariants.ts`) enforce rules such as `irreversible ⇒ needsAdmin` and `tier === "free" ⇒ !proOnly` — Free does not ship destructive, security-reducing or monitoring operations; those run only in the separately licensed Pro component. The backend's `get_command_tier` (`backend.rs`) is the runtime enforcement that mirrors these classifications; unknown commands default to `free`. `get_command_tier` checks a data-driven `COMMAND_REGISTRY` (`OnceLock<Mutex<Vec<CommandEntry>>>`) first, then falls back to the exhaustive `match`; P1–P3 register new commands via `backend::register_commands()` without touching the match.

### Visibility & capability model

The UI redesign moved visibility from five overlapping axes to one resolver. `Visibility` descriptors (`src/lib/visibility.ts`) read:

- `minDensity`: `guided` or `expert`; default is visible to Guided.
- `capability`: OR-set of user-selected bundles (`essentials`, `privacy`, `network`, `monitoring`, `safeguards`).
- `dependency`: optional installed-engine requirement, normalized through dependency status.
- `cover`: `deniable` entries stay hidden until the backend profile session is unlocked.
- `tier`: paywall rendering only; backend tier gates still enforce security.

`useVisibility()` builds the context from settings, dependency status, and `useCoverUnlock()`. `PANEL_MANIFESTS` uses `navTier` + `visibility`; the old `showWhen`/`featureKey` manifest fields and `useFeatureVisibility` hook are removed. Legacy `experienceLevel`, `modules`, and `privacyCleanEnabled` remain readable for one release: `experienceLevel` maps to density, modules/capabilities stay dual-written for backend module gates, and `privacyCleanEnabled` maps to `safeguards`. Toggle rows call `getToggleVisibility(toggle, profiles)` so legacy `minExperience: "standard"` rows become Guided only when their required capability was selected; otherwise they stay Expert. Dashboard view state is also visibility-normalized: persisted `app.dashboardViewMode` is clamped through `effectiveViewMode` before render, so Risk Matrix / More Products disappear cleanly when their switches or borrowed-mode visibility are off.

**Toggle gate (`src/lib/toggleAudience.ts`).** Every path that shows, recommends or applies a registry toggle asks the same functions:

| Function | Rule | Used by |
| --- | --- | --- |
| `isToggleRowVisible(toggle, ctx)` | row visibility (`getToggleVisibility`) plus the section's panel area from `TOGGLE_SECTION_PLACEMENT` → `PANEL_SURFACES` (`src/lib/panelSurfaces.ts`, the same entries the Privacy, Network and Windows Settings panels render with) | `ToggleSection`, command palette, search fallback, Privacy stats strip |
| `isToggleShownTo(audience, toggle)` | row visible, the panel's module on, Server-only rows only on a Server SKU; a section with no placement (`rdp`) is never shown | the two below |
| `isToggleUsableBy(audience, toggle)` | shown and licensed (`canUse(tier)`) | privacy/cleanup scores, Auto Heal |
| `isToggleOfferedTo(audience, toggle)` / `isFindingOfferedTo` | usable and not `excludeFromFixAll` | radar recommendations and drift (`radarScan.ts`), dashboard drift list, Needs Attention (including retained failed attempts), Fix All, automatic Fix All, each Fix All step when it starts |

`getToggleAudience(appSettings, { canUse })` builds the context from settings alone (density, persona, capabilities, modules, Server SKU), so the non-React paths use the same rule as the panels; without `canUse` only free toggles pass. The dashboard rebuilds the audience on every settings change, so a persona or density switch removes hidden items from Needs Attention at once, and a Fix All step queued before the switch is skipped when it starts. Auto Heal re-reads settings for every toggle; a path the organisation locked under managed sync is the one exception and is enforced whatever the persona or density. The radar's non-toggle findings use the same panel areas: Browser Hardening (Expert), Clipboard Secret Guard (Monitor tab) and the telemetry blocklist (network capability).

**Scores over usable toggles (`src/lib/toggleScore.ts`).** The privacy and cleanup scores count points and maxima only over toggles the user can see and switch. A hidden toggle that is on earns nothing. The point total is scaled by registry maximum ÷ usable maximum before the 95/100 cap, so a user who sees the whole registry gets exactly the previous score, and a user with fewer rows can still reach the top score by switching on everything they can see.

**Persona (orthogonal, 2026-07):** `ThreatPersona` (`"casual" | "secure"`, `src/types/settings.ts::getPersona`) is a separate axis from the five above — it seeds which coarse feature modules (`cleanup`/`flows`/`vault`) default on via `modulesForPersona` (`src/types/modules.ts`), not what the visibility resolver renders. Set via the sidebar `PersonaSwitch.tsx` (there is no first-run setup step for it; the first-run flow is the onboarding tour) (confirm-gated, re-seeds only the persona-controlled modules). `radarScan.ts` additionally gates `radarRequiresAntiCleanup` recommendations on `getPersona(appSettings) === "secure"`. A toggle with `minPersona: "secure"` is hidden for Casual by the visibility resolver, and the toggle gate (`src/lib/toggleAudience.ts`, above) keeps it out of Needs Attention, Fix All, drift healing, Auto Heal and the scores whenever it is hidden. `excludeFromFixAll` keeps a toggle out of Needs Attention and Fix All entirely.

## Data flow

Optional Pro Vault cloud backup routes typed desktop requests through the
authenticated service, which derives the caller and current mounted identity.
The paid component runs the pinned official Proton Drive CLI as that caller,
keeps its persistent session/state inside the Vault, and watches selected
sources for additive uploads. A service supervisor rechecks mount and policy
authority; dismount cancels the runner. This source integration requires
separate installed and authenticated-provider acceptance. It does not upload
closed container files or mirror remote deletions.

### Preview-first maintenance boundary

The Maintenance panel (`src/panels/maintenance/`) uses a capability-style
two-step contract for destructive hygiene tools. Scan commands discover only
server-defined or explicitly chosen roots, cache canonical targets in Rust,
and return display metadata plus random IDs. Mutation commands accept those
IDs—not paths—then enforce a short TTL and revalidate type, canonical root,
reparse state, size/mtime or registry value before changing anything. Decoy
mode and Investigator mode refuse state mutation in every new backend module.

Routine cache targets are compiled from the attributed JSON catalog under
`src-tauri/commander-free/resources/maintenance-rules/win32/`; rules may set a
bounded retention age or resolve only named cache directories beneath a named
anchor. Recursive discovery rejects links and reparse points, has depth and
entry-count limits, rejects unsupported catalog fields, and excludes
persistent storage branches. On Windows, mutation reopens every previewed file
with delete access, verifies its file identity and handle-resolved final path,
rechecks its age, and applies deletion to that handle. A strict allowlist
excludes security and audit-history cleaning from the Free binary.

The Maintenance tab row separates cache review, duplicates, analysis, startup,
hygiene, and history. Large Files and File Types are tabs within the analyzer,
sharing its cached scan scope.
Chart-only display limits aggregate into Other without changing scan totals;
the selected-item inspector reserves space independently of chart selection.
Deep cleanup presents the app cache
workspace and a separate Windows-storage disclosure (`ReclaimSpaceCard.tsx`).
Maintenance owns its content scroller so the tab row stays visible. System
Cleanup keeps browser, application, Windows/system traces, clipboard, network
and credentials; System Optimization stays in its existing privacy/settings
area.
Windows-owned storage uses `Get-DiskCleanupScan`/`Invoke-DiskCleanupCategories`;
app-owned regenerable data uses `routine_cleaner` with the overlapping `system`
category withheld (`APP_CACHE_CLEANUP_CATEGORIES`). Project-only results carry
their selected folder and stay separate from ordinary application-cache scans.
Before the application scan has results, the workspace renders an idle or
scanning state.
File, shortcut, environment, uninstall-residue, registry, Explorer-menu, and
ARP tools follow the same preview/revalidate pattern. Malware paths
remain entirely in `wincommander-pro.exe`: Free constructs trusted session
safety context, while the WebView receives only scan/finding/quarantine IDs,
hashes, sanitized labels, state, and counts.

A typical toggle from click to persisted state:

1. UI flips a `UniversalToggle`; `ToggleSection` calls `executeBackendCommand(cmd, params)` (`useBackend.ts`) which `invoke()`s `run_backend_script`.
2. `backend::run_backend_script` (`backend.rs`) runs guards in order:
   - **Evidence-integrity kill-switch** — under certain licensed configurations, refuse `Clear-`/`Erase-`/`Remove-`/`Reset-` and `Invoke-CleanupClearAllUsers` commands to protect data integrity.
   - **Shield quota** — refuse `Start-PrivacyShield` if the free daily quota is exhausted.
   - **Tier gate** — if `get_command_tier == "paid"`: `license::require_paid` (defence-in-depth), then `sidecar::dispatch_paid_command` forwards it to Pro over the signed pipe and returns Pro's Response/Error verbatim.
   - **Module gate** — refuse if the command's owning frontend module is disabled (`get_required_frontend_module`).
3. For free commands, `get_module_for_command` resolves the module, `load_module` decrypts the `.enc` blob in memory (cached), and the script is piped to `powershell.exe -NoProfile -NonInteractive -ExecutionPolicy Bypass -Command <bootstrap>` (`build_powershell_block_command`). The bootstrap reads stdin once as UTF-8 and runs it as one script block; its first, guarded invocation only compiles the block. A bundle that does not compile (a parse error, or a refusal by the antimalware scan) exits with a fixed code before any statement runs, and the dispatcher then runs the same script through the statement-by-statement host (`-Command -`, `build_powershell_command`) and keeps that host for the command for the session. `Get-DefenderStatus` and `Get-UpdateStatus` are answered in-process by `dashboard_status.rs` after the same gates.
4. On success, `get_settings_sync_patch` writes the new state into `settings.current.*` so the UI reflects reality without a fresh probe.
5. TanStack Query invalidation refreshes the affected panel; the dashboard sovereignty score recomputes from the registry-driven radar.

```mermaid
sequenceDiagram
  autonumber
  participant UI as React UI<br/>(ToggleSection)
  participant BE as backend::run_backend_script<br/>(commander-free)
  participant PS as PowerShell 5/7<br/>(.enc module)
  participant PRO as wincommander-pro.exe<br/>(paid sidecar)

  UI->>BE: invoke("run_backend_script", cmd, params)
  Note over BE: Guards run in order — fail closed
  alt restricted config and cmd is Clear-/Erase-/Remove-/Reset-/CleanupClearAllUsers
    BE-->>UI: Error (evidence-integrity kill-switch)
  else Start-PrivacyShield and free daily quota exhausted
    BE-->>UI: Error (Shield quota)
  else get_command_tier(cmd) == "paid"
    BE->>BE: license::require_paid (defence-in-depth)
    BE->>PRO: dispatch_paid_command over signed pipe
    PRO-->>BE: Response / Error (verbatim)
    BE-->>UI: Pro Response / Error
  else owning frontend module disabled
    BE-->>UI: Error (module gate)
  else free command
    BE->>BE: get_module_for_command → load_module (decrypt .enc in memory, cached)
    BE->>PS: build_powershell_block_command → powershell.exe -NoProfile -NonInteractive<br/>-ExecutionPolicy Bypass -Command (read stdin, run as one block)
    PS-->>BE: stdout / exit code
    BE->>BE: get_settings_sync_patch → write settings.current.*
    BE-->>UI: Ok
  end
  Note over UI: TanStack Query invalidation refreshes the panel;<br/>sovereignty score recomputes from the registry radar
```

## Free ↔ Pro IPC

- **Transport:** Windows named pipe `\\.\pipe\wincmd-pro-<random>` (random per spawn).
- **Framing:** `[u32 LE payload length][JSON body]`, capped at `MAX_PAYLOAD_BYTES` (16 MiB) to bound a malicious/wedged peer (`wincmd-shared::read_envelope/write_envelope`).
- **Envelope variants:** `Hello | Request | Response | Error | Notification | Bye | Signed` (`#[serde(tag = "kind")]`).
- **Handshake:** Free creates the pipe, spawns Pro with only `--core-pipe`, and records the child PID. After connection it requires the named-pipe client PID to equal that child, opens that process, resolves its executable, and independently checks the executable path and SHA-256 before sending the random 32-byte `session_token` in `Hello`. Pro validates the token's exact format and echoes it with its own hash; Free requires the reported hash to equal the independently measured hash and an accepted release/install pin. Any error fails closed and kills the child.
- **Destructive identity:** IPC v2 destructive requests carry a typed `DestructiveRequestV2`. File and raw-partition integers are canonical decimal strings, BitLocker uses a Windows volume GUID, and unknown versions/fields are rejected. Pro opens file and partition targets once, validates identity from that handle, mutates and reads back through that handle, and returns a typed receipt. BitLocker clear/lock use only the verified volume GUID. Free compares the receipt with the identity bound into authorization.
- **Request/Response:** after handshake every frame is wrapped as `Envelope::Signed { tag, inner }` where `tag = HMAC-SHA256(session_token, serde_json(inner))`, verified constant-time via the `subtle` crate (`verify_body`). `Hello`/`Bye` are unsigned (Hello establishes the key).
- **Notifications:** Pro pushes UI events (decoy-accessed, dead-man's-switch tick) signed the same way; Free's reader task re-emits them via `app.emit(event, payload)` so existing frontend listeners are unchanged.

The spawn-to-signed-traffic sequence:

```mermaid
sequenceDiagram
  autonumber
  participant FREE as wincommander-free.exe
  participant PIPE as Named pipe<br/>\\.\pipe\wincmd-pro-&lt;random&gt;
  participant PRO as wincommander-pro.exe

  Note over FREE: generate 32-byte session_token
  FREE->>PRO: spawn with --core-pipe &lt;name&gt; (no secret argument)
  FREE->>PIPE: create pipe server, await connect
  PRO->>PIPE: connect
  Note over FREE: verify pipe client PID == spawned PID<br/>verify process image path + SHA-256
  FREE->>PRO: Hello { protocol_version: "wincmd-ipc-v2", session_token, binary_hash: none }
  PRO->>FREE: Hello ack { protocol_version, session_token (echoed), binary_hash: SHA-256(Pro EXE) }
  Note over FREE: verify protocol_version + echoed token<br/>verify reported hash == independently measured and pinned hash
  alt version / token / hash mismatch
    FREE-->>PRO: refuse + kill child (swapped/incompatible binary)
  else verified
    Note over FREE,PRO: handshake complete; HMAC key = session_token
    loop every Request / Response / Notification
      FREE->>PRO: Signed { tag = HMAC-SHA256(token, inner), inner: Request }
      Note over PRO: verify_body constant-time (subtle crate)
      PRO->>FREE: Signed { tag, inner: Response | Notification }
      Note over FREE: verify_body constant-time
    end
  end
  Note over PRO: Portable edition — Pro independently re-verifies<br/>the machine-wide licence's Ed25519 signature (the sidecar's entitlement check)<br/>before running any paid request
```

```rust
// wincmd-shared/src/lib.rs — sign/verify the IPC body
pub fn sign_body(session_token: &str, body: &[u8]) -> String { /* HMAC-SHA256 → hex */ }
pub fn verify_body(session_token: &str, body: &[u8], expected_tag_hex: &str) -> bool { /* constant-time */ }
```

Trust model: an unexpected pipe client fails the PID check before learning the token; a swapped Pro image fails independent identity/hash verification; a tampered frame fails HMAC; a replayed frame from a prior session fails because the token rotates per spawn; and an old IPC peer fails the v2 handshake. Destructive work additionally fails without an exact v2 target and matching mutation receipt. **In the portable edition, Pro additionally verifies the machine-wide licence's Ed25519 signature itself (the Pro sidecar's entitlement check) before running any paid request — so a patched Free that skips its own `require_paid` still can't unlock Pro.** These are source and automated-test claims; signed installed-Windows attack acceptance remains a separate release gate.

## Data model / storage

Persistent settings state is local. Machine installations keep shared policy and
gate/identity state under `%ProgramData%\WinCommander\`; a current-user
installation retains its general store in that profile's LocalAppData. The
settings scope tables separate machine policy from personal preferences.
The machine-wide NSIS setup includes the local service. Personal preferences use SID-owned,
revision-checked records in `%ProgramData%\WinCommanderPersonalSettings\`, with
restrictive ACLs and machine DPAPI. Logs, Privacy Shield quota and search state
remain per-user. The source and settings UI own encryption, migration, key
recovery and unavailable-service behavior.

A temporary personal-settings session periodically retries an authenticated
read. Recovery reloads the saved record before accepting further edits; it never
replays a temporary snapshot over newer preferences. A locked secret envelope
remains protected independently of ordinary preference saves. Free-only Tauri
development prepares the same settings service, without requesting Pro or
encrypted-volume driver preparation from the development synchronizer.

A failed save publishes an unavailable state that can recover even if the
previous session was service-backed. Explicit personal-data retries re-read
locked data; ordinary polling does not repeatedly try inaccessible Windows keys.
Pre-window initialization waits for one settings load and refuses to open without
its security snapshot if that read exceeds its bounded wait. It never replaces
unreadable policy or secrets with a writable default record.

- `store/settings.dat` — the machine partition of the settings tree, encoded with AES-256-GCM (`enc:v2:` authenticated scope; legacy `enc:v1:` remains readable). The desktop merges the personal partition in memory into `AppSettings`; flows and other sensitive personal fields retain a separate encrypted envelope inside the service's atomic record. Plaintext migration cleanup requires confirmed service-backed personal and machine persistence, a durable hash journal, committed-partition checks, and exclusive-handle source verification before removal. Older no-service fallback writes retain the plaintext and journal. Encrypted legacy originals remain preserved.
- Licence cache (`%ProgramData%\WinCommander\license_cache.json`, machine-wide) — signed JWT envelope (`payload` + `signature`), `last_verified_at`, optional seat info; verified against the build-embedded Ed25519 pubkey, bound to `current_device_hash()` — now derived from motherboard UUID + disk serial via `Get-CimInstance` (not the removed `wmic`), memoised per process (`license.rs`).
- Trial - starting a trial contacts the licence worker (`POST /trial`, device hash only), which mints a worker-signed token cached in `license_cache.json`; once-per-device is enforced server-side (`device_trials`). **Compiled out of the `portable` build.**
- `shield-quota.json` — Privacy Shield daily-minute counter (`shield_quota.rs`).
- `logs/wincommander.log` — rolling app log, 7-day purge at startup (`log.rs`). Each record is encrypted per line and source-tagged `[ui]` (frontend console + window errors), `[core]` (Free backend `log_message`), or `[pro]` (the Pro sidecar's stderr, drained line-by-line in `sidecar.rs` — which also keeps the piped stream from blocking Pro). The in-app **Diagnostic Center** (Secret Settings; `src/hooks/useDiagnosticCenter.ts`) reads it via `get_log_records`; optional severity filters are applied before the 500-record read window. Read and clear return empty / no-op in decoy mode so a coerced session can't see the real log.
- `store/<section>.dat` — per-section at-rest-encoded JSON (`datastore.rs`): `enc:v2:` + base64(nonce[12] ∥ ciphertext+GCM-tag) with authenticated section identity; existing `enc:v1:` remains readable. The Argon2id-derived key uses per-install `.install.material`. General sections use a blank passphrase; the `private` section uses the user passphrase held in `license::SESSION_PHRASE` (`Zeroizing<String>`, zeroed on lock).
- `.install.material` (`%ProgramData%\WinCommander\`, machine-wide alongside the store) — 32 random bytes generated on first run; the argon2id salt. Not tied to the binary version (update-safe). Written atomically; a wrong-length/corrupt material file **fails closed** (returns an error) rather than being silently regenerated — regenerating would rotate the salt and permanently brick every encrypted section (the startup-PIN hashes, the licence cache, the settings blob).
- The settings schema exposes flows through `app.flows[]`; service-backed persistence includes them in the separately encrypted `_personalSecrets` envelope. Execution history is an in-memory 50-entry ring buffer.

```jsonc
// settings.json shape (abridged)
{
  "ideal":   { "privacy": { "telemetry": { "windowsDisabled": true } }, "tweaks": { /* … */ } },
  "current": { "privacy": { "telemetry": { "windowsDisabled": true } }, "device": { /* hardware */ } },
  "app":     { "modules": { "cleanup": true }, "flows": [], "loggingEnabled": true },
  "policy":  { "category": null, "lockedPaths": [] }
}
```

## Key decisions & trade-offs

- **Scheduled cleanup migration preserves Windows task definitions** — the installer reuses `Invoke-AutoEraseMigration` in `src-tauri/wincmd-shared/scripts/auto-erase.ps1`. Missing `Settings/Enabled` means enabled, following the Windows schema. Replacement tasks remain disabled until their actions, triggers, principals and settings pass read-back verification through Windows' task-definition serializer; only then is the legacy task removed and its enabled state restored. Unrelated tasks and running wipes are not migrated. `tools/test-wipe-task-migration.ps1 -UseTaskScheduler` exercises disposable, non-executed tasks in an isolated Windows Task Scheduler folder.
- **Clipboard rules have two independent sources** — user-authored rules are persisted per Windows user and compiled as the local source; signed organization rules remain the last-valid Fleet source. The matcher evaluates both, applies the highest severity plus the union of on-device actions, and keeps source-scoped cooldowns. Local policy can't replace, disable, or lower Fleet policy. Only a Fleet verdict can enter the content-free Fleet reporting path; an outage retains the last valid managed source, while explicit unenrollment removes only that source.
- **One auto-erase schedule rule, not one per surface** — `Set-AutoEraseSchedule('diskCleanup', …)` has two callers' worth of history: System Cleanup gates every auto-erase timer on `hasPaid && !isInvestigator`, while Maintenance's disk-cleanup clock offered the same backend write with no gate, letting the free tier register a schedule the paid gate forbids. Both surfaces now apply the identical rule and read the same `Get-AutoEraseSchedules` record; free users get the `license-gate-open` upsell instead of a working control, and Investigator mode hides it outright (registering an erase task contradicts evidence preservation). Trade-off: a control that used to work for free users no longer does — deliberate, since the backend `require_paid()` check was the only thing standing behind it.
- **Space reclamation vs trace erasure** — Maintenance owns space reclamation and OS repair; System Cleanup owns privacy and forensic trace erasure. The boundary is why `routine_cleaner`'s `system` rule set (which reaches event-log archives, Defender scan history, and firewall logs) is not exposed in Maintenance's app-cache scope: those are erasure targets, not reclamation targets.
- **Encrypted PowerShell modules (release builds)** — the plaintext source of every Free module is in this repository (`src-tauri/commander-free/scripts/**/*.ps1`), and debug builds embed it as is. Release builds embed AES-256-GCM `.enc` copies (`include_bytes!`) and decrypt one in memory when a command needs it. The key is derived from a per-build random salt that is stored, XOR-masked, in the same executable (`build.rs`). What this protects: the script text is not stored as readable strings inside the executable and is never written to disk, and a damaged blob fails its GCM tag check instead of running. What it does not protect: anyone with the executable can recover the scripts, because the key material ships with it, so it is not a secrecy or anti-tamper boundary; integrity of the shipped file rests on its code signature. The decrypted script runs in Windows PowerShell, which hands script content to the installed antivirus through AMSI before running it. Trade-off: a re-encrypt step (`bun run encrypt-backend`) after any `.ps1` edit.
- **Parallel app installs, queue-aware deadlines** — the Packages & Apps panel dispatches one `Install-WingetApps` call per app through a pool of four (`src/panels/apps/installQueue.ts`). winget itself runs installers one at a time: after downloading it takes the session-local mutex `WinGetCrossProcessInstallLock` and holds it while the installer runs (MSIX/Store packages are exempt), so more workers would not finish sooner. Each app's 14-minute limit (`Install-WingetPackage`, `winget.ps1`) counts only seconds in which it is not queued — queued means another process holds that lock and this winget has no installer child yet (`Invoke-WcProcessWithTimeout -WaitingProbe`, `core/utils.ps1`). The panel call gets a two-hour backend deadline (`backend_process.rs::WINGET_INSTALL_DEADLINE`), passed to the script as `WINCMD_SCRIPT_DEADLINE_SECS` so a wait that outlasts it is reported by the script as "not started" rather than cut off by the backend. Rejected: running installs strictly in sequence (slower batches) and a fixed whole-command deadline per app (the cause of false "timed out" reports for apps queued behind others).
- **Windows AI controls reuse existing surfaces** — the canonical policy switch remains `Remove-CopilotAIComponents` in Windows Settings → Security & Apps. It composes narrowly scoped helpers from `ai-control-common`, `ai-control-policies`, `ai-control-shell`, and `ai-control-apps`. Success is decided by the `TurnOffWindowsCopilot` policy that the status probe reads (`Test-CopilotPolicyDisabled`); build- and app-dependent cleanup steps that fail are returned as named warnings instead of failing the confirmed change. The fixed `Invoke-AIControlOperation` dispatcher exposes only non-duplicative advanced component, maintenance, and classic-app operations; its `ValidateSet` rejects arbitrary operation names. Packages & Apps consumes the classic-app operations through its existing category UI, while System Maintenance consumes Windows Update repair.
- **Windows AI rollback data** — exact registry snapshots, task exports, file manifests, and app-setting backups live below `%ProgramData%\WinCommander\AIControl`, with inheritance removed and access restricted to SYSTEM and Administrators. Deep CBS/AppX restoration remains best effort because Windows servicing can replace or supersede the original payload.
- **Two binaries over a plugin system** — no plugin marketplace, no third-party SDK. Two ServaLabs-signed artifacts only. **Product boundary:** Free does not ship operations that destroy data or reduce system security; those are implemented only in the separately licensed Pro component. Free may name a Pro command ID in plain text (for example `Clear-EventLogs`) so it can show the feature and forward the request to an installed Pro; the lockdown cascade forwards by stable step ID (`run_destruct_step`) and Pro holds the ID → PowerShell mapping. `tools/pro-only-operations.txt` lists the Windows commands that only Pro operations run; `lint:strings-free` (locally, with `-HardGate`) and the **blocking** `strings-grep-free` CI job fail if one appears, as a whole word, in the Free release binary. Setup adds no Defender exclusion; when a user installs Pro from inside Free they may opt in to one for the Pro folder (`pro_install.rs`, unticked by default, not required). Reversible Disable-/Enable- toggles in `tweaks/prevention.ps1` let users reduce what Windows records about app activity; Free does not turn off security audit logging or PowerShell logging (only the restore commands remain). The NSIS uninstaller and Lockdown cascade both purge `System_AutoErase_*` tasks (CL-03).
- **Visibility is UX, not authorization** — density, capability, and cover unlock decide whether a row is discoverable in the React UI. They do not authorize commands. Paid and dangerous paths are still enforced by backend tier checks, profile-section encryption, the evidence-integrity kill-switch, and the Free/Pro binary split.
- **Runtime entitlement, not obscurity** — Pro is private and proprietary (private repo `wincommander-pro`); the commercial boundary is the signed-JWT check + IPC tier gate, not hidden code. Trust rests on the WinCommander EULA plus this runtime entitlement check, not on source visibility — ServaLabs welcomes review of the Pro source by invitation (press, technology reviewers, security researchers — licensing@servalabs.com). In the portable edition the Pro sidecar **independently** re-verifies the signed licence, so a patched Free can't unlock Pro (see OPEN_CORE.md).
- **DoH-fronted update + licence calls** — the bundled DoH resolver (`net.rs`) defeats ISP DNS blocks of the update/licence hosts; safety is preserved because artifacts are still minisign-verified and the download host is pinned in Rust (`pro_install.rs::ALLOWED_UPDATE_HOST`).
- **Desired-state (ideal/current) model** — a Kubernetes-style control loop applied to a Windows endpoint; the UI shows drift and a sovereignty score rather than fire-and-forget actions.
- **Built-in file-name index, Everything as fallback** — filename search depended on a third-party engine reached by starting a helper process per query; on the measurement machine its index had drifted from the disk and queries cost 70–140 ms before the UI's own delay. The built-in index reads the file table directly and answers in milliseconds, runs where a volume handle can be opened (the service), and gives Fleet the same engine. Rejected: keeping the index in the desktop process (no volume access without elevation), an on-disk snapshot (a rebuild takes seconds and a file holding every name is a liability), and a per-file access check per result (cost: the per-folder check, made lazily as the caller for only the parents a page needs and memoised per search, was adopted instead; a file the caller can list but not read is still named). Everything remains the fallback until the built-in path is verified in installed builds.
- **Lazy search overlay** — the `Ctrl+Space` overlay window is built on first use, not at startup, to avoid a Windows foreground-activation race (`lib.rs` `handle_search_hotkey`).
- **es.exe argv: one query token per argv entry, never a joined string.** `backend.rs::tokenize_es_query` splits any raw `query` string on that rule and the frontend (`searchQueryPlan.ts::buildEverythingPlan`) sends a pre-split `tokens` array, with folder scope carried as the `-path` flag. The backend rejects any token starting with `-`/`/` as a flag-injection risk (`validate_es_tokens`), so `searchQueryPlan.ts::toEverythingToken` wraps every user word in `*…*`. Measurements behind the rule are in [RESEARCH.md](RESEARCH.md).
- **Calculator PIN gate (startup auth)** — if the startup PIN lock is enabled and a Real PIN is configured, `App.tsx`:`StartupAuthGate` calls `enter_calculator_mode` (resize to 402×660 logical pixels, title "Calculator") before rendering any app UI; the user sees only a working Windows 11 Calculator. On `=`, `CalculatorGate` calls `verify_startup_pin(pin)`: **real** → `exit_calculator_mode` + render full app; **decoy** → `exit_calculator_mode` + `AuthModeContext` set to `"decoy"` (AppContext returns null settings — the app renders as freshly installed with no real data visible); **destroy** → `invoke("lockdown")` with no UI feedback. `AuthModeContext` threads the mode through the React tree; `AppContext` is the only place that acts on it (null-gates `appSettings`). Distress phrases (F-7) — and the sibling anti-coercion monitors (lockdown words, decoy honeypots) — stay armed in decoy mode because their arming hooks skip syncing while `mode === "decoy"`; the runtime state armed before the switch isn't overwritten with the null-settings empty/disabled values.
- **Dev-build update gate:** `updater.rs::run_cycle()` returns `NORMAL_INTERVAL` immediately when `cfg!(debug_assertions)` is true — `tauri dev` never performs an update check, download, or prompt. Release builds (no `debug_assertions`) are unaffected. The guard is a compile-time branch, not a runtime flag, so it cannot be toggled at runtime.
- **RDP idle → vault dismount runs from SYSTEM, not the mount context.** The unattended-dismount guarantee comes from a SYSTEM scheduled task (`attend_watch.rs` + `attend-watch.ps1`: 1-minute poll to catch idle, plus logoff(23)/disconnect(24) event triggers), because the in-app loops (`useRdpIncoming*`) die when the GUI closes. Do not move the mount itself to SYSTEM context; the evidence is in [RESEARCH.md](RESEARCH.md).
- **Storage capability probe is detection-only, on purpose:** `storage_probe.rs` opens every physical drive handle with `GENERIC_READ` alone, so structurally no destructive IOCTL (ATA SECURITY ERASE/SANITIZE, NVMe Sanitize/Format) can be issued through it. Shipping detection ahead of any erase trigger lets the trade-offs be validated on real hardware without destructive code existing; rationale in [RESEARCH.md](RESEARCH.md).
- **USB destruct pipeline: crypto-erase before sanitize, always:** `wipe-autorun.sh` runs PHASE 2 (crypto-erase every encrypted target) for *all* planned targets before PHASE 3 (firmware sanitize) touches any disk — not interleaved per-device. Key destruction is fast and power-loss-safe; firmware sanitize is slow and can be interrupted by a yanked cord partway through. Doing crypto-erase first means even a machine that loses power mid-PHASE-3 has already had its encrypted data rendered unrecoverable. A present-but-invalid `scope.json` is a hard stop, never a silent fallback to full wipe — an attacker (or bug) that corrupts the scope manifest should not be able to escalate a selective wipe into an unintended full wipe by breaking its signature.
- **Argus privacy invariant (design constraint):** all four Argus collectors keep window titles, exe paths, URLs, filenames, printer names, document names, and usernames out of the aggregate `ArgusSignal` wire struct. The server stores a disclosure-version mismatch and exposes it through coverage/read-time status; current source does not reject the check-in with 403.
- **Persona is a third, orthogonal axis (2026-07):** `ThreatPersona` (`"casual" | "secure"`, `src/types/settings.ts::getPersona`) sits alongside — not inside — the existing `Density`/`CapabilityBundle` visibility model (`src/lib/visibility.ts`). Density answers "how much UI can this user handle" and capability bundles answer "which feature areas did they opt into"; persona answers a different question — "what's this install's threat model" — and only seeds which coarse `ModuleId`s (`cleanup`/`flows`/`vault`) default on via `modulesForPersona` (`src/types/modules.ts::PERSONA_CONTROLLED_MODULES`). Casual turns those three modules off; Secure turns them on. An unset `app.persona` resolves to Casual for display (`getPersona`) without rewriting the independently persisted module flags, so upgrades never silently disable a module someone already uses. Trade-off: Casual is **discoverable-not-hidden** — a module-off panel dims, sorts to the bottom of its sidebar group, and shows an inline power-dot to re-enable in one click (`Sidebar.tsx` `sidebar-item--module-off`), rather than disappearing outright — so switching persona never destroys user configuration, it only re-seeds the three persona-controlled module flags (`PersonaSwitch.tsx::confirmPersonaChange` sends only those three keys through `patchAppSettings`, leaving every other module the user set untouched). `radarScan.ts` additionally gates `radarRequiresAntiCleanup` dashboard recommendations on `getPersona(appSettings) === "secure"` so Casual installs aren't nagged about trace-cleanup features they've chosen to keep off.
- **Fleet wire-protocol + client extracted to shared crates:** `fleet-proto` (canonical signing preimages + wire types) and `fleet-agent-core` (the enroll/check-in/verify/dispatch loop) were pulled out of per-product code so WinCommander Pro and TuxCommander stop hand-maintaining two copies of the same signing byte layout and client state machine. `fleet-proto`'s preimage builders are golden-vector-pinned (frozen byte layout; changing them needs a coordinated deploy across every consumer plus re-signing outstanding epochs). `fleet-agent-core`'s `types`/`transport` feature split exists so a binary can link signature verification without pulling in HTTP/TLS code. Only `commander-svc` currently depends on the crate. The duress-command verification path was hardened to rebuild the signing preimage from `idempotency_key` (the id the offline signing tool actually signs, since the server-assigned `command_id` UUID doesn't exist yet at signing time) rather than `command_id` — signing over the wrong field silently failed verification for every operator-signed duress command.
- **Selective crypto-erase is a surgical single-target path, not the cascade.** `erase_encrypted_container` (`src-tauri/commander-free/src/selective_erase.rs`) dispatches exactly one Pro erase for one resolved container and deliberately avoids `full_lockdown`/`lockdown`/`run_destruct_step`. OS-volume destruction is allowed but gated by a server-re-derived (`%SystemDrive%`) typed nuclear ack; a non-empty BitLocker escrow warning can never produce an "erased" receipt (honesty by construction). The destructive work itself (`Destroy-VeraCryptHeader`, `Clear-BitLockerKeyProtectors`) runs only in Pro; Free forwards those IDs.

## Fleet server

The Fleet server is a separate, private, self-hosted service and is not part of this repository or the desktop app. Its internals (routes, storage, migrations, per-device authentication details) are intentionally not documented publicly. The public contracts are the neutral wire types and signing preimages in `src-tauri/fleet-proto/` and the client loop in `src-tauri/fleet-agent-core/`; the public statement of Fleet security properties is in [SECURITY.md](SECURITY.md).

## Development and release references

Contributor setup, development, and verification commands are maintained in
[AGENTS.md](AGENTS.md). Public release-facing history is maintained in
[CHANGELOG.md](CHANGELOG.md); private release operations and acceptance evidence
remain in `wincommander-pro`.

## See also

- [FEATURES.md](FEATURES.md) — capability inventory with entry points.
- [SECURITY.md](SECURITY.md) — trust boundaries & posture.
- [OPEN_CORE.md](OPEN_CORE.md) — licence & tier rationale.
- `wincmd-shared/src/lib.rs` — IPC wire-format source of truth.
- `fleet-proto/src/lib.rs` — fleet wire-protocol SSOT: signing preimages + golden vectors.
- `fleet-agent-core/src/lib.rs` — generic fleet-client loop (enroll/check-in/verify/dispatch).
- `src-tauri/commander-free/src/sidecar.rs` — Free-side Pro broker.
