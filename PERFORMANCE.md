# Performance — WinCommander

This document owns repository-wide responsiveness behavior, measurement scope,
and public performance evidence. It does not define product capabilities or
architecture; see [FEATURES.md](FEATURES.md) and [ARCHITECTURE.md](ARCHITECTURE.md).
It describes the current source (3.7.0, not yet released), not the latest
published release (v3.6.9).

## Responsiveness design

- Dashboard Fix All runs up to three independent repairs at once. Only package
  work joins the shared installer queue; unrelated settings do not wait behind
  that queue. Browser hardening follows installation attempts, and cleanup or
  service-profile changes wait until other repairs settle. Each repair retains
  its own progress and verification. This bounds concurrency without promising
  a fixed speed increase on every device.
- Explorer metadata scrubbing prepares its hidden notification renderer while
  the scrub runs. It publishes the verified result before waiting for owned
  sidecar cleanup, then still joins that cleanup before process exit. A fresh
  authenticated notification-preference check precedes delivery; output-file
  creation alone never authorizes a success notification. Detailed scrub
  receipts normally remain visible for 30 seconds, with keyboard-scrollable
  removal kinds and early Dismiss. The notification host waits for a verified
  hide after presentation or its bounded 45-second delivery deadline.
- Free commands run in Windows PowerShell as one script block read from
  stdin. The earlier `-Command -` host treated stdin as typed input and parsed
  each module bundle statement by statement. A bundle that cannot be compiled
  as one block is reported before any statement runs and falls back to that
  earlier host; see ARCHITECTURE.md. A test parses every backend module with
  the Windows PowerShell parser, because one syntax error now stops a whole
  bundle from starting as a block.
- The dashboard's Defender and Windows Update readings come from the service
  control manager and the registry in-process, not from a PowerShell start
  every ten seconds. The CPU temperature probe asks again after 30 minutes,
  not 30 seconds, once Windows has answered that the machine exposes no sensor.
- A key derived from install material alone is kept for the life of the
  process, keyed by the hash of that material, so settings reads and writes
  stop repeating the Argon2id derivation. The material is still read,
  unprotected and verified on each write, and a key derived from a passphrase
  is never kept. Release builds compile the key derivation and cipher crates
  for speed; the rest of the workspace stays size-optimised.
- Settings reads and writes keep unchanged subtrees at their previous object
  identity, probe results are stored only when they differ, and the dashboard
  and network polls skip their settings write when the stored values already
  match. A poll that found nothing new therefore re-renders nothing. Navigation
  handlers are stable, so a state change no longer re-registers the native
  event listeners or re-arms the startup one-shots (driver scan, RAM disk and
  Privacy Shield autostart), which now run once per session.
- The inactivity countdown, the two-second metrics sample and the managed
  policy read each have one small subscriber. The app root, the panel route,
  the sidebar, the title bar and the action rail no longer re-render when a
  backend call starts or ends. Switching panels writes no setting.
- With the USB monitor on, the device snapshot still runs every three seconds,
  but the volume query runs only on the first poll, after a failed query, and
  when the device identities or the logical-drive mask change. A missed tick
  is delayed, not replayed in a burst.
- An elevated launch no longer waits on a child copy of the app to store the
  hide-recovery shortcut when hide mode is off, the stored shortcut already
  matches and no autorun value of ours exists. With the session-guard feature
  off, launch reads the Task Scheduler registry tree and starts the cleanup
  process only if one of its three tasks may exist; a non-elevated launch
  cannot read that tree and behaves as before.
- Service and scheduled-task enumeration, the runtime scan and the runtime
  visibility state read run on the blocking pool, not the window thread. The
  hide and restore commands stay synchronous so their order is preserved.
- File icons for a fixed list of plain data types are extracted once per
  extension and reused. The search privacy check runs before any cache
  lookup; executables, shortcuts, folders and every other type are still
  extracted per file. A cached icon stays until restart.
- After three minutes without input, and with no operation running, the app
  stops the active panel's refresh and every on-screen status poll. The panel
  stays on screen with a small notice and the native CPU and memory gauges
  keep updating; any input resumes with one refresh. The countdown follows
  user input only: it used to restart on every backend call, so it never
  engaged while a panel polled, and when it did it replaced the panel with a
  message. Low-performance mode still pauses everything, gauges included.
- Status readings that only feed what is on screen (Privacy monitor sections,
  Wi-Fi and port guard status, mesh and VPN kill-switch status, Fleet vault
  state, the dashboard's public IP and policy banner) run through one helper
  that stops while the window is hidden or the app is idle, never overlaps a
  slow read with itself, and spreads the first reads after a restore over up
  to 1.5 seconds. Monitors that enforce or record something from the tray
  (Privacy Shield status and quota, the guard monitors, lockdown countdowns,
  Fleet enrolment) keep their own timers.
- Toggle rows, the rows of the service, scheduled-task and local-user
  managers, and the dashboard's radar, findings list and side cards are
  memoized with stable props. A toggle click re-renders its own row, and a
  filter keystroke in a manager no longer re-measures every row.
- The RDP idle monitor ticks in its own leaf, and navigation and the panel
  poller no longer both refresh a panel on entry.
- The update, Pro install, shred and RDP idle dialogs load when first opened;
  the guide host and command palette load beside the dashboard chunk. A closed
  update dialog used to probe Pro status, the manifest and Defender on every
  launch for paid users; the background update flow never requests the
  Defender probe, and the install dialog reads its three Defender fields with
  one process.
- The radar's danger pulse fades a second glow layer in and out with
  `opacity`. It used to animate `box-shadow`, which restyled and repainted on
  the main thread every frame while the dashboard was open.
- The splash stays for 840 ms after the window is visible (600 ms for the
  brand to resolve, then a 240 ms hold), whatever the brand length, and 150 ms
  with reduced motion. It used to hold 240 ms per brand letter plus 400 ms.
- A small startup entry mounts the actual animated splash before loading the
  application modules. The application updates that same animation instance;
  there is no separate text loading screen. A bounded saved-theme read selects
  one appearance for splash and dashboard. The splash waits for startup readiness and does not replay
  after calculator lock/unlock.
- Splash appearance is fixed for each launch and isolated from dashboard CSS.
  Settings hydration cannot restart the rain, title scramble, or CSS animation
  clocks. Cached branding is used on the next launch. Error/retry pauses and
  resumes the same animation; it does not initialize a second canvas.
- Packaged startup uses a bundled stylesheet accepted by the release CSP.
  The native window is revealed after the splash DOM is committed; artwork,
  fonts and animation frames do not gate visibility. Animation clocks wait for
  the reveal acknowledgement or its soft time budget. A late acknowledgement
  keeps the animation running; explicitly suppressed launches stay hidden.
- Both `--autostart` and legacy `--minimized` launches stay in the tray.
  An early open request waits for startup content and starts bounded recovery
  if needed. The bootstrap retains that content until the application takes
  over, and a tray click restores a minimized window.
- Settings hydrate from the local cache before background system probes.
  A slow initial read stays shared after the soft recovery budget expires.
  Only a confirmed read failure offers Retry startup; elapsed time alone does
  not fail the launch. The dashboard remains gated until settings are known.
  Routine cold reads do not persist launch metadata before publishing their
  cache; first-run identity and legacy migration retain their initial save.
  Best-effort user-directory ACL helpers and service disconnect cleanup have
  five-second limits, so those helpers cannot wait indefinitely during startup.
  Settings observers run after the settings write lock is released; settings
  IPC and slow diagnostics/network checks run outside the window event thread.
- One startup coordinator shares duplicate work and permits one expensive launch
  probe or scan at a time. Panel and Disk Cleanup warming are intent/idle-led.
  Queued jobs have a bounded admission wait. A frontend timeout does not stop a
  native operation or release its occupied scan slot.
- Startup hardware refresh shares the expensive probe queue. Returning to the
  dashboard does not repeat that scan. Automatic drive-health probing waits for
  30 seconds on the dashboard; recent app inventory is reused, and automatic
  inventory refresh is deferred for two minutes before idle scheduling.
- Dashboard cards share one live-metrics request. Automatic panel polling waits
  for startup completion, pauses while the document is hidden, and refreshes on
  return. CPU/RAM, temperature, disk, process and SMART collection use separate
  single-flight workers; a stalled disk query cannot hold up CPU/RAM or the
  window event loop. Disk readings refresh at most once every five seconds.
  Failed or pending probes retain their last reading with freshness status.
  Metrics child processes have bounded execution/output and are stopped on
  timeout. A blocked OS call retains its worker slot rather than spawning more
  workers. Identity, licence, portable state, settings and mutation inputs are
  not cached in those snapshots.
- The panel poller subscribes only to the stable metrics refresh action, not
  each metric sample. Clipboard categories and phrase registration synchronize
  on content changes rather than new object/array identities on every render.
  Diagnostic read/write/retention locks are scoped to the canonical profile log
  directory, so another user's private log does not share the same lock.
- Settings readers use a committed snapshot while storage transactions run
  behind a separate gate. Native full-object writes reject stale snapshots;
  observers run outside both locks. Initial security settings load before window
  setup with a bounded wait; failure leaves the interface closed without resetting
  settings. Service settings work runs off pipe-I/O threads, with bounded queues
  and independent per-account serialization using authenticated ownership.
- Startup module loading has a bounded window-reveal acknowledgement wait.
  Focus requests do not attach to another application's input queue or inject
  keyboard input. Changing foreground applications must not gate initialization.
- Sidecar admission, request writes and shutdown have bounded waits. Only requests
  known not to have been sent may retry automatically; an interrupted write or
  missing response is an unknown outcome, not permission to replay a mutation.
- Serialized Vault service operations mark both lock acquisition and execution
  as blocking work while preserving the caller's Windows impersonation thread.
  Queued status reads must not starve the broker's pipe I/O or timeout timers.
  Mount/dismount response waits are bounded to three minutes and are never
  replayed automatically after an ambiguous transport failure. A timeout is
  an unknown result, not proof that no mount occurred.
- Available drive letters are preloaded at app startup into the shared in-memory
  query cache and refreshed every thirty seconds while the app is visible.
  Secure Storage and Quick Mount open from that cache, not a new letter scan.
  Manual refresh and mount submission recheck availability; the service remains
  authoritative when allocating a drive. Fleet policy-specific exclusions are
  not stored in this common cache.
- Secure Storage refreshes its authorized mount inventory every five seconds
  while the panel is visible, with one initial check when no observation exists.
  Clicking, focusing, or returning to the panel does not start an extra check.
  Hidden panels do not poll it. Manual Refresh and post-operation checks start
  fresh reads, even during a background check; older replies cannot replace
  newer observations. Manual Refresh is busy until its foreground reads finish.
  Failed checks retain the last confirmed rows with a stale warning and disabled
  actions; a confirmed empty result removes them.
- The native trace uses one monotonic clock for allowlisted native phases and
  frontend job milestones. It stores no paths, settings values, command
  arguments, licence material, or error text.

## File search

- Filename search asks a built-in index held by the WinCommander service. A
  query is a parallel scan of an in-memory name table; nothing is started per
  query. The typing delay before a search is 80 ms. When the index is being
  prepared the panel retries on its own; when it is unavailable the Everything
  path is used.
- One development machine (16 threads, NVMe, 3.08 million names on two
  volumes), engine only, without the service pipe or the row privacy filter:
  first read and build 1.5 s and 2.2 s per volume, a typical query about 6 ms,
  a single-letter query about 42 ms, about 225 MB of memory while loaded. The
  previous path on the same machine cost 70–140 ms per helper-process call
  plus a 300 ms typing delay. End-to-end time through the installed service
  has not been measured.
- Content search no longer re-reads every indexed file at start. On a copy of
  one real index (1,040 MB, 252 files on disk) a single session left 111 MB in
  12 files, and the next start took 1.2 s. That is one index on one machine,
  not a general figure.

## Content-index size

Synthetic corpus of 95.9 MB (150 prose files, 8+8 multi-MB logs, 6+6 JSONL, 6 CSV
and 6 trace files) rewritten six times across restarts, with a sampler recording
the largest on-disk size seen (`wincmd-search/examples/churn_budget_proof.rs`,
Windows, release build, one machine).

| | Documents | Steady size | Largest sampled |
| --- | --- | --- | --- |
| Before (full body stored, no limits) | 190 | 104–111 MB | 293.7 MB |
| After, 2 GB limit | 176 | 22.0 MB | 51.5 MB |
| After, 20 MB limit | 162 | 19.7 MB | 19.7 MB |

The 14 documents missing at the 2 GB limit are the multi-MB logs and JSONL files
that the new per-type size limits skip on purpose (about 44 MB of the 95.9 MB
corpus), so the drop in size is partly files that are no longer indexed, not only
less overhead per file. The 20 MB run stops adding files just below the limit (the
last 2 percent is kept for segments written between size checks) and reports
"full"; its largest sampled size stayed under the limit in all six rounds.

A second run (`examples/enormous_corpus_proof.rs`) uses 24,000 small text files in
three roots plus binaries under a 20 MB limit, churned over four restarts: 4,614
documents were indexed first (all 4,000 recent files of the first root before most
old ones), the largest size sampled was 19.9 MB of the 20.0 MB limit, and "full"
with 19,386 files left out was reported. Raising the limit to 200 MB and restarting
indexed the remaining files (27,000 documents). Two merge paths once let this run
peak at 31 MB; both now respect the limit. This simulates, and does not measure, a machine
with many terabytes of files.

## File-icon reuse

Native icon lookup keeps the existing eight-request concurrency limit and
visible-row priority. Reusable results use a least-recently-used cache capped at
1,024 entries and 8 MiB of conservatively counted UTF-16 key/data strings; the
entry cap also bounds per-entry overhead, which is not included in that byte
figure. Oversized icons still reach waiting rows but are not retained.

Successful entries expire after five minutes and unavailable/failed lookups
after ten seconds. Expiry is lazy: a later lookup reloads the icon; no recurring
timer or automatic retry loop runs while a row is idle. This bounds retention
and permits recovery; it does not claim a measured rendering-speed improvement
or immediate notification of every Windows icon-association change.

## Startup sample reports

`bun run startup:benchmark samples.json report.json --require-complete`
validates and summarizes measurements supplied by a separate capture run. It
does not launch the application. Omit `report.json` to write JSON to stdout.
An output file must be new: existing reports and raw inputs are never replaced,
including when another filename points to the same file.

The versioned input is `{ "schemaVersion": 1, "metadata": { ... }, "samples": [...] }`.
Use a separate envelope whenever the build, machine, fixture, or protection
configuration changes. Each sample has a `scenario` and an `elapsedMs` object.
Scenarios are `warm`, `cold`, `first-install`, `offline`, and `downloads-50k`.
Timings are finite, non-negative milliseconds from the same monotonic process
clock. The required milestones, in order, are:

1. `process_start` (zero)
2. `native_setup_entered`
3. `main_window_show_requested`
4. `webview_dom_ready`
5. `settings_cache_hydrated`
6. `dashboard_first_visible`
7. `dashboard_interactive`
8. `fresh_system_probe_complete`
9. `background_idle`

Also record exactly one protection outcome from the same clock:
`protection_required_ready`, `protection_not_required`, or `protection_failed`.
It must occur by `background_idle`. A failed outcome cannot qualify successful
startup data; the other outcomes must agree with `protectionRequired`.

| Metadata field | Required value |
| --- | --- |
| `freeRevision`, `proRevision` | Full 40-character source commit hashes |
| `freeArtifactHash`, `proArtifactHash` | SHA-256 of the measured artifacts, 64 hexadecimal characters |
| `machineId` | Stable non-sensitive machine label, not a user name or serial number |
| `windowsVersion`, `webviewVersion` | Versions actually used during capture |
| `capturedAt` | UTC ISO timestamp including milliseconds, such as `2026-09-22T00:00:00.000Z` |
| `downloadsEntries` | Non-negative integer; exactly `50000` for the `downloads-50k` scenario |
| `protectionRequired` | Boolean reflecting the measured launch configuration |

For a Free-only measurement, set both Pro fields to `null`. Text labels are
limited to 160 characters; unknown metadata fields are rejected. Hashes identify
inputs but the helper cannot attest that those artifacts produced the samples.

Legacy arrays and valid partial samples remain usable for diagnostics without
`--require-complete`. Empty timings, unknown scenarios/phases, malformed numbers,
conflicting outcomes, and reordered milestones are rejected and cause exit 1.
Strict mode also exits 1 for missing metadata or incomplete milestones. A valid
report still records these issues so omitted samples cannot disappear silently.
Malformed JSON or an invalid envelope fails without a report.

Reports contain per-phase sample counts, p50, nearest-rank p95, and maximum.
`dataComplete` only means every **supplied** sample has the required fields and
successful outcome. It does not require all scenarios, sufficient repetitions,
or a performance budget pass; inspect `unmeasuredScenarios` and the counts.
`reportOnly` remains true and `externalGates` lists evidence this tool cannot
establish. `generatedAt` is report time; `metadata.capturedAt` is capture time.
Synthetic test fixtures verify the helper, not startup speed or installed
Windows behavior. Preserve original captures beside generated reports.

## Measured on one machine (2026-12-07)

These figures come from one development machine (12th-gen Core i5-1240P,
Windows Server 2025, Windows PowerShell 5.1, Defender real-time protection
off, so antimalware scan cost is not included). They are not a device-class
baseline and no installed-application launch was timed.

| Measurement | Before | After |
| --- | --- | --- |
| 15 read-only backend commands, run one after another | 50.0 s | 20.5 s |
| `Get-DefenderStatus` bundle (166 KB), warm | 0.84–0.86 s | 0.29–0.33 s |
| `Get-VirtualMemoryStatus` bundle (564 KB) | 1.96 s | 0.44 s |
| Minimum splash, default brand | 2.56 s | 0.84 s |
| Three Defender preference probes for the install dialog | 2.3 s (three processes) | one process |
| Argon2id derivation, release profile, best of 7 | 247 ms | 190 ms, then reused |
| JavaScript loaded before the dashboard | 1,602,579 bytes | 1,551,675 bytes |
| Main-thread work, dashboard open and idle for 30 s (development build, mocked backend, headless Chrome, two runs) | 9.0–10.9 s | 1.7–1.9 s |
| Backend calls from the dashboard in 20 s while the window is hidden (same harness; 26 of the remaining calls are a licence check that only repeats against the harness's mock data) | not measured | 71 visible, 27 hidden |

The command comparison ran each real module bundle through both hosts and
compared the JSON; results were identical apart from line numbers inside error
detail text.

## Public measurement status

The Windows client uses Tauri 2.12 and Tao 0.37 or newer for the upstream
keyboard-event reentrancy correction. Keyboard message inspection must not
re-enter the window callback while its keyboard-state mutex is held. This
dependency requirement does not establish installed RDP/session-transition
acceptance or a timing benchmark.

No reproducible public baseline or device-class budget is currently published.
The figures above come from single development machines. Treat other
responsiveness statements as design descriptions, not measured performance
claims. This document owns that gap.

The loading logo covers document/module loading, not time before WebView2
creates the document. A recorded dashboard render milestone is not proof that
every native panel request responds; launch and panel interaction require
separate Windows measurements.

`tools/check-startup-continuity.cjs` exercises the actual animation in Chromium
against a running Vite server (URL argument, default `http://127.0.0.1:1435`).
It requires Playwright; `WINCOMMANDER_PLAYWRIGHT_MODULE` can point to an existing
installation. It checks canvas identity, animation clocks, late styles/settings,
error recovery, and one completion. This is browser evidence, not installed
Windows startup timing.

`tools/check-startup-release.cjs` checks built assets against the packaged CSP
constraints across dark, light, system and stale-cache themes. This detects
runtime inline-style rejection that an unrestricted Vite test cannot detect.
It does not replace launching the release EXE on a clean Windows machine.

`tools/check-startup-reveal-budget.cjs` uses the same Playwright configuration
against a Vite server (URL argument, default `http://127.0.0.1:1438`). It leaves
the native reveal reply unresolved and checks that application module loading
continues while another browser page accepts input. This verifies bootstrap
timeout handling, not Windows foreground activation or multi-session behavior.
