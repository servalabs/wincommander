# Changelog — WinCommander Free

Public release notes are published with each versioned
[GitHub Release](https://github.com/servalabs/wincommander/releases).

**3.7.0 was released 2026-12-21** (`gh release view v3.7.0`: published
2026-12-21T23:42:27Z), tagged at commit `92724465` — 8 commits past the
`67366f8b` content this file originally described as "3.7.0," none of them
covered by the section below (see "3.7.0" heading further down for the exact
8). The latest published release before it was `v3.6.9` (2026-11-25). Notes
for tagged versions are in the GitHub Releases, not here. The `Unreleased`
section below lists a selection of changes on `main` after `v3.6.7`: entries
that were already in this file at the `v3.6.9` tag shipped in 3.6.8 or 3.6.9,
and the entries added above them since then shipped in 3.7.0 at `67366f8b`,
plus the 8 past it, listed below. Changes merged after that (listed under
"After 3.7.0") are **not** in the released 3.7.0 and first ship in the next
release.

## After 3.7.0 (not in the 2026-12-21 release)

Merged into `main` on 2026-12-21, after the commit (`92724465`) actually
tagged and released as 3.7.0. They are not in 3.7.0. None of them has been run
in a released build.

- Privacy Shield look-away sensitivity: choose Strict, Balanced, Relaxed or
  Custom in the Privacy Shield card. Balanced is the new default on a PC that
  is not Fleet-managed: small head movements are ignored, and a tilted or
  partly visible face only blurs the screen. When the side of the face shows
  (a full turn) the screen goes black with a "Look away" message after about a
  second, and when the face leaves the frame it blurs, then goes black with a
  "Presence lost" message after about five seconds. Strict is the previous behaviour. A second person
  or a phone in view still blacks the screen out immediately in every mode, and
  a Fleet-managed PC keeps the previous behaviour. The confidence slider is
  renamed "Phone detection confidence".

- Content search no longer grows without limit. The index of text inside files
  stays under a hard size limit (2 GB by default; at least 512 MB, with no
  maximum, in Search Files settings), stores only a 64 KB preview per file, caps large logs, data dumps and
  unknown-type files more tightly than documents, and by default skips dependency
  and build folders. Existing indexes are rebuilt once after the update. When the
  index reaches its limit, new files stop (a warning shows from 90 percent) and the app
  asks whether to keep the limit, raise it by 3 GB (for example from 13 to 16 GB) or
  choose folders; it asks again each time the new limit is reached. Free disk space
  is the only other blocker: indexing pauses and the app says so when the disk would
  drop below 5 GB or 5 percent free, whichever is larger. Searching by file name is
  unaffected. When not every file fits, personal folders and recent, small
  documents are indexed first. Files left out and the share indexed are shown in
  the status. See [PERFORMANCE.md](PERFORMANCE.md#content-index-size) for measured sizes.

- **Removed: the Investigator button.** WinCommander no longer downloads,
  installs, updates or opens the separate Investigator application. A copy
  installed by an earlier version is left on the PC; uninstalling WinCommander
  removes it. Licences and Investigator mode are unchanged.
- Secure delete (Explorer menu and in-app): a read-only folder, or a folder
  with a read-only subfolder, is now removed. Before, its files were erased,
  the folder itself was left behind, and the Explorer menu showed no message.
- **Removed: the old built-in flow engine. Rules saved in it stop working.**
  This covers its hotkey, schedule, file, webhook, network, camera, signal and
  monitor rules, including any you made yourself. They are not converted. They
  stay in the settings file, nothing runs them, and the log notes once per
  launch that they are there. Its local webhook server, flow bundle export and
  import, and its commands (also in the CLI) are gone. No current screen shows
  these rules; rules made on the current Flows page are not affected. To keep an old
  rule, make it again there (Pro). That page has no hotkey, time-schedule, file
  or webhook trigger. WinCommander no longer changes the Windows lid-close
  setting; a value set by an earlier version is left as it is.
- F12 pressed three times still runs the built-in contingency steps, now from a
  small listener of its own. A saved change to that rule is still read (switched
  off, another key or count, other steps). A shell-script or HTTP step now stops
  the run at that step, and a rule moved to another trigger or given conditions
  is left off. The Ctrl+Shift+Q panic hotkey is unchanged.
- Flows (Pro): battery, Wi-Fi network and USB device conditions now read the
  state of the PC, and there are editors for the Wi-Fi and USB ones. A rule
  whose condition cannot be read does not run, and a warning is logged.
  **Run now** works: it runs one rule through the same conditions and safety
  checks as its trigger, and asks first if the rule changes the PC. A saved
  camera trigger is turned into the matching Privacy Shield trigger; unknown
  camera events are refused. Wi-Fi names with non-ASCII characters or `?` count
  as unreadable, and "any USB device" also matches built-in USB devices. Not yet
  tried on real devices.
- USB Protection (Pro): a new switch, **Also block removable storage by Windows
  policy**. It is experimental, off by default, and **not yet tested with real
  devices** or in an installed build. It asks Windows to deny reading and
  writing removable disks to every user, trusted drives included, so it cannot
  be used with the USB allow-list. The switch can be turned on only with Pro, an
  active licence and USB Protection armed. While a licence is active, an
  administrator lock refuses changes away from the locked value. The app asks to
  lift a block it recorded when USB Protection is turned off, or when the
  licence check answers "not licensed". Lifting needs no licence, and a failed
  lift is reported. Encrypted volumes mounted as removable drives may be blocked
  too. Keyboards and mice are not targeted. Whether a drive that is already
  plugged in loses access at once is not verified.
- USB Protection (Pro): the **New keyboard approval** switch and its **Approval
  window** are now saved; before, both were dropped on save. The switch shows
  the state the approval gate reports, so it reads off after USB Protection is
  turned off. Not tried in the desktop app or with a real keyboard.
- Privacy Shield: the detector now asks the runtime installer's Python lookup
  first. When the app runs elevated, it starts only a Python that passes the
  installer's trust check. A PC whose only Python 3.12 is a per-user install
  then reports the AI runtime as unavailable; installing or repairing the AI
  runtime sets up a machine-wide Python. If a machine-wide and a per-user Python
  both exist, the machine-wide one is used and may need a runtime repair.
- USB wipe approval (library code only, no behaviour change): the shared library
  can now issue and check a token that names the wipe scope, and has a device id
  type derived from the firmware system UUID. Nothing in the app calls it yet.
- Local service: connections that have not yet sent Hello are now counted per
  account, before a global slot is taken. The caps are the ones that apply
  after Hello (8 connections, 16 for an elevated or SYSTEM account). The global
  limit of 32 is unchanged. See [SECURITY.md](SECURITY.md).
- Privacy Shield: the force stop ends the detector through a process handle it
  opened and checked.
- Privacy Shield: the 7-day capture clean-up now works only on the real capture
  folder and removes only the detector's own files (`clip_*` and
  date-and-time-named). It skips the folder if it, or its parent, is a link.
- Privacy Shield runtime install: every Python package, including `pip`, is
  installed from a requirements file with exact versions and SHA-256 hashes
  (`--require-hashes`, wheels only). Install, repair and retry resolve to the
  same files. The set covers 64-bit Python 3.12 only; other setups fail instead
  of installing unpinned packages. Installing one package now installs the whole
  set, which can change versions already in that Python (for example NumPy 2.x
  to 1.26.4). Python itself is not pinned (next entry).
- Privacy Shield runtime install: an existing Python 3.12 is used only if the
  interpreter, the folders above it, its library folders and the libraries
  beside it can be changed only by SYSTEM, Administrators or TrustedInstaller,
  and the interpreter has a valid Python Software Foundation signature.
  Otherwise the installer installs Python machine-wide with winget. A per-user
  Python install is not used by this step.
- RAM-disk engine installer: it now runs only if the signer's common name is
  exactly the expected publisher name, and the signature is valid.
- Wording only, no behaviour change: secure delete, crypto-erase, lockdown and
  cleanup texts no longer promise that data can never be recovered. They say
  that overwriting is best effort on SSDs, and that backups, shadow copies or a
  saved recovery key may still hold or unlock the data.
- Reboot-to-USB wipe trigger: the targets and the arming flags are read once
  when the trigger fires, and the stages run on a blocking thread.
- Duplicate finder: a new scan removes workspaces left by interrupted scans. A
  standard user is no longer refused removal of every file because another
  profile's folder cannot be opened: that folder is checked from its parent's
  listing and stays protected, and anything that cannot be verified is still
  refused.
- The machine-state lock now asks Windows only for the access it uses (wait and
  release), so it works when the lock was created with a restricted access
  list.
- System Cleaner install: if winget reports that the download did not match its
  published hash, the install now stops with that message. The hash check
  always stays on.
- OneDrive removal: the temporary deny entry on the OneDrive folder is now
  removed afterwards (before, an allow entry was added and the deny stayed).
- Fleet agent loop (`fleet-agent-core`): in builds with the `required-hybrid-tls`
  feature, `spawn_fleet_client` uses the hybrid-only client (TLS 1.3, only the
  `X25519MLKEM768` group, HTTPS only, no redirects). If that client cannot be
  built, the loop does not start. Without the feature nothing changes.
- App-permission defaults: presence sensing is now shown as unavailable, with a
  reason, for a single account, for Windows builds before 25000, for editions
  other than Pro, Enterprise, Education and IoT Enterprise, and when Windows
  does not report its build or edition. A change that WinCommander already made,
  or that was interrupted, can still be restored or cancelled. The reason text
  is not yet shown in the interface.
- Release and tests (no product code): the release check now expects the 3.7.0
  scheduled task names; new fixture tests cover the RAM-disk installer signer
  check, the Python trust check, the update-restart policy and the Privacy
  Shield package lock. Three unused GitHub workflow files were deleted.
- Documentation updated before 3.7.0 (managed deployment, policy, links).

## 3.7.0 (released 2026-12-21)

The main changes after `0739a9f9` (2026-12-08), through `67366f8b`. Fixes that
also appear under Unreleased below are described there in more detail. The
commit actually tagged and released as `v3.7.0` is `92724465`, 8 commits past
`67366f8b` — Vault access repair, the System Cleaner install hash check,
machine-state-lock access scope, duplicate-finder profile checks, Privacy
Shield capture retention and the detector stop path, the pre-Hello
pipe-connection limiter, and read-only-folder shred — not itemized separately
below; Pro's compatibility check ran against `67366f8b`, not against these 8.

- Active Directory rollout: `--provision` runs an unattended update, Pro
  install, licence activation and enrolment from a shared folder.
- Policy by Group Policy or Fleet, Group Policy first, with new ADMX/ADML
  templates. Locked switches name their source and writes to them are refused.
  Pages can be hidden, staff can be held to Casual and Guided, and an
  administrator can unlock the app for one session through the Windows prompt.
- New policies: enforced hosts blocklists and firewall port blocks, applied by
  the service with nobody signed in; keeping Wi-Fi Guard on while the app runs with Pro.
- `--policy-report` prints every policy and what it locks as JSON.
- New Social media blocklist. The EaseUS and Wondershare lists can now be
  switched on from the Network panel.
- Dev Tools is hidden by default, with Productivity, Saved Sites and Flows.
  Upgrades from 3.6.x hide all four once.
- Clipboard features are offered to the Secure profile only. Service Profile is
  offered by Fix All only to Secure + Expert.
- Fleet's Remote Desktop block now shows in the app as a lock that can be lifted.
- File-name search in the service hides names under folders you cannot list.
- Secure erase of registry keys and values now removes them.
- Uninstall also removes leftover Fleet policy values, mode flags and renamed
  shortcuts.
- No more paid-feature warnings at startup without a licence.
- Updated locked dependencies for published security advisories.

## Unreleased

- On an enrolled PC, content rules that your organisation publishes through
  Fleet now start the clipboard watcher even when the PC's own switch is off.
  In that state it notifies and reports, and never changes the clipboard;
  [TRANSPARENCY.md](TRANSPARENCY.md) section 6.1 has the details.
- A policy applied by Fleet in the background now reaches open windows at once.
- Uninstall now also removes the Fleet policy values it used to leave under
  `HKLM\SOFTWARE\ServaLabs\WinCommander\FleetPolicy`, the `HiddenMode` and
  `CalculatorMode` flags under `HKLM\SOFTWARE\WinCommander`, and a Start Menu or
  Desktop shortcut named for the edition ("WinCommander Pro"/"WinCommander
  Free") that points at the install folder or at nothing. Group Policy's key,
  the licence records and the undo snapshots for applied tweaks are kept.
- File-name search in the WinCommander service no longer returns the name of a
  file or folder whose parent folder you cannot list. Windows makes that check
  as you, only for the folders a page of results needs, and any doubt hides the
  name. Administrators are unaffected. Names of files you can list but not read
  are still shown, and a shown path can still contain the name of a parent
  folder you cannot list; [SECURITY.md](SECURITY.md) lists what remains.
- On a PC joined to an Active Directory domain, WinCommander no longer writes
  or removes a policy value that a domain Group Policy Object controls. The
  change is refused with the name of the Group Policy Object, and is also
  refused when the PC's Group Policy results cannot be read. This covers the
  tweak and privacy controls, app access and Remote Desktop redirection;
  [WEAKNESSES.md](WEAKNESSES.md) lists what is not covered. PCs that are not on
  a domain behave as before. A PC outside a domain is no longer refused just
  because Windows Management Instrumentation cannot answer.
- Secure erase of registry keys and values now works. It did nothing for any
  registry target, so features that remove registry entries through it (Windows
  Update re-enable, classic context menu, OneDrive removal, Explorer
  Home/Gallery, IPv4 preference, notification and telemetry resets) left them
  in place while reporting success. It now overwrites and deletes the entry,
  reads it back, and reports an error if it is still there.
- Changing Remote Desktop redirection, and the "Post-update cleanup" task, no
  longer remove the other values stored in the policy key they write to.
- The tweak that turns off background Group Policy refresh is refused on a
  domain PC.
- Device details: the domain field is now empty on a PC that is not joined to
  a domain (it used to hold the workgroup name), and local accounts in the
  Administrators group are now marked as administrators (the check compared
  names that never matched).
- Clipboard features are now offered to the Secure profile only. The Casual
  profile no longer shows Disable Clipboard History, Disable Cloud Clipboard
  Sync or the Paste Monitor card (the other Monitor cards stay), and Fix All
  and Needs Attention no longer list them for Casual. A Paste Monitor that
  was already switched on keeps running; only its card is hidden.
- Faster throughout. Actions that run through Windows PowerShell start in
  about a third of the time, the dashboard no longer starts PowerShell every
  ten seconds for its Defender and Windows Update readings, and saving a
  setting no longer repeats a quarter-second key derivation. Background checks
  that find nothing new no longer redraw the interface. Measurements and their
  limits are in [PERFORMANCE.md](PERFORMANCE.md).
- After three minutes without input the app pauses background refresh and
  shows a small notice; the page you are on stays visible and resumes when
  you move the mouse. Status readings also stop while the window is hidden in
  the tray. Protection features that work in the background are unaffected.
- File search shows icons for common document, image, media and archive
  types without starting a process per file. The USB monitor does far less
  work while nothing is plugged in or removed. Opening the service and
  scheduled-task lists no longer freezes the window while Windows answers.
- The startup animation now lasts under a second (it used to hold for about
  2.5 seconds, longer with a long custom company name).
- A machine-wide fix now stops if the PowerShell process is not elevated when
  it starts. The check existed but did not stop the script.
- The app no longer saves the last opened panel; it always opens on the
  dashboard, as before.
- Scheduled erase no longer includes event log clearing, shadow copy deletion
  or NTFS change journal reset (category ids `eventLogs`, `shadowCopies`,
  `ntfsJournals`). A saved schedule that names one is skipped with a log line
  and an existing task is disabled; nothing fails.
- Scheduled tasks now live in the `\WinCommander\` Task Scheduler folder with
  names that start with `WinCommander` (for example `WinCommander Sign-in
  Startup`). Setup migrates the old `SM-*` tasks and removes the old entries.
- Free no longer includes the tweaks that turned off Windows security audit
  logging (`Disable-AuditLogging`) or PowerShell script-block and module
  logging (`Disable-ScriptBlockLogging`). The restore commands
  (`Enable-AuditLogging`, `Enable-ScriptBlockLogging`) remain and no longer
  need a licence, so anyone who applied the old tweaks can undo them.
- Removed the unused `productivityEngineStealthEnabled` setting. Older
  settings files that still contain it load normally.
- Added [TRANSPARENCY.md](TRANSPARENCY.md): what runs on the PC, what Fleet
  can and cannot do, and how the anti-coercion features work.
- Privacy Shield: the card no longer says "100% on-device". Video and
  screenshots leave the device only if you turn on "Send incident captures to
  Fleet", and the card now says so.
- Browser Hardening (Edge, Chrome, Brave, Firefox and others) is no longer in
  Needs Attention or Fix All. It writes managed browser policies (sync off,
  third-party cookies blocked, "managed by your organization") and installs
  extensions, so it is now applied only from its Privacy card.
- Turning an extension off in Browser Hardening now removes it, and hardening
  installs only the extensions that are switched on. Since v3.5.2 every
  extension was installed and the switches had no effect.
- Taskbar Debloat no longer moves Start and the taskbar to the left, and no
  longer writes the Widgets, Feeds and Chat machine policies that removed
  Widgets for every user and greyed out the Settings switches. It now hides
  the buttons for the current user only (all user profiles only when Fix All
  runs for all users), and removes those machine policies when they still hold
  the value an earlier version wrote. End Task on Taskbar follows the same
  scope. If Windows refuses to hide the Widgets button, the fix reports which
  value was refused instead of reporting success.
- Disable Bing Search also sets the per-user `DisableSearchBoxSuggestions`
  policy, which Windows 11 needs to hide web results; this also hides recent
  searches in File Explorer. It is reported as fixed only when both values
  are set, and undoing it keeps the policy while Remove Copilot & AI is on.
- Disable Consumer Features now works on Home and Pro: it turns off silent and
  preinstalled app installs for the current user, writes the
  `DisableWindowsConsumerFeatures` policy only on Enterprise and Education
  (the only editions that honour it), and is reported as fixed only when one
  of these is in effect. It no longer turns off all content delivery
  (Spotlight) or writes misspelled `SubscribableContent-*` values; undo
  removes those values and restores content delivery left off by an earlier
  version.
- Block Anonymous SAM Enumeration, Block WDigest Credentials, Block Legacy
  NTLM and the Dev Home/Outlook auto-install block no longer report "Windows
  did not apply this change" after succeeding. They returned the status
  `blocked`, which the dashboard, Fix All, Auto Heal and saved settings all
  read as a refused change, so the state was not saved and Auto Heal retried
  them forever. They now report `applied`. Receipt statuses are classified by
  one shared contract (`backend_status_contract.json`) used by the dashboard,
  Fix All and the flow/settings checks; a test fails when a script returns a
  status the contract does not list. Results that mean nothing changed
  (`unsupported`, `skipped`, `no-gpu`, `unverified`, `rolled_back`,
  `cancelled`) are no longer saved as applied.
- The selective crypto-erase picker and the self-destruct BitLocker target
  list now load BitLocker volumes. `Get-BitLockerVolumes` returned a JSON text
  that was encoded a second time, so the picker showed "Windows did not return
  a BitLocker volume list" and the target list stayed empty.
- The Activity Reduction switches (BAM, ShimCache, error reporting,
  Reliability Monitor and the others in that module) and Remove App History
  Traces work again. The module used the PowerShell 7
  `?.` operator, so Windows PowerShell 5.1, which runs the backend, rejected
  the whole file. A test now parses every backend script with Windows
  PowerShell 5.1.
- Productivity, Saved Sites, Flows and Dev Tools are hidden again on a new
  install, for both personas (Casual and Secure) and both interfaces (Guided
  and Expert), until you set them to "No" under Secret Settings > Borrowed Mode
  > Panel & feature visibility. Since 3.6.0 the default list of always-hidden
  panels was empty, so new installs showed them, and that empty list was saved
  as if it were your own choice, so reinstalling did not hide them either. On
  upgrade from 3.6.x all four are hidden once more. Any other panel you hid
  stays hidden, and a panel you reveal after the upgrade stays visible.
- Disable Remote Assistance, Disable clipboard history and Block Low-Level
  Disk/Memory Access Tools are now shown only with the Secure persona and the
  Expert interface. Casual users no longer see them in Windows Settings, search,
  Needs Attention or Fix All, and Auto Heal no longer applies them for Casual
  users. Disable Remote Assistance is never part of Needs Attention or Fix All;
  it stays a manual switch.
  Needs Attention, Fix All, automatic Fix All, drift repair and Auto Heal now
  offer only settings you can see in the panels with your current persona,
  interface (Guided or Expert), selected feature areas and licence. Guided users
  no longer get Expert-only Windows Settings (for example Security & Apps,
  OS & boot, Exploit protection and Windows Server rows) or Browser Hardening.
  Remove Copilot & AI now has its own card in Windows Settings > Security & apps
  that every interface shows, so Guided users still see it and Fix All still
  offers it. Privacy rows appear only when Privacy controls are selected, and paid rows
  only with a licence. Switching from Secure to Casual or from Expert to Guided
  removes hidden items at once, including from a Fix All that is already
  running. A setting your organisation locks under managed policy is still
  repaired. The privacy and cleanup scores now count only settings you can
  use, so switching on everything you can see reaches the top score.
- Fix "Settings failed: Failed to apply patch: invalid type: string ...,
  expected a sequence" and the matching Auto Heal warning on PCs with exactly
  one connected network adapter, or only a tunnel adapter (WireGuard,
  Tailscale) connected. The system probe now always reports MAC addresses as a
  list and leaves out tunnel adapters' empty addresses, and settings accept a
  single address written by an earlier version instead of rejecting the write.
- System probe: a disk, account or BitLocker volume that Windows reports with
  a blank name, or a single disk or account, no longer makes every probe and
  first-run settings write fail. Accounts in the local Administrators group are
  now shown as admins on every Windows language, NVMe and other SSDs are no
  longer reported as HDD (disks Windows cannot classify show as Unknown), and
  last sign-in times are stored in UTC as labelled.
- "Show Recycle Bin on Desktop" no longer appears in Needs Attention on a new
  Windows profile, where the Recycle Bin is shown by default. Desktop icons
  hidden outside WinCommander are now reported as hidden instead of keeping
  their last shown state.
- The dashboard system information always returns its disks as a list, also
  on PCs with a single fixed drive.
- Block Telemetry no longer sets Microsoft Defender's cloud-protection policy
  (`SpyNetReporting`, `SubmitSamplesConsent`). Through v3.6.9 it did, which
  turned off Cloud-delivered protection and Automatic sample submission and
  locked both switches in Windows Security as "managed by your administrator".
  Turning Block Telemetry off still deletes those values. Updating removes
  them once when they match exactly what WinCommander wrote (the same values in
  a user hive, which Group Policy never writes, plus MRT reporting off); any
  other Defender policy is left unchanged, and on a domain PC so is a value a
  Group Policy Object owns.
- Block Telemetry (part of Fix All) now changes only telemetry. It no longer
  turns off Office connected experiences (Designer, Editor, Translator, online
  pictures and templates) or makes Office show "managed by your organization",
  no longer sets the Advertising ID policy, "most used apps" tracking,
  Tailored Experiences or Start suggestions and silent app installs (each has
  its own toggle), and no longer disables the troubleshooting, error reporting,
  device management push, media sharing or Visual Studio diagnostics services
  or the startup-app and compatibility-database tasks. It still sets the
  diagnostic data policy, stops DiagTrack, turns off CEIP and compatibility
  telemetry tasks, error-report upload, Office telemetry and feedback, and
  PowerShell telemetry. Turning it off removes exactly those values, plus the
  ones earlier versions wrote that no other toggle uses; values, tasks and
  services another toggle that is still on shares are left in place, and the
  troubleshooting and error reporting services earlier versions disabled are
  set back to Manual.
- Disable Office Logging is hidden and not offered by Needs Attention or Fix
  All on PCs without Microsoft Office, and no longer creates Office policy
  keys there.
- Location now reads and writes the Location services master switch where
  Windows keeps it (the `Status` value of the Geolocation service
  configuration). A clean Windows install no longer shows location as unknown.
- Packages & Apps: REMOVE EDGE now unlocks Edge's own uninstaller the way
  current Edge builds require, checks afterwards whether Edge is really gone
  and reports the reason when it is not (it used to report success and hide
  the button whatever happened). WebView2 is never touched. App installs
  still run in parallel (four at a time), but an app waiting for another
  app's installer to finish no longer uses up its own time: each app gets 14
  minutes for its own download and install, not counting the wait, so a large
  batch no longer reports "timed out" for apps that were only queued. Visual
  C++ "newer version already installed" and "restart required" results count
  as installed, an install that runs out of time is checked against what
  Windows has installed before it is reported, a "no package found" result is
  no longer shown as "already installed", and the summary counts already
  installed apps separately from new installs. Installers are no longer re-run
  for packages that are already installed, and an installer hash mismatch is
  no longer retried with the hash check turned off.
- Fix All: "Remove Copilot & AI" no longer fails with "Windows did not apply
  this change" when the Copilot policy was applied but an optional step (for
  example a locked Photos settings file) did not finish; those steps are listed
  as warnings, and a real policy failure names the Windows reason. "Disable
  System Traces" is confirmed from its boot-time trace and task settings, so a
  trace session that its Windows service keeps running (Diagtrack-Listener) no
  longer leaves it unconfirmable; still-running sessions are reported, and a
  failed write names the logger or task instead of "could not be confirmed".

- Fleet: camera availability is reported on its own whenever it changes, so a
  device with no camera (or used over Remote Desktop) no longer shows "Not
  reported" in Fleet. A Privacy Shield request that cannot run in the current
  Windows session now ends with a clear reason instead of waiting forever, and
  a local settings change (for example microphone access) is sent to Fleet
  right away instead of on the next one-minute posture push.

- Fix a Vault unlock or rename leaving the password, hidden-volume protection
  password or keyfile paths in desktop memory when the WinCommander service
  could not be reached (service stopped, no handshake reply, or service
  identity check failed). The request is now wiped on that failure, as it
  already was after a successful send. The desktop app now also wipes its own
  copy of the hidden-volume protection password once the request is built.
- Share Safely: file-type detection for the report now comes from the
  `wincmd-filetype` crate, the same table the Pro cleaner uses, so a file's
  reported reason matches what the cleaner decided. It also recognises RF64
  WAV, AVIF files whose major brand is `mif1`, FLAC with a leading ID3 tag,
  MP4 files with a 256-byte `ftyp` box (no longer "icon"), other OpenDocument
  kinds and `.mka`, and treats text with inline SVG (for example `.tsx`) as
  text.
- System Cleanup: a card whose clear scheduled in-use files for deletion at
  restart now shows "pending; verify after restart" for every category, not
  only App Launch Cache, and a clear that deliberately left protected or in-use
  items in place shows why instead of "Failed". Scan fixes: Adobe Recent Files
  counts Reader's per-document `cRecentFiles\cN` entries (it always showed 0);
  DNS Cache no longer counts hosts-file names or the reverse records Windows
  derives from them, which it reloads straight after a flush (the card could
  never reach 0); Geolocation counts per-app usage times instead of the
  location permission settings; Embedded Browser Cache never lists or clears
  WinCommander's own WebView profile; Wi-Fi shows "Not applicable" when the
  WLAN service is not running and no saved profiles exist. The
  browser clear may run up to 15 minutes before the app reports an unknown
  outcome (was 120 seconds). Inactive User Protection Metadata is scan-only,
  matching the backend, which refuses that removal.
- System Cleanup scheduled tasks (single-card and Auto-set), found by running
  real schedules through Task Scheduler on a Windows Server 2025 VM:
  - Files another process or the kernel holds open are scheduled for deletion
    at restart (the restart request passed "" instead of NULL and was refused).
    A live kernel trace log that even that refuses is reported as limited
    coverage, not a failure.
  - Recycle Bin no longer reports failure on an empty bin.
  - Event Logs treats read-only channels (e.g. LiveId) as limited coverage.
  - SSH State no longer fails when the Windows SSH agent is stopped.
  - Remote Access Logs clears the same sources as its scan (AnyDesk
    `connection_trace*.txt`, machine-wide TeamViewer).
  - Geolocation clears per-app usage times in each signed-in user's hive and
    keeps location permissions.
  - Embedded Browser Cache no longer aborts at Windows' legacy junctions
    (it never cleared anything before), never touches WinCommander's own
    WebView profile, and removes an in-use profile at restart as a whole.

- Share Safely (Scrub Meta): the results keep the two-column grid of file
  cards, but each card's "Will remove from this file" section is now one
  dropdown instead of a separate dropdown per kind of data. Collapsed, it
  shows how many items will be removed and a per-kind summary ("Camera &
  device 2 · Dates & times 1 · Author & edits 1", kinds that could identify
  you in red); expanded, it lists every removed property under every kind at
  once. The examples found in the original and the GPS location stay visible
  on every card. Up to three files start open; larger batches start collapsed
  (except a file that still holds data), with "Expand all" / "Collapse all" in
  the File details header, and show 50 files at a time. In the "files not
  cleaned" list a file's reason now sits on its own full-width line under the
  name, so a long reason no longer wraps into a narrow column.
- Fix Share Safely (Metadata Scrubber) failing with "Pro worker busy; request
  not sent" when previewing or scrubbing a large folder such as Pictures. All
  paid features shared one Pro worker, and a new request gave up after 30
  seconds if that worker was still busy. That happened, for example, when the
  dialog was closed during a long scrub and reopened, because the earlier scrub
  keeps running. Scrubs now have their own worker. Other Pro features no longer
  wait behind a scrub, and a scrub no longer waits behind them. A second scrub
  waits up to 5 minutes for an earlier one to finish, because both may change
  the same files. A large folder is no longer cut off after 3.5 minutes. Free
  now lets Pro run a scrub for up to 4 hours, and waits as long as files keep
  finishing, giving up only after 3.5 minutes with no file finished. A scrub
  that may have started is still never repeated
  automatically. When Pro is still busy, the message now says so in plain
  words: "WinCommander Pro is still finishing another task. Try again in a
  moment." For a scrub it says an earlier metadata scrub is still finishing.
- Fix the Share Safely report listing Windows folder files such as
  desktop.ini as "named .ini but is really MP3". Files Windows keeps in
  folders on its own (desktop.ini, Thumbs.db, ehthumbs.db, and any file that
  is both hidden and system) are now left out when a folder is scrubbed; one
  you pick directly is still included. Pro's temporary scrub folders are left
  out too. A text file saved as UTF-16 is no longer mistaken for an MP3.
- Fix the Share Safely report listing Git repository files and text files as
  "Unsupported format": scrubbing a Documents folder named every file inside
  `.git` (`config`, `HEAD`, `hooks\*.sample`, objects) and a UTF-16 `Default.rdp`
  as not cleaned. Folder scrubs now leave out `.git`, `.svn`, `.hg`, `.bzr`,
  `node_modules` and `__pycache__` folders entirely, so "Replace originals" can
  never rewrite a file inside a repository or package cache; a folder or file
  you pick directly is still included. A file of a type the scrubber does not
  know (no extension, `.rdp`, `.cfg`, `.sample` and similar) whose start reads
  as text (UTF-8 without NUL bytes, or UTF-16 with a byte-order mark) now
  counts as nothing to remove. Binary files of an unknown type, and text
  formats with author or location fields of their own (HTML, SVG, RTF, email,
  XMP, GPX, KML), are still reported as not cleaned. Matches Pro.
- Fix RAM disks being writable only by the Windows account that created them:
  other users on the same PC saw the drive (for example "TEMP (R:)") but got
  "You don't have permission to save in this location". An NTFS RAM disk made
  from Secure Storage or by the Startup RAM disk switch now gives every
  signed-in account (Authenticated Users) Modify on the drive and everything
  saved in it, with full control for SYSTEM and Administrators. Nothing is
  granted to Everyone or anonymous logons. A RAM disk an older build already
  mounted gets the same permissions the next time WinCommander reuses it.
- Fix a drive letter (for example T:) staying "in use" after a Vault was
  closed. When a Vault is dismounted from another session, or the volume
  closes, Windows can keep the letter linked to a volume that no longer
  exists in the logon that mounted it. That logon may still be signed in or
  disconnected. Mounting to that letter then failed with "already in use",
  even though no drive showed in File Explorer. The service now frees any
  letter whose link points to a Vault or RAM disk device that no longer
  exists, in any account's logon, with no sign-out needed. It does this when
  the service starts, before choosing or mounting a letter, after a mount,
  and after every dismount, including failed, forced and logoff/disconnect
  dismounts. Dismount also removes the letter in the logon that mounted it.
  "Check and free unavailable Vault letters" does the same in one click and
  reports, for example, "Freed T: (left over from SERVAULT\King's closed
  vault)". A letter that stays blocked now says what holds it: a mounted
  encrypted volume, the WinCommander RAM disk, a Windows volume, a network
  drive or a subst folder. It also says which account holds it and whether
  that account is signed in, disconnected or signed out. Only administrators
  see other accounts' names. Live volumes, the RAM disk, Windows volumes,
  network drives and subst folders are never removed. Secure Storage also
  lists another account's Vault that is still held after that account signed
  out or the volume closed, with no path and no dismount button.
- Share Safely (Scrub Meta): the "files not cleaned" panel is open by default
  instead of hidden behind a small chevron (where it could also show an empty
  box). It names every file with its type icon, folder and reason
  (unsupported format, type mismatch, in use by another app, no permission
  and so on), grouped by reason, 50 at a time; files with nothing to remove
  are listed but not counted as "not cleaned". With more
  than one folder selected the results are shown per folder, each a
  collapsible section with its own status ("Ready — 36 files, 30 to clean,
  6 nothing to remove"). Each file card shows a file-type icon instead of a
  grey text badge, keeps its explanations behind an (i) button, and groups
  the removed properties by kind (GPS / location, Camera & device, Dates &
  times and so on). The engine line under the
  drop zone reads "ExifTool 13.59 · qpdf 12.4.2 · JPEG, PNG, …" instead of
  the garbled qpdf banner.
- Share Safely now reports every file in a scrub, one entry per file, each
  with its selected folder, extension, real type (read from the file's
  content) and outcome. A file that was not cleaned now says why: an
  unsupported format, a type mismatch (for example a WhatsApp ".jpg" that is
  really PNG), in use by another app, no permission, unreadable, unwritable,
  or a path that is too long. Plain text, CSV, JSON, Markdown, BMP and ICO
  files and empty files count as "nothing to remove", not as failures. A file
  or unreadable folder that the scrub engine skipped without naming it is
  still listed. Results are also totalled per selected folder.
- Fix the Hidden Data Remover version text ("vExifTool 13.59; qpdf version
  12.4.2Run qpdf --copyright to see..."). The version is now the ExifTool
  number, and the ExifTool and qpdf versions are also reported separately.
- Add Rename (Pro), which renames a dismounted vault's file on disk, in the
  same folder, after you enter the vault's current password (and its PIM or
  keyfile, if it uses them). The new name starts as the current file name; a
  name without an extension keeps the current one. Names Windows refuses, a
  name that already exists and an unchanged name are refused before anything
  changes, and checking the password can take about 30 seconds. On success the
  dialog says "Renamed to <name>.", every vault list and Vault Permissions
  refresh because the path changed, and a Quick Mount shortcut for that file
  follows the new path. When WinCommander has noted that a vault has a hidden
  part, its decoy password is refused with "Wrong password. Enter the real
  password for this vault.". The file is renamed with your own Windows
  access, keeps its permissions, and WinCommander's records follow it; if
  they cannot be saved the file gets its old name back. Your own vault can be
  renamed only by you; a shared Vault only by its owner or an account it is
  shared with for editing, not by an administrator outside the share. In
  Vault Permissions both actions are disabled, with that reason, for any other
  account. Rename no longer stores a separate display
  name; names saved by earlier builds still show.
- Change Password and Rename appear once on each dismounted vault row: My
  vaults, the selected Quick Mount vault, and the More (⋯) menu of each saved
  Vault in Vault Permissions, where they are disabled with a dismount hint
  while the Vault is mounted. Mounted rows under Encrypted Volumes and Cloud
  backup no longer show a key button. Under Encrypted Volumes, a More (⋯)
  button at the right end of the Create Volume and Mount Volume row replaces
  the two links and opens either dialog for a vault file you choose, including
  one no list shows; it stays on that row at narrow widths. In Vault
  Permissions, Change Password, Rename, Repair shared
  access, Forget policy and Remove policy moved into the More menu, so each
  saved Vault keeps one line of buttons. Both dialogs size to their content,
  show progress next to their buttons instead of stacked notices, and show the
  header-backup warning only with the new-password boxes.
- Add Change Password (Pro) in the same places. It changes
  the password, and optionally the PIM or keyfile, of a dismounted vault file.
  You enter one current password and press Continue; WinCommander checks it
  first and then asks for the new password, with no vault type to choose. The
  engine tries the hidden and the outer header every time, with the same work
  on every vault, and the password changes the header it opened. A wrong
  password says only "Wrong password.". When the password you entered is the
  real password of a decoy vault, the dialog then asks "Also change the decoy
  password?"; each change says which password changed and that the other one
  still works, a wrong decoy password keeps the real-password change, and only
  that step refuses a new decoy password equal to the real one. Once the real
  password has opened a vault (checked, changed or renamed with it), or
  WinCommander created the vault file with a decoy, the service notes that the
  vault has a hidden part; from then on the decoy password alone changes and
  renames nothing ("Wrong password. Enter the real password for this vault."),
  and a decoy change needs the real password proven again. The note is kept by
  the file's identity, follows a rename and is never shown. A Vault in Vault
  Permissions can be changed only by its owner or an account it is shared with
  for editing; anyone else, an administrator included, is told exactly that. The dialog names a
  missing, locked or inaccessible vault file, and says when the engine kept the
  original header. The service checks that the vault is yours (or one
  WinCommander has no record of), that it is the registered file, and that
  nothing has it mounted. Header backups and copies made earlier still open
  with the old password. Needs a Pro release with the matching password-change
  engine.
- Fix Change Password and Rename refusing a vault path pasted with Explorer's
  "Copy as path" (wrapped in quotes) with "Check the vault file ...". The
  service now reads a quoted path as the same file.
- Fix Change Password and Rename failing with "the vault file could not be
  found or read" for a vault in a folder whose permissions have no entry for
  SYSTEM (for example a folder with inherited permissions removed). The service
  resolved the file in its own SYSTEM token, and Windows' access-denied on that
  folder was reported as a missing file. It now resolves the file, like the
  write proof that follows, in the signed-in account's token, and reports a
  missing file (`vault_file_not_found`), a file Windows refuses to this account
  (`vault_access_denied`) and a file another program holds
  (`vault_file_in_use`) separately. Mounting was not affected.
- Fix WinCommander not reopening after an update. The installer relaunched it
  with the old process's `--elevated-relaunch` marker, so the copy started as
  the signed-in user took itself for a failed elevation and quit. Every
  update, in-app or a setup run with `/UPDATE` (silent, passive or with its
  window), now reopens WinCommander exactly once as the signed-in user: with
  Hide WinCommander on it stays hidden with no window, tray or taskbar entry
  and no UAC prompt, with the Calculator lock on it opens the calculator, and
  otherwise it opens normally (an administrator may get the usual UAC prompt
  once). The Finish page no longer offers a second launch during an update.
- Fix WinCommander reappearing in Start while Hide WinCommander, the
  Calculator lock or Stealth mode is on. An update recreated the all-users
  Start menu shortcut whenever the install predated the shortcut markers,
  and the service then left that new link visible. Updates now add no
  WinCommander shortcut while any of these modes is on (the first update
  after they are off restores a missing one), the service conceals a link
  that appears later and keeps exactly one when the modes end, Stealth mode
  shows the shared "calculator." cover instead of nothing, and the
  Calculator lock alone now also hides WinCommander from Installed apps.
  Microsoft's Calculator is not touched.
- Fix Stealth mode leaving no Calculator shortcut: with Hide WinCommander
  already on, turning the Calculator lock on restored the WinCommander
  shortcuts to the Hide snapshot instead of replacing them, so the Start menu
  and Desktop showed neither WinCommander nor Calculator. The lock now keeps
  its "calculator." shortcuts while Hide keeps the WinCommander ones hidden,
  and each comes off on its own: turning the lock off leaves WinCommander
  hidden, turning Hide off keeps the Calculator shortcuts, and turning both
  off brings the original shortcuts back byte for byte.
- Fix a crash ("thread 'main' has overflowed its stack") in development
  builds the moment Stealth mode, or the cover identity switch on its own, is
  turned on. Saving the cover name now runs off the window thread.
- Add a Stealth mode switch to Secret Settings that turns on the calculator
  lock, cover identity and hide backend apps together. Hide WinCommander is
  its own switch and is not turned on or off by Stealth mode; each of the four
  works alone. Turning on the lock needs a calculator PIN (set in the same
  card; it opens WinCommander from the calculator). Stealth mode stops at the
  first step that fails and offers "Turn on the rest". The card shows a status
  pill and the four protections as one compact row (two columns on a medium
  window, one on a narrow one), each with its own switch and a short
  description; the PIN and cover-name fields sit in the cards that need them,
  and the two hide cards are dimmed with a "Needs administrator" note when
  elevation is missing. A blank cover name uses "Calculator".
- Ask for administrator rights on every normal launch that is not already
  elevated: split-token administrators get the UAC consent prompt, standard
  accounts get the administrator-credential prompt. Cancelling or a failed
  prompt keeps the normal window; sign-in, PIN-cover and disabled-UAC launches
  never prompt. A slow settings read no longer keeps the old non-elevated copy.
- Fix large Vaults (a 50 GB hidden-volume Vault, a 10-15 GB hidden decoy)
  failing with the generic "could not create this Vault" message. WinCommander
  waited only 120 seconds for the service, but a hidden-volume Vault fills the
  whole outer volume with random data. Creating a Vault now waits 120 seconds
  plus 1 second per 10 MiB of outer size (at most 12 hours), and always two
  minutes longer than the service's own limit. A timed-out request is still
  never replayed. The Create step says when a Vault of 2 GB or more can take
  several minutes, and blocks a file Vault that clearly exceeds the free space
  on its drive. Not enough free space, a hidden volume too large for its outer
  volume, a Vault held open by antivirus or indexing, and a timeout now each
  get their own plain message instead of the generic one. The service waits
  the same size-scaled time for the Vault helper instead of a flat 120
  seconds, and a standard-account creation checks free space before it
  creates anything: one copy per drive when the Windows drive and the
  destination differ, two on one drive, instead of two on both.
- Fix an in-place update (`/UPDATE`, including the in-app updater) leaving
  the machine-wide Start Menu and Desktop shortcuts missing. Setup never
  created a shortcut in update mode, so an install whose shortcut was gone
  stayed without one. An update now restores a missing shortcut that no
  earlier setup offered; one the user removed afterwards stays removed, and
  a shortcut parked by hide or Calculator mode is not restored. The first
  update of an install made before this change restores a Desktop shortcut
  that was deliberately removed earlier, once. The release gate now checks
  both shortcuts after setup and after `/UPDATE`.
- Fix Privacy Shield reporting "Camera availability could not be confirmed" on
  a machine with no camera. The camera probe never answered "no camera" inside
  a Remote Desktop session or while Windows camera consent read Denied, which
  is the default on Windows Server; it now treats an empty device inventory
  plus an empty video-source list as a definite no, retries a failed query
  once, and the card then shows "No usable camera detected." only. A genuine
  query failure shows one plain sentence with the refresh icon. Starting Shield
  on a device that is not Fleet-managed no longer requires a single Windows
  session, and a Fleet-managed refusal is worded for people. Backend errors no
  longer show literal quotes. The AI runtime row is hidden while no camera is
  available.- Add an explicit classical release profile (`WINCMD_RELEASE_PROFILE=classical`).
  It builds without `experimental-*` features and skips the post-quantum trust
  gate, matching 3.6.x and the production licence worker; the default profile
  and its gate are unchanged. `release.yml` publishes only under classical, and
  `start-free-release.ps1` now starts that run by default.
- Show a Fleet command's effect in WinCommander within about two seconds. The
  app now re-reads settings and the open panel when settings change or the
  Pro agent reports a finished command, and the Fleet apply loop adopts that
  command immediately instead of at its next 60 second tick. The existing polls
  remain as the fallback.
- Fix the Fleet forensic System Cleanup projections. Shadow copies and NTFS
  journals send Yes/No text instead of an unsupported boolean column; empty
  sources and categories with nothing to report return a zero-row table
  (no phantom size-0 row); a device without mobile broadband returns an empty
  not-applicable Cellular table; a table cut at the 200-row limit reports its
  real total and `truncated`. Process review checks each executable once and,
  like ShellBags, stops at a row cap and a 30 s budget, and ShellBags no
  longer re-scans the whole Bags tree for every key.
- Fix Fleet process review and Amcache views failing on a live device. The Fleet
  collector read Windows PowerShell's stdout in the OEM code page, so one
  non-ASCII value (a signer such as `Baden-Württemberg`) made the whole table
  invalid UTF-8; it now forces UTF-8 like the regular backend runner. When
  Windows has not mounted the Amcache hive, the Amcache view lists its five
  categories as unavailable (counts left out, never zero) with a State column
  instead of failing.

- Let Privacy Shield start locally when the Windows service confirms the
  device is unbound, even if the profile still holds older Fleet settings.
- Request Windows administrator approval when a split-token administrator
  opens WinCommander. Standard users and administrators who decline can
  continue with their current Windows permissions.

- Start the verified Everything client when WinCommander opens and wait for
  its filename index during the first search if it is still loading. File
  Search shows filename and content index failures separately.
- Disable the dashboard camera button when no camera is detected. When a
  camera is detected and permissions are known, show Camera On or Camera Off.
  Privacy Shield shares the manual camera recheck with the dashboard.
- Retry Bluetooth policy checks silently on the dashboard. The control shows
  On or Off once Windows confirms the policy.
- Explain drive letter reservations, mobile broadband requirements, and
  incomplete process details in their respective controls.

- Fix Fleet Connect crashing the app with a stack overflow, and let the address
  be corrected or retried while connected, offline, enrolling or waiting for
  admin approval. Fleet addresses must use `https://`; the panel now says so.
  Windows v2 enrollment is aligned with current Fleet servers; this is covered
  by automated tests, and no live-server acceptance run is recorded here.
- Add a stale-trust repair to the Fleet panel. After a native confirmation that
  names the old and new server, organization and device, the machine's held
  Fleet trust can be replaced when the same device and signer are linked to a
  new server or key. Anything else is refused and reported with a fixed reason.
- Bind the Fleet policy-epoch floor to the enrollment generation, so a first
  epoch from a user-confirmed new generation is adopted instead of being
  refused as not newer. Every adoption now needs the protected service to
  confirm that the epoch's signed generation is the one it trusts; a replayed
  epoch from an older generation, and same-generation rollback, are refused.
  Refusals name the failing condition in the Fleet status. The service now
  persists a confirmed generation and returns it, with the trust generation,
  through its session-helper `get_policy` reply, so the app no longer needs the
  administrator-only trust read. The app and `commander-svc` must be updated
  together: against a service that does not return these fields, adoption fails
  closed.
- Add a remote-command dispatch toggle to the connected Fleet panel (no
  re-enrollment). Turning it off is always allowed; if the running agent cannot
  be reconfigured the panel says so.
- Report Shield status to Fleet read-only (single interactive session, no policy
  applied, nothing acknowledged) when the service or handoff check fails.
- Add pure Shannon-entropy and entropy-delta helpers to `wincmd-shared` for a
  future ransomware-monitor signal. They are not connected to the live monitor.

- Consolidate the two Switch components into `ui/switch.tsx` (Radix, with a
  `size` option for dense rows) and remove `shared/WCSwitch`. The compact
  switches now use the standard track colours.

- Bound the Everything search bar's result-icon cache with the existing
  `FileIconCache` (entry, 8 MiB and age limits) instead of an unbounded map.

- Add the typed service and Pro-gated UI integration for optional Vault cloud
  backup, with explicit consent and automatic uploads while mounted. Requires
  the paired Pro implementation; installed and real-account acceptance remain
  pending before release.

- Merge the `dev` branch into `main` (859 commits) and fix the clippy and unit-test
  failures that came with it. The standard-user evidence-storage regression and
  oversized files are recorded in
  [STATUS.md](STATUS.md#the-2026-11-16-merge-of-dev); gated work stays disabled by default.

- Report RDP idle protection as unverified when only saved settings are available.

- Refuse a service-managed Vault mount when its recorded filename or identity
  conflicts with another known mount, without disturbing the existing mount.

- Show App Launch Cache names and paths only from matching name/path fields;
  version and hash values remain available in local raw details instead of being
  mislabeled.

- Let the connected Fleet agent read the owning desktop session's current local
  arming setting through authenticated IPC, without retaining an armed snapshot.

- Show the last verified Fleet contact from the device status as a historical
  observation, without treating it as the current connection state.
- Show the calculator before any startup animation when its PIN gate is active,
  including when an open window is locked again.
- Handle temporary settings-service contention and concurrent settings migration
  more reliably, while preserving saved settings and startup security checks.
- Detect camera hardware separately from camera privacy permissions on the
  Dashboard, and show an unknown state when detection cannot be confirmed.
- Run independent Dashboard Fix All repairs three at a time while keeping
  installers and conflicting maintenance operations ordered.
- Simplify cleanup cards and detail tables, hide wholly empty columns, move
  pagination above results, and place disk-analysis item details in the selection
  bar. Distinguish disabled clipboard history and protected process details from
  scan failures, skip folder junctions during database-trace scans, and verify
  schedule changes without retrying unrelated upgrades.
- Expand local clipboard detection with scored secret and identifier checks,
  per-detector controls and content-free explanations. Optional contact checks
  start off. Paid clipboard masking preserves unrelated text and rechecks the
  current clipboard before replacing matched spans; alert cooldowns never
  suspend protection of a newly copied value.
- Share bounded content-rule contracts with managed devices while retaining
  source-specific reporting, signed service verification and compatible epochs
  for older clients. Detection results contain categories and counts, not text.

- Refresh saved Wi-Fi profiles after failed or partial cleanup and mark results
  stale when verification fails, instead of leaving an apparently current list.
- Improve cleanup account scoping, partial scan details, protected recurring
  schedules and independent post-cleanup read-back. Preserve individual schedule
  ownership and require explicit consent for sensitive recurring cleanup.
- Flow activity distinguishes failed, simulated and unknown outcomes; commands
  with failed or unfinished receipts no longer appear completed. Manual execution
  remains unavailable until actions can actually be run through that path.
- Verify adopted settings and saved application inventory, share process-elevation
  observation, and retain authenticated service-peer identity across requests.

- Extend neutral Fleet wire contracts with device-command metadata, detection
  timing, approved-id cleanup selection and explicit unknown browse status.
  Sensitive-finding wire support remains an optional, default-off feature.

- Add category/detail maintenance workspaces, developer and AI-cache groups,
  explicit project-folder cache review, duplicate selection preferences, and
  bounded local operation history. Refresh application and privacy review
  layouts while retaining their existing guarded operations.
- Add disk-analysis sunburst and treemap depth controls, navigation history,
  large-file filtering, scan progress/cancellation, and partial-result notices.
  Label logical sizes explicitly and require a fresh analysis after deletion.
- Privacy Shield now honors separate notification choices for look-away/no-face,
  multiple faces and phone detection. Changing blur or detector timing while a
  Fleet-managed session runs reapplies the local detector settings; device
  status still requires a current native observation to confirm the result.

- Hidden backend commands now rebuild Windows PowerShell's module search path,
  preventing inherited PowerShell 7 modules from breaking permission checks.

- Bluetooth now uses Windows policy only. Adapter disabling and its background
  worker are removed. The compact control verifies policy results, reports
  unsupported or managed systems explicitly and uses in-app notifications.
  Existing device-change records are preserved for manual administrator review.
  Server 2025 and later now check the installed policy provider instead of
  being rejected solely because they are Windows Server. Service changes
  preview affected dependencies and save settings before applying; a collapsed
  view compares snapshots, excluding driver settings from the service profile.

- Setup refreshes recognized Scrub metadata menus for signed-in Windows users,
  so a previous installation path does not keep launching an older scrubber.
  Disabled and unrelated menu commands are preserved; offline accounts finish
  refreshing when they start the installed app.
- The log viewer recognizes current encrypted records and startup migration
  preserves them without encrypting them a second time.

- Manually saved Wi-Fi SSID/BSSID identities now persist to local settings, so
  periodic policy reconciliation and app restart cannot discard them.

- Automatic app updates retain an in-session two-attempt limit even when a
  stale settings snapshot would otherwise reset the retry count.
- Port Guard groups repeated observations without discarding raw history,
  wraps narrow tables and keeps detailed guidance in info buttons. Firewall
  actions require verified Windows read-back from the matching Pro update.

- Trust Store Audit runs its read-only Windows scan without opening a console
  window and avoids module conflicts when launched from PowerShell 7.

- Wi-Fi Guard moves connection, alert-history and reporting explanations into
  info buttons while keeping status, alerts and errors visible.

- Port Guard presets no longer show outgoing-service reference buttons or empty
  categories. Existing saved watches and firewall rules are unchanged.

- USB observation matches Windows device identities correctly, associates volumes
  by their physical device, and refreshes watcher health and transfer totals.
  The timeline distinguishes current sessions, observed mounts, and verified
  manual policy actions. Pro must also be updated for verified block/allow receipts.

- Secure Storage wraps long Vault paths and errors within the card. Narrow cards
  place paths and actions on separate rows, keeping controls reachable without
  horizontal scrolling.
- Silent startup avoids a redundant Windows capture-setting call while retaining
  verified capture-protection changes in either direction.
- Machine-wide Vault cleanup no longer requires an interactive Explorer session.
  This prevents completed dismounts from leaving cleanup records that block
  later mounts. Matching Pro and service components are required; changed mount
  identities remain protected from stale recovery records.
- Vault components verify compatibility in both update orders before mounting,
  preventing a newer component from starting work an older component cannot clean up.
- Secure Storage preserves the specific mount-identity error when its drive
  list cannot be verified, instead of showing only a generic refresh failure.

- Secure Storage access errors distinguish Windows file permissions from Vault
  ownership and explain where the authorized owner can review access, including
  containers moved between PCs.

- Silent sign-in now enforces the native hidden window state before startup
  work begins. Opening from the tray still restores a maximized WinCommander
  window after the interface is ready.

- Personal Vault dismount skips Syncthing when the account's container is confirmed
  unbound. Bound or unresolved sync state still requires a confirmed pause; retained
  mounts and interrupted setup preserve that distinction across service recovery.
- RAM disk creation reuses a matching mounted ImDisk volume and removes stale
  copies without clearing the live drive letter. The service reconciles legacy
  768 MB TEMP disks on R: when it starts.

- Administrator sign-in uses the installed elevated startup route directly;
  background launches stay hidden and manual launches retain the elevation handoff.
  Installer reconciliation preserves startup opt-outs and removes only owned legacy
  routes. Early open requests wait for painted content, and a failed renderer gets
  one bounded recovery without displaying a blank window. The restored 3.6.4 splash
  animation is unchanged.
- Restored Stego video backup, container attachment, extraction, and snapshot
  refresh. Ordinary mounts retain existing Windows permissions and do not open
  the retired account-repair prompt. Fleet access restrictions remain unchanged.
- Stego backup replacement and refresh preserve explicit confirmation through
  the desktop-to-Pro interface; malformed confirmation values are rejected.
- Secure Storage reports recovery permission failures through the active mount
  dialog, without a competing raw-error toast or an account-repair retry.
  Existing Windows permissions may still block access.
  Post-mount drive and inventory checks have bounded waits and never turn an
  unavailable observation into a successful mount notification.
- Secure Storage refreshes visible mount status and prevents older responses from
  restoring stale rows. Refresh stays disabled while requests are running.
  Windows container-path prefixes are removed for display; unknown paths are
  labelled unavailable. Dismount errors wrap beneath the row instead of inside
  the action buttons, and attention dialogs fit smaller windows.
- Normal Vault workflows use service-authorized inventory and dismounts. Ordinary
  machine-wide mounts require an elevated administrator; shared Fleet mounts
  also require policy access. Private mounts remain owner/session-only. Unknown
  mount identities are preserved and reported, never guessed or silently removed.

- Standard-user startup retains strict service identity verification while
  allowing the connecting account to query the service's process identity.
  The bounded connection retry sends no request before verification; it grants
  neither administrator powers nor access to another account's saved settings.
- Vault failures distinguish a missing Pro engine, denied ownership and unlock
  failures, with visible inline notices and confirmed-operation notifications.
  Owner and drive-letter selectors have visible borders. Updates require native
  administrator authorization; standard-user licence activation remains available.
- Standard users can change their own app-capability consent without writing
  machine policy. Managed overrides and failed writes remain visible instead of
  reporting an applied permission; startup errors explain the failure category.

- Dashboard privacy fixes for Recall, background communication, Office logging
  and automatic device encryption now require Windows read-back before success.
  Failed or unverified changes stay visible with an explanation. Status checks
  work with Windows PowerShell 5.1 and reload the saved BitLocker policy correctly.

- Vault mount/dismount failures remain visible beside the operation, including
  unlock, drive-letter and Windows-access guidance. Authorized existing mounts
  can be opened without a disruptive remount. Fleet and Quick Mount selectors
  use service-checked letters, excluding occupied drives and saved reservations.
- The personal-data recovery notice can be dismissed for the current session;
  recovery details remain in Settings and protected features remain locked.

- Setup no longer mounts offline user registries during legacy startup cleanup,
  so leftover temporary hives from an earlier failed setup cannot block retries.
  Signed-in profiles are cleaned during setup; other profiles clean their own
  legacy startup entries when they next launch WinCommander.

- Network maintenance can inspect machine and current-user certificate stores,
  compare roots with the Windows AuthRoot reference, and save a local baseline.
  Differences are transparency signals, not malware findings; nothing is
  removed or changed.

- File Search exposes indexed-folder controls before searching and refreshes
  active results after indexing or synced file changes. Folder-operation and
  private-index failures are visible, and temporarily locked files no longer
  discard progress for other files in a private indexing batch.
  VeraCrypt mounts without a Windows canonical volume path can now create and
  read their search index using files kept on that same encrypted drive.

- Settings writes use separate temporary files for concurrent launches and
  briefly retry Windows file-sharing conflicts. First-time key creation keeps
  one committed key; unreadable keys and encrypted settings are preserved
  instead of automatically replacing the key and resetting preferences.

- Selected VeraCrypt folders now use an index inside the mounted volume.
  Search checks the native volume identity, updates incrementally while mounted,
  and reads existing indexes without writing on read-only mounts, including
  after the same container moves to another drive letter. Private
  results and previews are cleared after mount changes; private paths are
  excluded from persistent launch history and the ordinary search provider.
  Pending filename searches are cancelled when the mounted volume changes.

- Secure Storage and Quick Mount now request machine-wide writable drives,
  preserve existing file permissions, and retain explicit read-only mounting.
  The service checks the caller's access to containers and keyfiles before
  mounting; Fleet-managed containers keep their separate permission policy.
- Fleet Vault mounting uses current assigned principals rather than stale
  generated-group membership retained by an older Windows sign-in.
  Existing policies using the older generated-group file permissions show
  degraded health until an administrator saves the policy again.

- Manual NSIS upgrades and reinstalls preserve existing licence, preferences,
  Vault policies and the separately installed Pro runtime instead of invoking
  the previous NSIS uninstaller.
- Setup can repair an existing encryption driver's empty protected permission
  list, requiring the pinned file hash and a valid signature before keeping the
  repair. Vault diagnostics distinguish payload validation from driver startup
  failure; container permissions are unchanged.

- File-icon reuse now has entry and string-byte limits with least-recently-used
  eviction. Later lookups refresh aged icons and retry temporary failures while
  preserving visible-row priority and shared in-flight requests.

- Startup benchmark reports reject empty or malformed measurements, record
  per-phase sample counts, and distinguish partial diagnostics from complete
  supplied data. Strict reports require build/environment provenance and a
  successful protection outcome. Report files never overwrite existing files.

- Fleet reconnect preserves managed state. Connection changes validate keys,
  bind native approval to the complete request, and recheck the observed
  authority before saving. A failed settings read no longer implies a new device.

- Local settings changes and imports now enforce managed policy consistently.
  Native policy ingestion preserves its verification key and rejects stale
  epochs. The renderer and CLI no longer expose arbitrary policy ingestion.
- ActivityWatch's local API transport rejects redirects, ambient proxies,
  namespace escapes and oversized streamed responses.
- Restore native module and watcher build integrity, update the CLI catalog,
  and retain content-free diagnostics when USB actions fail.

- Windows service machine-setting changes now report success only when the
  read-back state matches the request. RDP lock verification distinguishes an
  unavailable firewall query from an unlocked state and checks each matching
  active rule independently.

- Updated the document-search XML readers for quick-xml 0.42, so the merged
  dependency update builds correctly while preserving EPUB, Office, and ODF
  extraction behavior.

- Full development startup now checks the Windows service and matching Pro
  helper before exposing the dev server, including direct `dev:server` and
  Tauri launches. Missing services enter installation instead of failing the
  running-state check; failed synchronization stops startup.

- The frontend development watcher ignores runtime staging files, preventing
  locked Vault test containers from crashing the dev server on Windows.

- Development service updates now wait at most 150 seconds for a graceful stop,
  allowing Vault cleanup to finish and reporting a timeout before replacing files.

- Vault permission saves now clear outdated access results, and both Mount
  buttons respect permission-verification failures. Personal Vault lookup uses
  consistent Windows file paths while retaining owner and file-identity checks.

- Secure Storage no longer asks users to identify a standard, outer, or hidden
  volume before mounting. The native engine selects the matching header from
  the supplied credentials, while personal and Quick Mount are locked
  read-only so an automatically selected outer volume cannot overwrite hidden
  data. This is source and automated-test evidence; a successful
  password-based mount still requires installed-Windows acceptance.

- Free, the Windows service, and Investigator now authenticate the connected
  Pro child by PID and executable bytes before sending the per-spawn secret;
  the secret no longer appears in the child command line. IPC v2 carries one
  strict destructive target identity through authorization, mutation, and a
  checked receipt. VeraCrypt headers use verified file/partition handles and
  BitLocker uses the resolved volume GUID. Explorer/search secure erase now
  overwrites, reads back, and deletes regular files through one handle while
  refusing reparse points and hard links. Folders are erased only after a full
  pre-inspection, entry by entry through pinned handles, and refuse a target or
  ancestor replaced after selection. These are source and
  automated-test claims; signed installed-Windows attack acceptance is pending.

- Destructive desktop actions now require a native, target-specific confirmation
  and a short-lived, single-use capability bound to Rust-canonicalized arguments.
  Renderer-accessible generic and debug dispatch paths refuse Lockdown-only
  internals; trusted hotkey, watcher, and distress triggers remain Rust-owned and
  do not expose authorization secrets to WebView events. Lockdown capabilities
  are bound to the complete configuration snapshot that is subsequently
  executed; path mutations bind canonical paths and Windows file identities,
  selective BitLocker/VeraCrypt erasure uses the same native capability path,
  and repeated PIN failures are rate limited in Rust. Persisted flows now fail
  closed for Lockdown and protected erase actions. These controls are covered
  by source-level automated tests; signed installed-Windows acceptance remains
  pending.

- Developer and CI checks now run on trusted `main` pushes and pull requests
  with path selection and redundant-run cancellation. An explicit reversible
  pre-push hook runs the repository validation command. Debug builds load
  backend modules directly without regenerating release ciphertext; release
  builds fail when the salt or encrypted modules are missing, corrupt, or stale,
  and the final executable is scanned for protected plaintext.

- Vault service requests now fail closed for unknown operations, use a strict
  service-produced mount plan and shared bounded error vocabulary, preserve the
  original request identifier across the service and Pro broker, and redact
  credentials and transient security data from diagnostics. Personal Vault
  creation now uses a durable request-bound reservation with stable file
  identity checks; it remains administrator-only pending installed multi-user
  Windows acceptance.

- Paid Pro update installation now requires the signed
  `updates_entitled_until` entitlement in both the interface and the Rust
  installer. When coverage ends, the installed normal-Pro build keeps working
  but automatic, combined, dashboard, Settings, repair, and direct invoke paths
  cannot install a newer paid build. Checkout now sends the app version,
  explains manual-review offers, and can cancel an active subscription renewal
  at the end of its paid cycle through the saved recovery credential.
- The Incoming RDP access control in Privacy → Remote Access Monitor no
  longer surfaces a raw OS error when the WinCommander system service is
  stopped or unregistered. It now shows a plain-language message and, for
  an already-elevated session, a "Repair service" action that re-registers
  and starts the service from the app's own trusted binary — recovering a
  machine left in that state without a full reinstall.
- Added a Monitor Operations Center that combines the local and Pro monitor
  families into one privacy-safe snapshot. It shows useful counts, check
  cadence, stale/degraded/unavailable states, Pro locks, coverage filters, and
  manual refresh without exposing event contents, paths, usernames, or peers.
  Stateful Pro monitor commands require one durable sidecar session so a
  running monitor and its status/history do not drift between workers; if that
  authoritative session is unavailable, the dashboard reports it instead of
  querying a different worker.
- A slow cold settings read now recovers in the background after the bounded
  startup-cache deadline instead of leaving the dashboard shell at 0% with an
  empty navigation rail.
- Fleet Vault policy now supports standard and outer+hidden file containers,
  including group-shared dual entries. Each dual mount selects outer or hidden
  for that request only; writable outer mounts require a second transient
  hidden-volume password so the service can force hidden-region protection.
  Both passwords are cleared after the authenticated service-to-Pro request,
  and older standard-container requests and drafts remain compatible.
- Normal cached launches can show the dashboard without waiting for the
  decorative splash. Panel loading and Disk Cleanup warming now follow user
  intent or a bounded idle budget instead of competing with first interaction.
- Startup background work now shares one coordinator: equivalent probes reuse
  in-flight results, expensive launch jobs are serialized, Downloads discovery
  leaves the native setup path, unchanged default Flows avoid settings writes,
  and optional Pro/ActivityWatch checks run only when applicable.
- Added a local, bounded startup trace for comparing launch phases without
  recording paths, settings values, command arguments, licence data, device
  identifiers, or arbitrary error text.
- Vault access hardening now keeps availability queries read-only, serializes
  policy apply/mount/unmount work, avoids implicit shared-user grants, permits
  an explicit revoke-all policy, rejects duplicate principals, keeps automatic
  mounts per-user unless machine scope is explicit, and reports unknown volume
  ciphers honestly. Repeated driver and Pro-binary validation is cached by file
  identity for the service process. Recovery-write failures are isolated per
  entry; boot cleanup uses a bounded SYSTEM/internal-slot request; and a shared
  live mount can be unmounted only by its original SID/session. Legacy drafts
  resolve only known current principals, preserve distinct SID identities, mark
  missing accounts unavailable, and support a conflict-safe three-way rebase.
  Vault mutation calls now use per-verb deadlines, unique request IDs, and an
  explicit unknown-outcome result on timeout. Driver readiness/SCM checks are
  cached by driver identity and run off async service workers. Mount/unmount
  patch returned UI state, focus refresh is coalesced, apply reuses returned
  status, and dismount performs one owner refresh. The unsupported vault-panel
  system-encryption PowerShell spawn was removed.
- Large asset maps are split by their consuming feature. The initial registry
  uses a small explicit feature-logo allowlist while Apps, browser/privacy,
  Network, Mesh, cloud, and product media stay with their lazy surface.
- Frequent live metrics share a bounded native disk snapshot while CPU and RAM
  remain live; settings, portable state, device-hash/licence inputs, and
  mutations remain outside this cache.
- Public documentation was reduced to user-facing product, security, and
  contributor information. Internal plans, runbooks, mockups, acceptance
  evidence, and development ledgers are maintained privately.

This file intentionally excludes unshipped implementation detail and internal
readiness status. A shipped change should be added here only when it is suitable
for public users and matches the released artifact.
