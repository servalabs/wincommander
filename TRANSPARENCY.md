# Transparency — what WinCommander does on your PC

This page says what WinCommander runs, what it sends, and what a Fleet
administrator can and cannot do to a managed device. It is written from the
source code. Where we could not confirm something, the page says so.

It describes the current source (3.7.0, not yet released, plus the changes
listed under "After 3.7.0" in [CHANGELOG.md](CHANGELOG.md), which are marked
"after 3.7.0"). The latest published release, v3.6.9, differs. Larger
differences are marked "3.7.0".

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
- Keeps an index of file names on fixed, non-private NTFS drives in memory for
  file search (3.7.0, [SECURITY.md](SECURITY.md#file-name-index-in-the-service)).
- When Group Policy or Fleet sets `EnforcedBlocklists` or
  `EnforcedPortBlocks`, writes those blocklists to the hosts file and creates
  those Windows Firewall block rules, even with nobody signed in (3.7.0,
  `network_enforcer.rs`).

What it does not do:

- It does not open a network port. Its non-test code has no TCP or UDP
  listener. The app and service talk over a local Windows named pipe. The
  service checks who is calling before it acts.
- It links an HTTP client for Fleet credential handoff and recovery
  (`fleet_handoff_confirmation.rs`). We have not audited when that is used, so
  we cannot say the service never makes an outbound request.

**Scheduled tasks.** WinCommander creates Windows scheduled tasks for the jobs
below. Their names start with `WinCommander` and they sit in the Task
Scheduler folder `\WinCommander\` (the one-time Remote Desktop dismount task
is created at the top level). Task descriptions say what the task does. A
task's action shows the program it runs. The installer migrates tasks that
older versions created under other names (including the `\System Maintenance\`
folder and its short `SM-` names) and removes the old entries.

| Task | Runs as | When it exists |
| :-- | :-- | :-- |
| `WinCommander Sign-in Startup` starts the app when you sign in | Members of the Users group | By default on a fresh install. Turn it off in Settings and every startup entry is removed. |
| `WinCommander Administrator Launcher` elevated launcher for the app | Members of the Administrators group, highest privileges | Part of the startup entries above, on installs where the launcher is eligible. |
| `WinCommander Session Guard` unattended session guard (every minute, and on Remote Desktop logoff or disconnect) | SYSTEM | Only if you turn on "dismount local vaults when nobody is attending". |
| `WinCommander Cleanup <nn> <category> [<hash>]` scheduled erase of one cleanup category | SYSTEM, or the user who set it up (the trailing hash identifies that user) | Only after you set up an erase schedule in System Cleanup. The description reads "WinCommander scheduled cleanup". |
| `WinCommander AI Update Cleanup` Windows AI control update cleanup (at sign-in and daily at 03:00) | SYSTEM | Only after you apply the Windows AI control tweak. |
| `WinCommander Shell Priority` shell priority helper (at sign-in) | SYSTEM | Only after you turn on that Tweaks setting. |
| `WinCommander RDP Animation Effects` Remote Desktop animation helper (at sign-in and on session change) | Members of the Users group | Only after you turn on that setting on a Windows Server. |
| `WinCommander SSD Trim <drive>` one-time SSD retrim, at the next half hour | SYSTEM | Created by the deferred form of the free-space retrim step; it deletes itself after it runs. |
| `WinCommander Bluetooth Scan` one-time task that reads protected Bluetooth registry keys | SYSTEM | Created while the Bluetooth device list is built; removed straight after. |
| `WinCommander RDP Idle Dismount <guid>` one-time task on the remote computer you are connected to over Remote Desktop, to close its VeraCrypt volumes | SYSTEM, on that remote computer | Only during Lockdown or the contingency sequence, and only when you are in a Remote Desktop session to another computer. It is deleted after it runs. |
| `WinCommander Fleet Machine Agent` keeps Fleet check-ins running when no administrator is signed in (section 3.6) | SYSTEM | Only on an enrolled PC, after an administrator runs the Pro install script for it or (3.7.0) runs an unattended rollout that asks for machine mode. The installer never creates it. |

The uninstaller removes the startup tasks and, through the same migration
script, the other WinCommander tasks in the table, then deletes the
`\WinCommander\` folder if it is empty. Installer tests cover that path
(`tools/installer-task-folder.test.ts`). We have not tested it on every
Windows edition.

A full uninstall (not an update) also clears the Fleet policy values under
`HKLM\SOFTWARE\ServaLabs\WinCommander\FleetPolicy`, the `HiddenMode` and
`CalculatorMode` flags under `HKLM\SOFTWARE\WinCommander`, and a Start Menu or
Desktop shortcut named "WinCommander Pro" or
"WinCommander Free" when it points at the install folder or at nothing. It does
not touch the Group Policy key (`HKLM\SOFTWARE\Policies\ServaLabs\WinCommander`),
the licence token and its anti-rollback records, or the snapshots WinCommander
keeps to undo the tweaks you applied. The rest of `C:\ProgramData\WinCommander`
is WinCommander's own machine data (settings, logs, Pro state, the local evidence
ledger, tools it installed with Scoop) and is removed, apart from the licence
token; Vault containers, files you exported and per-user files are not. Tests:
`tools/installer-uninstall-leftovers.test.ts`.

**Things WinCommander does not do at setup.** It does not add an antivirus
exclusion. If you install Pro from inside Free, the installer offers an
optional Defender exclusion for the Pro folder. The box is unticked, and Pro
installs without it (`pro_install.rs`).

## 2. Network use and telemetry

Free has no analytics, usage-tracking or crash-reporting library. We found no
code that sends usage data to ServaLabs. If you find some, report it.

Free contacts the network for these reasons:

- **Updates.** Checks `winupdates.servalabs.com` for a new version.
- **Licence and trial.** Contacts the ServaLabs licensing service. It sends
  the licence key (if you have one) and a device hash.
- **Name lookups.** A built-in DNS-over-HTTPS resolver is used for the update
  and licence hosts.
- **Public IP lookup.** While the Dashboard is open, it asks
  `cloudflare.com/cdn-cgi/trace` (and `api.ipify.org` if that fails) for your
  public IP address at most about every 5 minutes. The Advisor does the same
  for some of its tasks. These sites see your IP address and
  nothing that identifies WinCommander or you.
- **Optional downloads.** Components you ask for, such as the Everything
  search tool, the Pro installer, and Privacy Shield detector models. Some
  features also use winget, the Scoop installer or Firefox add-ons when you
  switch them on. Privacy Shield also installs Python packages (from the
  Python Package Index; Python itself is a 3.12 already on the PC or comes
  from winget). After 3.7.0 the packages are installed at exact versions that
  pip checks against SHA-256 hashes kept in the source, and only for 64-bit
  Python 3.12. The installer then uses an existing Python only if it is signed
  by the Python Software Foundation and only administrators and Windows itself
  can change it. The Privacy Shield detector asks the same lookup first, and
  when the app runs elevated it starts only a Python that passes that check.
- **Fleet.** Only after the device is enrolled, or while it is being enrolled
  (section 3). Traffic goes to the Fleet server your organization runs, not to
  ServaLabs.

See [INTEGRATIONS.md](INTEGRATIONS.md) for the optional services.

## 3. Fleet: what an administrator can and cannot do

Fleet is for organizations that manage their own devices. The Fleet server is
self-hosted by the organization. ServaLabs does not host it and does not see
its traffic.

The Fleet network client is part of Pro. Free stores your Fleet settings and
hands them to Pro.

### 3.1 Enrolling and leaving

- Normally you enroll on the device by entering the Fleet address. The app
  requires an `https://` address (`fleet_agent.rs`). The installer does not
  enroll a device.
- From 3.7.0 an organization can also enroll PCs unattended. An administrator
  (or SYSTEM) runs `wincommander-free.exe --provision` with a bulk enrolment
  token, which is valid for at most 14 days (`wincmd-rollout/src/enrol.rs`,
  `rollout_provision/`). We found
  nothing in Free's part of that run, or in any Windows policy setting, that
  turns on remote commands. We have not traced every deployment path.
- **Leaving needs approval from the Fleet side.** The device sends a request
  to the Fleet server. The device stays enrolled until the server reports the
  request as approved (`fleet_request_unenroll`, `fleet_disconnect`). One
  operator's signed approval is enough, unless the organization has turned on
  multi-party approval, which needs two. It is not a Windows administrator
  prompt on the device.
- We have not checked what happens if you uninstall WinCommander while
  enrolled.

### 3.2 Remote commands

Remote commands are off by default. The setting is `app.fleet.dispatch`.

- Only the person at the device can turn it on. Signed Fleet settings policy
  is applied to settings under `ideal.*` only, and the Fleet connection
  settings are outside that (the 3.7.0 policy switches of section 3.6 are a
  separate, fixed list). Turning it on later shows a native confirmation dialog. At
  first enrollment the consent is the "Enable command dispatch" switch in the
  Connect form, with no extra dialog. You can turn it off at any time. While
  the device is managed, turning it off also asks for confirmation.
- With it off, the device does not run signed commands or content-search
  jobs. It still applies signed policy, still reports (section 3.4), and Fleet
  can still start Privacy Shield (section 6.2).
- Commands come from a fixed list of IDs built into Pro. Each command is
  signed with Ed25519. The device checks the signature against a pinned key
  (the Fleet server's, or the operator's for duress commands). Unknown IDs are
  refused.
- There is no remote shell. We found no command that runs a script or command
  line supplied by the administrator. Handlers do run PowerShell, but with
  scripts fixed in the program. However, the file-write command puts
  server-supplied content at any path the administrator names, with no path
  restriction, so an administrator can place a program or script on the
  device. The organization's own switches `file_content_fetch_enabled` and
  `file_mutation_enabled` must be on for the file commands.
- The signed list has more than 200 command IDs. By default the Fleet server
  lets one administrator issue even irreversible commands. Two-person
  approval and confirmation are organization settings that are off unless the
  organization turns them on.

With dispatch on, the list includes:

- Lock the session, restart, lock or unlock Remote Desktop.
- Block USB storage or make it read-only. Allow or deny webcam, microphone,
  location and about a dozen other capabilities for apps. Block or unblock
  network protocols in the firewall. Turn Microsoft Defender off.
- Block phone USB tethering, phones and cameras as file storage, CD/DVD
  drives and Windows Mobile Hotspot, and limit Wi-Fi to a list of network
  names. These set Windows machine policy and need the program to be running
  with administrator rights. A Wi-Fi list can leave a laptop unable to reach
  Fleet until it is back on a listed network.
- Start or stop WinCommander monitors, arm or disarm decoy and tamper
  tripwires, and set or remove erase schedules.
- Switch about 40 privacy and security settings.
- Read-only "forensics" views (about 80 of them). They return up to 200 short
  rows each of things like browser traces, clipboard history, credential
  manager and password manager cache details, command history, Wi-Fi profiles,
  USB history, recent files and running processes.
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
  signature check, and the Fleet server's own roles and approvals. Those
  approvals are settings of the organization's server and are off by default.
- The contingency sequence logs off Remote Desktop users, blocks Remote
  Desktop, force-dismounts VeraCrypt volumes and force-powers-off the PC.
- Full Lockdown can take a backup first, then dismounts everything, runs the
  full privacy clean and does a secure shutdown. Secure shutdown turns off
  hibernation, clears the page file at shutdown and powers off.
- The duress wipe removes every BitLocker key protector on one volume named in
  the signed command. Without a named volume it does nothing.
- Clearing vault keys only dismounts volumes opened by the encrypted-volume
  engine. It does not touch the container files.

If you do not want an administrator to be able to do this, do not enroll the
device and do not turn dispatch on.

### 3.4 What a managed device reports

A managed device checks in regularly and sends:

- **Settings and posture.** The applied policy version and a flattened copy of
  your preference settings. Any setting whose full name contains pin, hash,
  phrase, word, key, token, secret, path or server URL is left out.
- **Health.** Disk encryption, Defender state, hotfix age, OS version. Also
  the BitLocker boot protector, and the hostname and agent version.
- **Resources.** CPU, memory, disk (with disk names) and network use.
- **Directory details** (3.7.0). Whether the PC is joined to an Active Directory
  domain, to Entra ID, to both or to neither; the domain name; where the
  computer sits in the directory (its distinguished name and site); and the
  **account name of the signed-in user** the agent runs as (with the
  background task of section 3.6, the user signed in at the PC's own screen),
  whether that is a domain, local or Entra ID account, and whether it is a
  local administrator. These are read from the PC itself; the agent does not
  query the domain.
- **Device health details, hourly** (3.7.0). Collected in the background and sent
  once each time they are collected:
  - the computer: maker, model, **serial number**, BIOS date, memory size,
    whether Secure Boot is on, and Windows' own Windows 11 readiness result;
  - disks and volumes: disk names and serial numbers, health, wear, error
    counts, temperature, power-on hours, and size and free space per drive
    letter; battery design and full capacity and charge cycles;
  - counts, over the last seven days, of hardware errors, crashes to a blue
    screen, unexpected shutdowns, processor throttling, and program crashes
    and hangs; the time of the last restart and recent start-up times. Counts
    only: no event text and no program names;
  - security details: Windows build and edition, whether a restart is
    pending, the antivirus and firewall product names and state, whether the
    disk recovery key was backed up to the directory (not the key itself),
    **the members of the local Administrators group and the local accounts,
    by name and SID**, the number of failed sign-ins in 24 hours, and the
    date of the last File History or Windows Backup run;
  - how much of the last 24 hours memory use was at 90% or more.
  The server turns these into a list of problems for the organization's
  administrators (for example a failing disk or a new local administrator)
  and can notify them.
- **Inventory, daily.** Installed programs with name, version, publisher and
  install folder, plus Chocolatey package names and versions.
- **Installed program list.** The names, versions and publishers of installed
  programs, including those installed only for the signed-in user, sent when
  the list changes or once a day. Operators and administrators can see it, and
  the organization can be warned about program names it has listed. Fleet only
  warns; it does not block or remove programs.
- **Capability status.** Including whether dispatch is on.
- **Alerts from enabled monitors.** For example Privacy Shield episodes (no
  video unless you switched on incident-capture upload, section 6.2),
  Clipboard Guard events (section 6), and decoy-file alerts if you turned on
  that setting. A decoy-file alert includes the file path, the Windows user
  name and domain, and the name of the program that opened the file. Some
  alerts, such as a screen-capture alert, can name the program involved.
- **Activity collectors.** On enrollment, Pro starts five collectors without
  asking again and whether or not dispatch is on: foreground app usage,
  USB-write, clipboard-match and cloud-connection counts, tamper signals, print
  and USB page counts, and access and session anomalies. They upload totals,
  scores and counts, not content. Foreground app usage uses the foreground
  window and program name to build category scores and active and idle time.
- **Productivity data.** If the ActivityWatch tool is running on the PC, a
  managed device uploads a full copy of its data. That includes application
  names, **window titles**, **full URLs and page titles**, editor project and
  file names, and activity counts. Input counts are numbers only, not keys.
  Up to a year of history can be backfilled.
  - Also sent: the user identity, languages, a per-event timeline, idle
    periods, and other ActivityWatch data such as media buckets.
  - This is not controlled by a consent switch. The Pro code treats
    enrollment as the basis for collection.
  - It does not depend on dispatch being on.
  - No organization setting turns it off. The only related setting is how
    long the server keeps the data.
  - The EULA requires organizations to give notice and get any legally
    required consent before monitoring (section 18.5). SECURITY.md lists the
    same data.

### 3.5 What Fleet cannot do, as far as we can tell

- We found no command that takes a screenshot or captures the screen on
  request.
- We found no code that records or sends the keys you type. Keyboard hooks
  exist for local features: distress phrases and the contingency key (F12
  pressed three times, on by default). Pro's USB guard also uses a keyboard
  hook, but only to send the time keystrokes arrive, to spot a USB device that
  types by itself. It discards which key was pressed.
- We found no remote commands for arbitrary registry edits, service control
  (other than the mesh VPN service), killing processes, installing or
  uninstalling software, or changing local user accounts. The file-write
  command above, and the managed scanner, can still do a lot.
- A policy cannot turn on uploading of Privacy Shield media (section 6.2).

These are results of searching the code, not proofs. Fleet can read files and
browser history through the commands above, so it can reach a lot of data
without any of these.

### 3.6 The background task for PCs with standard users

On a work PC where the daily user is not an administrator, the app cannot keep
Fleet running in that user's session. An administrator can then run a Pro
script that creates the `WinCommander Fleet Machine Agent` task. It runs as
SYSTEM from start-up, so it reports even when nobody is signed in. From 3.7.0
an unattended rollout can create it too ("machine mode"), only when
`--machine-mode` or the `EnableMachineMode` Group Policy asks for it.

- It never enrolls a PC. It only continues an enrollment already made on that
  PC.
- It reports health, directory details, the device health details, the program
  list (without per-user programs), temperature and the state of the device
  blocks. It does not run the activity collectors, watch the screen, or apply
  Fleet's settings policy.
- From 3.7.0 it does apply one thing: the organization's policy switches (the
  list in [resources/gpo](resources/gpo/commander.admx), for example hiding
  pages or enforcing blocklists) from Fleet policy. It writes them to
  `HKLM\SOFTWARE\ServaLabs\WinCommander\FleetPolicy`. Group Policy wins over
  them.
- It runs no remote command unless the user who enrolled had already turned
  remote commands on **and** the administrator installing the task chose to
  allow device blocks. It then accepts only the phone-sharing, phone-storage,
  CD/DVD and Mobile Hotspot blocks and status reads. A removal from Fleet is
  always honoured.
- It tells Fleet that it applies no policy, and the date the licence saved on
  the PC ends. It cannot renew that licence: after a renewal someone has to
  open WinCommander on the PC while it is online.
- The same script removes it, and so does the uninstaller.

## 4. Anti-coercion features

These features are for people who may be forced to unlock or hand over a
device: for example people facing theft, extortion, or abuse. All but one need
you to set them up and do nothing on a fresh install. The exception is the
Contingency key, F12 pressed three times within a second, which is on by
default: it sends a contingency signal to administrators, disconnects the PC's
Remote Desktop sessions and starts the contingency sequence.

| Feature | What it does | Default |
| :-- | :-- | :-- |
| Hide WinCommander | Removes the app from the taskbar, tray, Start and installed apps. A hotkey brings it back. | Off |
| Calculator cover | Shows a working calculator until the right PIN is typed. | Off. Needs a PIN you set. |
| Decoy mode | A second PIN opens the app as if freshly installed, with fake data. | Off. Needs a decoy PIN you set. |
| Contingency key (F12 pressed three times) | Signals administrators, disconnects Remote Desktop sessions and starts the contingency sequence. | On |
| Panic hotkey (default Ctrl+Shift+Q) | Starts Lockdown. | The key is registered. Lockdown is refused while Self-Destruct is off. |
| Distress phrase | Typing a phrase you chose starts Lockdown. | Off. No phrases until you add them. |
| Destroy PIN | A third PIN at the calculator or startup PIN gate. Entering it starts Lockdown and shows no message. | Off. Needs a Real PIN, and a Destroy PIN you set. |
| Dead-man switch | Starts Lockdown if the saved activity time is more than N days old (default 14). It checks hourly and only while WinCommander is running. Every start of WinCommander, including automatic start at sign-in, and the "I'm alive" button reset the timer. | Off |
| Self-Destruct | The master switch. Every Lockdown trigger above is refused until it is on. | Off. A step list controls what runs. |

Who sets them: the person using the PC, in the app. A signed Fleet policy is
applied like any other setting. We did not find a Fleet screen that turns on
Self-Destruct, but the device does not limit which preference settings a signed
policy can write (apart from the Fleet connection and the Privacy Shield
upload switch). Treat it as possible that an organization can arm these
features, and can lock the setting so you cannot change it.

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
  Free's own screens do not turn off Windows security protections or run the
  destructive Pro operations; they ask Pro to do it.
- **Pro** is a separate program under the EULA. It holds those operations
  (for example shadow-copy deletion, free-space overwrite, turning off
  Defender), the encrypted-volume engine, monitoring collectors, and the Fleet
  network client. Free starts it on demand and talks to it over a local pipe.
- The scheduled-erase script (`src-tauri/wincmd-shared/scripts/auto-erase.ps1`)
  is shared. Free and Pro both carry it. It does not contain event log
  clearing, shadow copy deletion or NTFS change journal reset: those three
  scheduled erases were removed from this repository. If an older schedule
  names one of them, the script skips it with a log line instead of failing,
  and the update disables a task an earlier version created for it. Setting up
  the other erase schedules is a paid feature, but the script's source is part
  of this repository.
- Free names some Pro commands in plain text so it can show the feature and
  pass the request on. A name in Free does not mean the code is in Free.
- `tools/pro-only-operations.txt` lists the Windows commands that only Pro
  operations run. CI fails if one is found in the Free release binary. It is a
  text match on command lines. It does not see operations done through other
  Windows interfaces, and the PowerShell modules are encrypted in release
  builds.
- The PowerShell modules ship encrypted in release builds, but the plaintext
  source is in this repository. The key ships in the same binary, so the
  encryption is not a secret. [ARCHITECTURE.md](ARCHITECTURE.md) explains what
  it does and does not protect.
- Pro, Fleet and monitoring features are paid. A licence check gates them.

## 6. Clipboard Guard and Privacy Shield incident capture

### 6.1 Clipboard Guard

Clipboard Guard is the Paste Monitor in Free (`paste_monitor.rs`) with the
`wincmd-clip-rules` rule engine.

**Off by default on a personal PC.** The user's switch is
`privacy.clipboard.pasteMonitorEnabled`.

**On an enrolled device, your organisation can turn it on.** If it publishes
rules that cover the clipboard, WinCommander watches the clipboard while it is
running, even if the switch is off. After a restart this begins at the first
policy sync. Publishing content rules with the organisation's master switch on
includes the built-in detectors, which cover the clipboard. None of this
applies in a decoy session. Watching only for the organisation is narrower than
the user's own switch:

- Matches show a notification and are reported as the rule asks.
- The clipboard is never cleared, replaced or masked, on lock or on a match.
- Your own detectors and rules, and the crypto address check, stay off.

The card in the Privacy panel says when this is happening. Turning the
organisation's content rules off in Fleet stops it at the next policy sync. A
lapsed Fleet licence stops it at the next Fleet check, normally within a minute.

**What it reads.** Plain text on the clipboard, up to 1 MiB. Not images, files
or HTML. It reads when the clipboard changes, using a Windows listener. If
that fails it checks every 2 seconds. It skips text it just saw by comparing a
hash held in memory.

**What it does on a match.**

- Free: shows a notification. Warns if a copied crypto address is replaced
  within 60 seconds. Can clear the clipboard when the PC locks (off by default).
- Paid: clear the clipboard, replace it with a notice, or mask the matched
  part. Only if the text has not changed since the match. Paid also has an
  option to clear the clipboard some seconds after a match.
- It does not block pasting.

**What it stores.** The clipboard text and the matched part are not written to
disk or logs. Two things are kept:

- The name of the rule that matched, in the encrypted local evidence ledger
  (up to 1000 entries) and, at info log level, the app log. A rule name is a
  built-in label, a rule you wrote, or "Organization clipboard rule".
- Your own custom rules, encrypted.

WinCommander does not write clipboard text to disk. We did not look at what
Windows itself may keep, such as the page file or a hibernation file.

**What it sends.** Never clipboard content. On an enrolled device, Pro can
send these to the Fleet server:

- For rules that came from Fleet and ask for reporting: rule ID and revision,
  severity, which actions ran, a count of suppressed repeats, and a time.
- A category count (category, count, severity) for those same Fleet rules.
- A bare alert (class "local_match", severity) if you or the organization turn
  on alert reporting. This can include matches from your own rules.

Nothing is sent from a device that is not enrolled. A signed policy can also
contain `privacy.clipboard.pasteMonitorEnabled`. That sets the user's switch
itself, so the full behaviour above applies, including paid clipboard actions.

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
Shield starts. (After 3.7.0: only the detector's own capture files are
removed, and the clean-up is skipped if that folder or its parent is a link.)
A plain event log, `privacy_shield_events.ndjson`, is kept in
`%LOCALAPPDATA%\WinCommander\logs`. It lists events, and capture IDs for
Fleet-managed clips. It is emptied each time Shield starts.

**What is sent.**

- Without any upload setting: on an enrolled device, a record that an episode
  happened (type, such as phone, several faces, look-away or presence lost,
  start time, duration, an episode ID and the mode). No pictures or video.
- With **Send incident captures to Fleet** switched on: the screenshot or
  video, with an incident ID, reason, time and SHA-256, up to 16 MiB for a
  screenshot and 48 MiB for a video. Only you can switch this on in the app.
  A Fleet policy cannot switch it on. The screenshot covers all your screens.
  Fleet administrators can list and download the files. Turning it off stops
  later uploads. We found no code that deletes copies already on the server.
  The server keeps them 7 days. A Fleet policy can lock the Privacy Shield
  settings. We did not test whether you can still turn the upload off while
  they are locked.
- Fleet-managed clip files appear not to be uploaded today. The Fleet console
  says playback is not available yet. That is an observation, not a promise.

**Who can start it.** You, in the app. A Fleet administrator can also start
Shield on a managed device. A session started by Fleet can only be stopped by a
Fleet administrator, and the app shows a warning saying so.

## 7. Where to check

| Topic | Look at |
| :-- | :-- |
| Service and installer | `src-tauri/commander-svc/`, `src-tauri/commander-free/nsis/hooks.nsh` |
| Scheduled tasks | `src-tauri/commander-free/src/autostart.rs`, `attend_watch.rs`, `src-tauri/wincmd-shared/scripts/auto-erase.ps1`, and the `Register-ScheduledTask` calls in `src-tauri/commander-free/scripts/modules/tweaks/` and `privacy/cleanup.ps1` |
| Fleet settings and policy | `src-tauri/commander-free/src/fleet_agent.rs`, `settings_epoch_write.rs`, `settings_local_write.rs` |
| Fleet wire format | `src-tauri/fleet-proto/` |
| Clipboard Guard | `src-tauri/commander-free/src/paste_monitor.rs`, `src-tauri/wincmd-clip-rules/` |
| Privacy Shield | `src-tauri/commander-free/scripts/modules/privacy/privacy_shield.ps1` |
| Anti-coercion features | `src-tauri/commander-free/src/settings.rs`, `decoy_mode.rs`, `dead_mans_switch.rs`, `lockdown_phrases.rs`, `lockdown_steps.rs` |
| Product boundary check | `tools/pro-only-operations.txt`, `tools/strings-grep-free.ps1` |
| Legal terms | `src-tauri/commander-free/nsis/LICENSE.rtf` |
