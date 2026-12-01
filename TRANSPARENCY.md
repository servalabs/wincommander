# Transparency — what WinCommander does on your PC

This page says what WinCommander runs, what it sends, and what a Fleet
administrator can and cannot do to a managed device. It is written from the
source code. Where we could not confirm something, the page says so.

How to read it:

- **Free** is the open-source app in this repository. You can check every
  claim about Free against the code.
- **Pro** is a separate, closed-source program (`wincommander-pro.exe`) under
  the [EULA](src-tauri/commander-free/nsis/LICENSE.rtf). Statements about Pro
  come from reading Pro's private source. You cannot check them here. Pro
  source review is available by invitation (see [OPEN_CORE.md](OPEN_CORE.md)).
- Code references are paths in this repository. Task and file names can change
  between versions.

If something here is wrong, treat it as a bug and report it as described in
[SECURITY.md](SECURITY.md).

## 1. What runs on your PC

**The app.** `wincommander-free.exe` runs as you, with your normal permissions.
Features that need administrator rights ask for them when you use them.

**The service.** The installer registers a Windows service called
`WinCommanderSvc` (`wincommander-svc.exe`). It starts automatically and runs as
LocalSystem (`nsis/hooks.nsh`).

What it does:

- Keeps each Windows user's personal settings and checks who may change them.
- Decides whether a Vault (encrypted volume) may be mounted, and tracks
  mounts so they can be cleaned up at boot.
- Holds Fleet policy and credentials on managed devices.

What it does not do:

- It does not open a network port. Its non-test code has no TCP or UDP
  listener. The app and service talk over a local Windows named pipe. The
  service checks who is calling before it acts.
- It links an HTTP client for Fleet credential handoff and recovery
  (`fleet_handoff_confirmation.rs`). We have not audited when that is used, so
  we cannot say the service never makes an outbound request.

**Scheduled tasks.** WinCommander creates Windows scheduled tasks only for
these jobs:

| Job | When it exists |
| :-- | :-- |
| Start the app when you sign in | By default on a fresh install. Turn it off in Settings and every startup entry is removed. |
| Unattended session guard (runs as SYSTEM, every minute and on logoff or disconnect) | Only if you turn on "dismount local vaults when nobody is attending". |
| Scheduled erase of one cleanup category | Only after you set up an erase schedule in System Cleanup. |
| Elevated launcher for the app | Part of the startup entries above. |

Some task names are short codes. Each task's action and description show what
it does in Task Scheduler. The uninstaller removes WinCommander's tasks.

**Things WinCommander does not do at setup.** It does not add an antivirus
exclusion. If you install Pro from inside Free, the installer offers an
optional Defender exclusion for the Pro folder. The box is unticked, and Pro
installs without it (`pro_install.rs`).

## 2. Network use and telemetry

Free has no analytics, usage-tracking or crash-reporting library. We found no
code that sends usage data to ServaLabs. If you find some, report it.

Free contacts the network for these reasons only:

- **Updates.** Checks `winupdates.servalabs.com` for a new version.
- **Licence and trial.** Contacts the ServaLabs licensing service. It sends
  the licence key (if you have one) and a device hash.
- **Name lookups.** A built-in DNS-over-HTTPS resolver is used for the update
  and licence hosts.
- **Optional downloads.** Components you ask for, such as the Everything
  search tool, the Pro installer, and Privacy Shield detector models.
- **Fleet.** Only after you enroll the device (section 3). Traffic goes to
  the Fleet server your organization runs, not to ServaLabs.

See [INTEGRATIONS.md](INTEGRATIONS.md) for the optional services.

## 3. Fleet: what an administrator can and cannot do

Fleet is for organizations that manage their own devices. The Fleet server is
self-hosted by the organization. ServaLabs does not host it and does not see
its traffic.

The Fleet network client is part of Pro. Free stores your Fleet settings and
hands them to Pro.

### 3.1 Enrolling and leaving

- Normally you enroll on the device by entering the Fleet address. Fleet
  requires an `https://` address. Organizations can also deploy pre-configured
  installs; we have not described that path here.
- **Leaving needs approval from the Fleet side.** The device sends a request
  to the Fleet server. The device stays enrolled until the server reports the
  request as approved. The code says two admins approve it
  (`fleet_agent.rs`, `fleet_request_unenroll`, `fleet_disconnect`). It is not a
  Windows administrator prompt on the device.
- We have not checked what happens if you uninstall WinCommander while
  enrolled.

### 3.2 Remote commands

Remote commands are off by default. The setting is `app.fleet.dispatch`.

- Only the person at the device can turn it on. They get a confirmation
  dialog. A Fleet policy cannot turn it on. You can turn it off at any time.
- With it off, the device does not run signed commands or content-search
  jobs. It still applies signed policy, still reports (section 3.4), and Fleet
  can still start Privacy Shield (section 6.2).
- Commands come from a fixed list of IDs built into Pro. Each command is
  signed with Ed25519. The device checks the signature against a pinned key
  (the Fleet server's, or the operator's for duress commands). Unknown IDs are
  refused.
- There is no remote shell. We found no command that runs a script or command
  line supplied by the administrator. Handlers do run PowerShell, but with
  scripts fixed in the program.

With dispatch on, the list includes:

- Lock the session, restart, lock or unlock Remote Desktop.
- Block USB storage or make it read-only. Allow or deny webcam, microphone
  and location for apps.
- Start or stop WinCommander monitors.
- Run cleanup and erase actions, including shadow copies, event logs, secure
  shutdown and Lockdown.
- File actions on paths the administrator names: list, hash, search, **fetch a
  file's contents**, write, move, copy, recycle, delete and shred.
- Install a managed scanner (a hash-pinned Velociraptor client) that connects
  to servers named in the command.
- Content-search jobs. These are not part of the signed command list. They are
  switched on by dispatch.

### 3.3 Remote wipe and Lockdown

This is not limited to devices where the owner turned on Self-Destruct.

- The explicit "all clear / revoke" command is refused unless Self-Destruct is
  on at the device.
- Other remote actions do not check the device's local Self-Destruct setting.
  This covers the contingency sequence, full Lockdown, the duress wipe (which
  erases BitLocker key protectors), secure shutdown, folder and file shredding,
  and clearing vault keys. The Pro source says this is on purpose: an
  authorized administrator's remote trigger does not also have to match the
  device's local settings. The protections are dispatch being on, the
  signature check, and the Fleet server's own roles and approvals.
- The contingency sequence logs off Remote Desktop users, blocks Remote
  Desktop, dismounts encrypted volumes and force-restarts the PC.

If you do not want an administrator to be able to do this, do not enroll the
device and do not turn dispatch on.

### 3.4 What a managed device reports

A managed device checks in regularly and sends:

- **Settings and posture.** The applied policy version and a flattened copy of
  your settings. Values whose names contain pin, hash, phrase, word, key,
  token, secret, path or server URL are left out.
- **Health.** Disk encryption, Defender state, hotfix age, OS version.
- **Resources.** CPU, memory, disk and network use.
- **Inventory, daily.** Installed programs with name, version, publisher and
  install folder.
- **Capability status.** Including whether dispatch is on.
- **Alerts from enabled monitors.** For example Privacy Shield episodes (no
  video), Clipboard Guard events (section 6), decoy-file alerts if you turned
  on that setting.
- **Productivity data.** If the ActivityWatch tool is running on the PC, a
  managed device uploads a full copy of its data. That includes application
  names, **window titles**, **full URLs and page titles**, editor project and
  file names, and activity counts. Input counts are numbers only, not keys.
  Up to a year of history can be backfilled.
  - This is not controlled by a per-cycle consent switch. The Pro code treats
    enrollment as the basis for collection.
  - It does not depend on dispatch being on.
  - We have not confirmed whether an organization setting turns it off.
  - The EULA requires organizations to give notice and get any legally
    required consent before monitoring (section 18.5). SECURITY.md lists the
    same data.

### 3.5 What Fleet cannot do, as far as we can tell

- We found no command that takes a screenshot or captures the screen on
  request.
- We found no code that records or sends keystrokes. Keyboard hooks exist
  only for local features (distress phrases and Flows).
- A policy cannot turn on uploading of Privacy Shield media (section 6.2).

These are results of searching the code, not proofs. Fleet can read files and
browser history through the commands above, so it can reach a lot of data
without any of these.

## 4. Anti-coercion features

These features are for people who may be forced to unlock or hand over a
device: for example people facing theft, extortion, or abuse. Each one needs
you to set it up. None does anything on a fresh install.

| Feature | What it does | Default |
| :-- | :-- | :-- |
| Hide WinCommander | Removes the app from the taskbar, tray, Start and installed apps. A hotkey brings it back. | Off |
| Calculator cover | Shows a working calculator until the right PIN is typed. | Off. Needs a PIN you set. |
| Decoy mode | A second PIN opens the app as if freshly installed, with fake data. | Off. Needs a decoy PIN you set. |
| Panic hotkey (default Ctrl+Shift+Q) | Starts Lockdown. | The key is registered. Lockdown is refused while Self-Destruct is off. |
| Distress phrase | Typing a phrase you chose starts Lockdown. | Off. No phrases until you add them. |
| Dead-man switch | Starts Lockdown if you do not use the PC for N days. | Off |
| Self-Destruct | The master switch. Every Lockdown trigger above is refused until it is on. | Off. A step list controls what runs. |

Who sets them: the person using the PC, in the app. A Fleet policy writes the
same settings on a managed device. We have not confirmed whether the Fleet
server can turn on Self-Destruct. Treat that as possible.

What they are not: tools to defeat a lawful order. The EULA (sections 13,
18.2, 18.3 and 19.1) says:

- Do not use them against a lawful demand for access, decryption or
  production, and do not present a duress or decoy credential in answer to one.
- Do not use them to destroy evidence under a legal hold, court order or
  investigation.
- Do not use them to monitor anyone covertly. "Stalkerware" against a partner
  or family member is a prohibited use.
- Do not wipe or lock a device you do not own or are not authorized to manage.
- When you arm one, you confirm that the data in scope is not under a legal
  hold or investigation (section 18.3).

Lockdown erases the local device only. The EULA says erase results on SSDs
cannot be guaranteed.

## 5. Free and Pro

- **Free** (AGPL-3.0-or-later) is the app and everything in this repository.
  It does not ship operations that destroy data or reduce Windows security.
- **Pro** is a separate program under the EULA. It holds those operations
  (for example shadow-copy deletion, free-space overwrite, turning off
  Defender), the encrypted-volume engine, monitoring collectors, and the Fleet
  network client. Free starts it on demand and talks to it over a local pipe.
- Free names some Pro commands in plain text so it can show the feature and
  pass the request on. A name in Free does not mean the code is in Free.
- `tools/pro-only-operations.txt` lists the Windows commands that only Pro
  operations run. CI fails if one is found in the Free release binary.
- The PowerShell modules ship encrypted in release builds, but the plaintext
  source is in this repository. The key ships in the same binary, so the
  encryption is not a secret. [ARCHITECTURE.md](ARCHITECTURE.md) explains what
  it does and does not protect.
- Pro, Fleet and monitoring features are paid. A licence check gates them.

## 6. Clipboard Guard and Privacy Shield incident capture

### 6.1 Clipboard Guard

Clipboard Guard is the Paste Monitor in Free (`paste_monitor.rs`) with the
`wincmd-clip-rules` rule engine.

**Off by default.** The switch is `privacy.clipboard.pasteMonitorEnabled`.

**What it reads.** Plain text on the clipboard, up to 1 MiB. Not images, files
or HTML. It reads when the clipboard changes, using a Windows listener. If
that fails it checks every 2 seconds. It skips text it just saw by comparing a
hash held in memory.

**What it does on a match.**

- Free: shows a notification. Warns if a copied crypto address is replaced
  within 60 seconds. Can clear the clipboard when the PC locks (off by default).
- Paid: clear the clipboard, replace it with a notice, or mask the matched
  part. Only if the text has not changed since the match.
- It does not block pasting.

**What it stores.** The clipboard text and the matched part are not written to
disk or logs. Two things are kept:

- The name of the rule that matched, in the encrypted local evidence ledger
  (up to 1000 entries) and, at info log level, the app log. A rule name is a
  built-in label, a rule you wrote, or "Organization clipboard rule".
- Your own custom rules, encrypted.

**What it sends.** Never clipboard content. On an enrolled device, Pro can
send these to the Fleet server:

- For rules that came from Fleet and ask for reporting: rule ID and revision,
  severity, which actions ran, a count of suppressed repeats, and a time.
- A category count (category, count, severity) for those same Fleet rules.
- A bare alert (class "local_match", severity) if you or the organization turn
  on alert reporting. This can include matches from your own rules.

Nothing is sent from a device that is not enrolled. We have not confirmed
whether the Fleet server ever turns Clipboard Guard on remotely.

### 6.2 Privacy Shield incident capture

Privacy Shield watches the webcam for a phone or more than one face.
Look-away never starts a capture.

**What starts a capture.** Only a detected phone or several faces, and only if
capture is on. These settings are off by default: `captureOnDevice`,
`captureOnMultiFace`, and the Fleet versions `fleetCaptureOnPhone` and
`fleetCaptureOnMultiFace`.

**What is captured.**

- Local mode: a PNG screenshot of all screens and a webcam video (AVI).
  Recording runs while the trigger lasts, plus 5 seconds, with up to 30 frames
  from before it. There is no length limit.
- Fleet-managed mode: webcam video only, no screenshot, at most 30 seconds.
  A Fleet Shield policy forces this mode.
- No audio is recorded. We found no code that hides the camera light or the
  Windows camera-in-use notice.

**Where it is stored.** `%LOCALAPPDATA%\WinCommander\shield_captures`. Not
encrypted by WinCommander. Files older than 7 days are deleted the next time
Shield starts. A plain event log, `privacy_shield_events.ndjson`, lists events
and capture IDs.

**What is sent.**

- Without any upload setting: on an enrolled device, a record that an episode
  happened (type, start time, duration). No pictures or video.
- With **Send incident captures to Fleet** switched on: the screenshot or
  video, with an incident ID, reason, time and SHA-256, up to 16 MiB for a
  screenshot and 48 MiB for a video. Only you can switch this on in the app.
  A Fleet policy cannot. Turning it off stops later uploads. We found no code
  that deletes copies already on the server. The server keeps them 7 days.
- Fleet-managed clip files appear not to be uploaded today. The Fleet console
  says playback is not available yet. That is an observation, not a promise.

**Who can start it.** You, in the app. A Fleet administrator can also start
Shield on a managed device. A session started by Fleet can only be stopped by a
Fleet administrator, and the app shows a warning saying so.

## 7. Where to check

| Topic | Look at |
| :-- | :-- |
| Service and installer | `src-tauri/commander-svc/`, `src-tauri/commander-free/nsis/hooks.nsh` |
| Scheduled tasks | `src-tauri/commander-free/src/autostart.rs`, `attend_watch.rs`, `src-tauri/wincmd-shared/scripts/auto-erase.ps1` |
| Fleet settings and policy | `src-tauri/commander-free/src/fleet_agent.rs`, `settings_epoch_write.rs`, `settings_local_write.rs` |
| Fleet wire format | `src-tauri/fleet-proto/` |
| Clipboard Guard | `src-tauri/commander-free/src/paste_monitor.rs`, `src-tauri/wincmd-clip-rules/` |
| Privacy Shield | `src-tauri/commander-free/scripts/modules/privacy/privacy_shield.ps1` |
| Anti-coercion features | `src-tauri/commander-free/src/settings.rs`, `decoy_mode.rs`, `dead_mans_switch.rs`, `lockdown_phrases.rs`, `lockdown_steps.rs` |
| Product boundary check | `tools/pro-only-operations.txt`, `tools/strings-grep-free.ps1` |
| Legal terms | `src-tauri/commander-free/nsis/LICENSE.rtf` |
