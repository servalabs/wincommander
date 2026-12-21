# Security — WinCommander

This is the public disclosure policy, high-level threat model, and honest
product-limit statement. Detailed internal designs, runbooks, vulnerability
ledgers, and acceptance evidence are maintained privately.

This page describes the current source (3.7.0, not yet released, plus the
changes listed under "After 3.7.0" in [CHANGELOG.md](CHANGELOG.md), which are
marked below). The latest published release, v3.6.9, differs: for example it
has no service file-name index and does not report directory or device-health
details to Fleet.

> **Reconciliation caveat:** the threat-model and limits sections were not
> reconciled feature by feature against the 859 commits merged on 2026-11-16;
> see [STATUS.md](STATUS.md#the-2026-11-16-merge-of-dev).

## Reporting a vulnerability

Do not open a public issue, pull request, or Discussion for a vulnerability.
Email **security@servalabs.com** with:

- the affected component and version/build hash;
- reproduction steps or a minimal proof of concept;
- expected and observed behavior;
- your impact assessment and any suggested mitigation.

Response targets are acknowledgement within 72 hours, a triage decision within
7 days, and a critical-fix target of 30 days where feasible. Ask in the first
email if you want release-note credit.

**Safe harbor.** Good-faith research under this policy is authorized when it
avoids privacy violations, data destruction, service degradation, and testing
of other customers or ServaLabs production infrastructure without written
permission; accesses only the minimum data needed; and allows reasonable time
for remediation. This is not a bug-bounty program.

Pro source review may be available by invitation to press, technology
reviewers, and security researchers through **licensing@servalabs.com**. Keep
vulnerability reports on **security@servalabs.com**.

## Supported versions

| Version | Support |
| :-- | :-- |
| Current published minor | Supported |
| Previous minor | Supported for 30 days after the next minor ships |
| Older versions | Not supported |

## Threat model

WinCommander assumes:

- frontend/WebView input can be attacker-controlled;
- local unprivileged users may attempt to read or influence state;
- network peers, update paths, and licence responses may be intercepted or
  modified;
- a paid entitlement shown in the UI may be forged;
- Windows, firmware, storage media, third-party tools, and Administrator
  sessions can fail in ways the application cannot fully control;
- an organization administrator may deliberately enable managed monitoring on
  a Fleet-enrolled device.

WinCommander does not claim to defend against a fully compromised Windows
kernel/firmware, an attacker with equivalent Administrator/SYSTEM control, or
physical attacks that operate before Windows enforcement begins.

Optional Pro Vault cloud backup exports selected mounted file contents to the
owner's Proton Drive account after explicit setup. Remote files are protected
by that account and Proton's encryption, independently of the Vault password;
local deletion or dismount does not delete remote backups. Saved CLI state is
kept inside the Vault, but Windows, browser, memory/paging, crash and network
traces may remain outside it. A mounted Vault and its saved session remain
accessible to the account's programs and privileged administrators. Source
implementation is separate from installed and real-account acceptance.

## Public security posture

- Backend validation—not UI visibility—enforces tier, entitlement, arguments,
  risk, and administrative requirements.
- Frontend input cannot select an arbitrary shell command, executable, update
  host, or integrity hash.
- Tauri filesystem and shell capabilities are allow-listed and should remain
  narrow.
- Local settings and sensitive state use authenticated at-rest protection where
  implemented; secrets and signing material are not committed to this repo.
- Paid requests fail closed if the paid component or its validation is
  unavailable.
- Updates and published artifacts use signed metadata/artifacts and integrity
  verification.
- Fleet operations use authenticated devices, signed policy/command material,
  role checks, scoped organization access, and audit records. Exact private
  protocol and operational details are intentionally not public documentation.
- Destructive operations require backend validation and explicit confirmation;
  completion must not be inferred only from a process returning success.

## Renderer and local-service transport boundaries

The desktop and Quick Search renderers use the registered native command
surface and its existing authorization/confirmation gates. The alert renderer
has a separate, small command allowance; its settings read is limited to the
current theme. Embedded server, productivity, and login views do not inherit
native command or plugin access from their parent desktop window. Alert
readiness is announced through a fixed native command, not generic frontend
event emission.

Embedded-view groups and identifiers are validated before view or storage
operations. External views use HTTP(S), without URL credentials, and cannot
navigate into the bundled application's custom-protocol origins. The configured
development application origin is also excluded from external views.

The local service admits at most 32 concurrent connection tasks. Its initial
frame is limited to 4 KiB and five seconds; subsequent frame reads have a
30-second deadline, and writes have a five-second deadline. The shared frame
ceiling remains 16 MiB. A transport timeout closes the connection rather than
resuming a partially consumed frame. These deadlines do not cancel an already
executing machine operation or replace Windows peer authorization. They bound
specific resources; they are not a claim of complete denial-of-service immunity.
The 32-connection limit is global. After 3.7.0 (not yet released), the service
also counts each connection that has not yet sent Hello against the connecting
process's account (8 at once, 16 for an elevated or SYSTEM account, the same
caps as after Hello) before it takes a global slot. In
3.7.0 and earlier, the global slot is taken before the client authenticates, so
a local process can hold slots for up to the five-second Hello deadline and
per-account quotas apply only after Hello.

Before sending even the Hello frame, clients verify the pipe server against the
running dedicated LocalSystem service, its configured executable and its actual
process image. The verified process handle remains pinned through the request.
On connection, the service allows only that kernel-identified process account's
SID to query its process identity, preserving the existing process DACL. This
limited metadata grant does not permit memory access, process control or command
execution; it adds no Everyone/Users ACE. A bounded access-denied retry handles
the accept/grant race before any request or credentials are sent. Command
authorization still uses the separately impersonated pipe caller. Restricted
token tests exercise the metadata grant and denied process-control rights;
installed-service standard-user acceptance remains a separate release check.

Session-helper verbs are admitted by checking the caller's session, its
executable path in the protected install folder, and a rate limit. That check
is not a boundary against the signed-in user: any process that user runs can
start or control a pinned helper. A session-helper verb that changes machine
state must therefore verify a signature over its payload in the service
handler. `svc.fleet.contact_observation` (its clear, connection-start, begin
and offer pre-check steps) and `svc.clipboard.report_event` do not yet do so;
the clipboard event is a bounded in-memory report only.

The Fleet steps are the exposed ones. A process running as the signed-in user
can drive a pinned Free image (start it, or inject into it), read the clear and
connection tokens from the same verb's `get` step, and send `clear`. That
removes the stored Fleet credential and leaves the device enrolled but
disconnected, with no signature from the Fleet operator. A console-session or
exact-image check in the service would not stop it, because that process is the
user's own, and no operator signature exists for a local disconnect to verify.
Closing this needs a signed local-disconnect authorization from Fleet or an
administrator-consent step. Until then nothing on the device prevents or
reports the disconnect; Fleet's server can only notice that the device stopped
reporting.

## Machine folders and elevated processes

ProgramData lets a standard user create folders, so a folder under
`%ProgramData%\WinCommander` that holds an executable (`bin`, `bin\engine`,
`fleet-tools`, `remote-support`, `Scanner`, `ShellPriority`) is trusted only if
SYSTEM, Administrators or TrustedInstaller own it and no other account can
write to it. An elevated WinCommander repairs a folder that fails this check;
other processes refuse to use it. The repair opens every object without following
links, sets owner and permissions through that handle (never `takeown /R` or
`icacls /T`, which follow junctions), deletes planted links, and keeps a child
only if it was already administrator-only, so a file planted in a pre-created
folder is removed rather than adopted. `Scanner`, `fleet-tools` and
`ShellPriority` get no `Users` entry; the others give `Users` read and execute.

Before the service starts Pro as SYSTEM, it opens the image without write or delete sharing, checks the file and each
parent folder the same way, hashes it fresh and compares the hash with a release pin (set only when
the service is built with `WINCMD_PRO_SHA256_CURRENT`/`_PREVIOUS`) or with the
record the elevated installer wrote beside the image;
the encryption driver gets the same check. The service never writes that record.
The installer's post-install step (and an elevated app start) run
`wincommander-free.exe --verify-pro-install`, which writes it for an existing
administrator-only image only if this build pins the image hash; an image it
cannot vouch for (a Fleet-kit or hand-copied Pro, or a release this build does
not pin) is refused with a logged reason until Pro is reinstalled from Settings.
The previous release pin is accepted on purpose, so a rollback to that one
signed release is possible. An elevated app runs `es.exe` only
from an administrator-owned folder and re-checks the voidtools signature before
each run. Elevated code takes ProgramData, System32 and the user SID from
Windows APIs and the process token rather than environment variables. The
service does not itself re-verify the release signature; it trusts the record
in the administrator-only folder.

## Personal settings and Windows password changes

The personal-settings service derives record ownership exclusively from the
authenticated named-pipe token's Windows SID. Read and write require that peer,
including for administrators; the API has no other-user selector. An account
rename retains ownership, while deleting and recreating an account does not.
The service stores bounded opaque preferences without interpreting them as
machine-policy changes or privileged commands.

Records in `%ProgramData%\WinCommanderPersonalSettings` use machine-scoped
Windows DPAPI with SID-bound entropy and protected owner metadata. Direct
filesystem access is restricted to SYSTEM and local administrators. Protection
is present at creation, existing owner/ACLs are verified, reparse points and
hard-linked records are refused, and guarded ancestors prevent directory
substitution during access. Saves use a revision check and atomic replacement
so competing sessions cannot silently overwrite each other's revisions.
The machine context keeps ordinary preferences independent of a user's Windows
password, including administrator password resets.

Sensitive personal settings retain a separate AES-GCM envelope using the existing
profile key in the nested `_personalSecrets` payload, committed in the same
transaction as ordinary preferences. Key protection keeps its existing scope:
legacy keys can use current-user DPAPI; current-user-install mode may use
machine DPAPI with profile ACLs. This envelope does not add cryptographic SID
binding or protection from administrator/SYSTEM access. Losing access to a
current-user DPAPI key can still lock these
secrets and their dependent automation. Missing or unreadable old keys are
never silently replaced; encrypted legacy originals remain available for recovery.
Plaintext migration sources are removed only after service-backed personal and
machine persistence are confirmed; older no-service fallback writes do not
authorize cleanup and retain the source and migration journal.
A durable hash journal supports restart recovery by checking committed settings
partitions; cleanup verifies the source's file identity and hash through one
exclusive handle before removing that same file. Failed checks preserve it.
After migration, an unavailable service produces a temporary read-only session
rather than making the stale legacy copy authoritative again. Corrupt or denied
service records fail closed. The inactivity watchdog pauses while personal
settings are unavailable or recovery remains unresolved. It runs only while
WinCommander is running, and launching the app resets its activity baseline,
including on automatic startup. A recorded trigger marks an attempt, not proof
that Lockdown completed; the self-destruct opt-in still governs whether it runs.

When the existing Fleet machine trust and signed-contact receipt are available,
the Windows service can independently verify and retain the local time of a
contact observation. This historical record is not a current health check, a
restart-safe silence timer, proof of storage, or authorization to run Lockdown.
Missing trust, service or receipt leaves the observation unconfirmed; normal
Fleet check-ins continue. The saved time uses the device clock and is not a
rollback-resistant clock or a guarantee of crash durability.
The signed receipt binds the request and response bytes, but not HTTP status;
the service observation does not attest the status seen by the app.
This is history for the service's enrolled machine trust, which may differ
from the Fleet connection currently shown after re-enrollment.

This boundary does not protect against an administrator/SYSTEM attacker,
restore keys lost with Windows machine protection, or transfer ownership to a
recreated account. Local automated checks are not installed-service acceptance
for password resets, simultaneous standard/admin users, or Windows Server/RDS.

## Fleet Vault group boundaries

Fleet group-backed Vault operations are authorized by the service using the
authenticated Windows account and protected group membership. Windows
administrator status alone does not authorize another group's Vault contents,
mount, dismount, or policy edits. An administrator outside the policy may only
remove that policy after the service confirms its container is unmounted.
Mounted policies cannot be edited or removed through the application. Checks
apply to the affected container, not unrelated mounted Vaults; uncertain mount
identity fails closed. This supported
workflow boundary does not prevent a machine administrator or SYSTEM process
from bypassing Windows protections outside WinCommander.

## Private-volume search

WinCommander stores indexes for selected VeraCrypt folders in
`<mounted drive>\.wincommander\search\<device-id hash>\fts`. Filenames,
extracted text, metadata and index working files stay in that volume. The
ordinary host index rejects private, redirected and unverified paths. The
application retains configured folder/volume bindings in settings; it suppresses
private launch-history entries and keeps search handoff text in memory.

The native volume identity is checked before and after private operations.
Readers and bounded update jobs release volume handles when finished; the
WinCommander service coordinates dismount with those operations. External
forced dismounts do not participate in this gate. Failed or changed mounts deny
results, and the visible UI clears them after its next status refresh.

VeraCrypt protects these files at rest after dismount. This feature does not
prevent other software, Everything, Windows Search, shell caches, pagefiles,
crash dumps, backups, or a privileged process from retaining data read while
mounted. Exclude private drives from external indexers separately. Rebuilding
an older host index removes its active records but is not secure erasure of
previous disk data. Content already returned to another process cannot be
recalled. Unsupported driver identities fail closed.

## File-name index in the service

The WinCommander service holds, in memory only, the names, sizes and dates of
files on fixed NTFS volumes that `wincmd-volume` reports as not private. A
volume is re-checked on every search and is dropped when its identity changes,
so a drive letter reused by a private volume is not indexed. The service reads
the NTFS change journal and never creates one. The table is released after 30
idle minutes; until then names of files deleted since the last search can
remain in service memory.

The search verb requires a caller in the active interactive session. The
caller's identity comes from the authenticated pipe peer. A caller who is not
an elevated administrator does not receive names inside another user's profile
folder, and does not receive a name whose parent folder that caller cannot
list. The second rule is decided by Windows as the caller: for each parent
folder the service impersonates the authenticated pipe client and opens the
folder for listing, so ACLs, group membership, deny entries and filter drivers
all apply. The open claims no backup intent, so a token that holds the backup
privilege gets no bypass, and the path is rooted in the global device
namespace, so a drive letter the caller defines for themselves cannot redirect
the check. Both rules are applied after ranking and before paging, so neither a
page nor its "more results" flag reveals an excluded name. Each distinct
folder is checked at most once per search and only as far as needed to fill the
page and learn whether more remain, so the cost follows the page, not the
number of matches. No lock on the file-name table is held while a folder is
checked, so a slow check cannot stall the journal or other searches. A search
looks at the first 8192 ranked candidates, or at the first offset + limit + 1
when a deep page needs more; if the page is still short it repeats the ranked
scan once, at that depth, and no more than that.

Semantics, stated deliberately. Only the immediate parent is tested. A caller
who can list a folder but not its parent sees the folder's entries, as in
Explorer, because Windows grants traversal through ancestors by default; a
caller whose token lacks that traversal privilege fails the open and sees less.
The check fails closed: an impersonation, open or path failure, a folder that no
longer exists, a path containing U+FFFD (the index's stand-in for an unpaired
surrogate, which could name a different folder), or a budget overrun hides the
result. The budget is 1.5 seconds of wall-clock time from a search's first
folder check to its end, so it also covers the repeated scan, which is not
started once the budget is spent. When the budget runs out the search stops checking and hides
every result whose folder was not yet checked, and the reply stays well formed;
a very broad query on a caller who can list little may therefore return a short
page and no "more results" flag. Elevated administrators skip the check. There
is no cache between searches, so a permission change applies to the next
search. The reply carries no match count.

What remains weaker than a per-file access check: a name is shown if the caller
can list its folder even when they cannot read the file; the full path of a
shown result includes the names of ancestor folders the caller cannot list;
and a word that matches only an ancestor folder's name can still make a visible
file match. The permission check and the later use of a result are separate
moments, so a folder whose rights change in between is judged by the earlier
answer. The desktop app additionally applies the
private-volume row policy described above. Queries, paths and names are not
logged. Not verified here: an installed service answering as a standard user on
a real machine; the checks are covered by unit tests and a temporary-folder ACL
test.

## Privacy and managed monitoring

For a plain-language list of what runs on the PC, what Fleet can and cannot do,
and how the anti-coercion features behave, see [TRANSPARENCY.md](TRANSPARENCY.md).

Free is local-first. Operational state and local search indexes remain on the
device unless the user enrolls it into an organization-managed Fleet service or
explicitly uses a network-backed capability.

On a Fleet-enrolled device, organization productivity reporting can include
application names, window titles, URLs/page titles, source-file paths,
project/language metadata, activity counts, and the interactive username. The
built-in ActivityWatch inputs use aggregate key/click/scroll counts rather than
keystroke content, and do not capture screenshots, webcam frames, or clipboard
contents. A generic watcher-data passthrough can carry any fields supplied by
an installed watcher, so administrators must assess their watcher
configuration rather than rely on an absolute no-content claim. Collection is
not controlled by a per-cycle in-app consent switch. Deploying organizations
are responsible for a lawful basis, clear notice, appropriate roles, retention,
export controls, and employee/user rights in their jurisdiction.

From 3.7.0, a Fleet-enrolled device also reports how it is joined (Active Directory
domain, Entra ID, both or neither), its domain, its distinguished name and
site, and the signed-in account name with its type and whether it is a local
administrator. Console administrators of the organization can see these.
It also reports device health details hourly: hardware model and serial
number, disk and battery health, counts of hardware errors and crashes,
Windows build, antivirus and firewall state, the names and SIDs of local
administrators and local accounts, a count of failed sign-ins, and the names,
versions and publishers of installed programs.
[TRANSPARENCY.md](TRANSPARENCY.md) section 3.4 lists every item.

Privacy Shield can save a screenshot of all screens and a webcam clip when it
detects a phone or several faces, if capture is switched on. Those files are
uploaded to the Fleet server only if the device's own user switches on "Send
incident captures to Fleet"; a Fleet policy cannot switch it on. Without that
setting, Fleet receives detection and episode records, not images or video.

On a device with remote commands (`app.fleet.dispatch`) switched on, signed
Fleet commands can start Lockdown, the contingency sequence, the duress wipe
and secure shutdown without the device's local Self-Destruct setting being on.
Only the "all clear / revoke" command checks that setting. The protections are
the on-device dispatch switch, the signature check, and the Fleet server's own
roles and approvals. See [TRANSPARENCY.md](TRANSPARENCY.md).

## Current operational limits

These qualify the product's security claims and are stated here because this
document owns the public limits. The threat-model boundaries above remain the
authoritative statement of what WinCommander does not claim to defend against.

- Bluetooth control changes only Windows' machine Bluetooth policy. Eligible
  client editions and Server 2025 or later require a live, readable/writable
  provider and verified configured/effective results. Unsupported editions,
  missing providers, managed policy and uncertain results refuse changes.
  A policy read-back is not a claim that an existing connection terminated or
  that the radio is physically powered off. No adapter or service is disabled.
  Allow writes the neutral default only for a confirmed owned restriction;
  an originally absent value becomes an explicit default. Another privileged
  writer using the same local policy source can make an indistinguishable edit;
  concurrent external policy edits are outside this ownership guarantee.
  Detectable ownership/context changes fail closed. Legacy device-change
  records remain evidence for manual administrator review, never authority to
  enable hardware automatically.

- Ransomware alerts and response can reduce time to detection or containment.
  They cannot guarantee that no file changes before Windows observes activity.
- Unknown-keyboard approval is reactive. It cannot guarantee first-keystroke,
  pre-boot, firmware-level, or fast-replug prevention, and a UI confirmation is
  not proof of trusted physical input.
- Secure deletion and crypto-erasure depend on media behavior, firmware,
  encryption state, escrow, and verification. A successful request, or removed
  local access, does not prove every recovery copy is gone.
- Fleet reachability is not an air gap. An offline device cannot receive a new
  command until it reconnects.
- Fleet continuity depends on the managed endpoint runtime staying healthy.
  Closing the main window hides WinCommander to the tray rather than exiting
  it, and a Windows user switch leaves the previous session running. But an
  explicit quit, a sign-out, a crash, a failed startup, or a sidecar or update
  failure can interrupt session-bound check-ins and enforcement. The installed
  LocalSystem service does not yet own the full Fleet lifecycle
  (tracked in the private open-work ledger). An administrator can opt in to a
  separate SYSTEM scheduled task that keeps check-ins running without a
  session; it applies no Fleet policy and accepts at most a short list of
  device blocks ([TRANSPARENCY.md](TRANSPARENCY.md) section 3.6).
- Managed-state enforcement is partial, not absent. Supported settings that
  have a mapped enable/disable command are periodically probed and re-applied,
  including organization-locked paths. Controls without such a mapping, and
  one-shot or irreversible actions, are observational only. Console readings
  can also come from evidence channels with different freshness and coverage,
  so a reading is not by itself proof that every policy path converged.
- The ordinary per-user content-search index (under the user's WinCommander
  data folder, `file-search\fts`) is not encrypted by WinCommander and holds
  text extracted from indexed folders. Rely on Windows disk encryption and
  restrict the profile; indexes of selected VeraCrypt folders live inside the
  mounted volume instead (see Private-volume search).
- Planned or source-tested functionality is not a shipped or independently
  certified guarantee. Environments that have not been validated (Windows
  Server/RDS, physical USB, hardware-backed keys, signed installers, clean
  machines) are listed in [WEAKNESSES.md](WEAKNESSES.md#validation-gaps); the
  acceptance work is in [USER-TASKS.md](USER-TASKS.md).

## Free-to-Pro process and destructive-target boundary

Free starts Pro with a random pipe name but no secret command-line argument.
Before sending the per-session HMAC token, Free verifies that the connected
pipe client is the exact spawned PID and independently checks that process's
executable path and SHA-256 against the accepted Pro
image. Errors, an old protocol peer, or a mismatched self-reported hash close
the session.

Destructive IPC requires the versioned v2 target contract. Numeric file and
partition identifiers use strict decimal strings; BitLocker targets use the
Windows volume GUID. Pro validates and mutates a file or raw partition through
the same exclusive handle and performs read-back through that handle. BitLocker
protector removal and locking use only the verified volume GUID. Free accepts
success only when Pro returns a matching typed receipt. These controls have
source and automated-test coverage; signed installed-Windows substitution and
drive-reassignment testing remains part of release acceptance.

Explorer and search-result secure erase pins the selected object and its
ancestors, then overwrites, verifies and deletes a regular file through one
opened Windows handle. Folders are inspected completely before any change and
erased entry by entry through pinned handles; reparse points, hard-linked
files, protected roots and a target or ancestor replaced after selection are
refused. These checks have source and Windows automated-test coverage; they
were not exercised on a live Explorer session or other media types when this
was written.

## Cryptography and post-quantum status

**Current releases are not quantum-resistant end to end.** WinCommander uses
maintained implementations of classical signatures, authenticated encryption,
password derivation, HMAC, and TLS. Protected application state uses 256-bit
symmetric encryption where implemented, but symmetric encryption alone does not
make licences, updates, Fleet identity/commands, evidence, recovery objects, or
network peer authentication post-quantum.

TLS dependencies may support hybrid key exchange. Library capability alone
does not establish which algorithm a connection negotiated, the server's
certificate profile, or a product-wide protection claim.

A supportable current statement is:

> WinCommander uses AES-256 authenticated encryption for protected application
> state and has a documented migration programme for standardized post-quantum
> key establishment and signatures. Current releases are not quantum-resistant
> end to end.

Any future protection claim must be scoped to WinCommander-controlled trust
paths and requires all of the following before publication:

- standardized post-quantum key establishment and signatures through reviewed
  implementations;
- explicit, versioned algorithm and key identifiers rather than inference from
  key or signature size;
- downgrade-resistant hybrid verification during migration, with every required
  component verified rather than accepting either one;
- key generation, custody, rotation, revocation, recovery, and bounded legacy
  verification;
- shared known-answer, interoperability, malformed-input, replay, rollback, and
  mixed-version tests across every issuer and verifier;
- an application-level release-verification path that does not rely only on
  classical platform signatures; and
- separate disclosure of Windows, firmware, DPAPI/CNG internals, Authenticode,
  TPM, public TLS, Tailscale, VeraCrypt, identity providers, timestamp
  authorities, and other external dependencies.

Do not describe WinCommander as **“quantum-proof,” “unbreakable,”
“future-proof,” “quantum key cryptography,”** or broadly **“post-quantum
secure.”** WinCommander is pursuing standardized post-quantum cryptography, not
quantum key distribution. A compiled PQC library, one migrated feature, or an
AES-256 badge is not sufficient evidence for a product-wide claim.

Contributors can run `python tools/crypto_inventory.py --root .` for an offline,
read-only JSON list of cryptographic indicators in tracked working-copy source,
configuration and lockfiles. The output lists its suffix scope and skipped-file
counts, includes comments/tests, and prints no source excerpts or key values.
It is a partial review aid, not a complete cryptographic bill of materials or
evidence of deployed protection. It does not run during application startup,
builds, installation or updates.

## Legacy local logs

Release builds encrypt new general-log records and refuse to write a record if
its encryption key is unavailable. A failed write or I/O failure can lose the
record, and deduplication may suppress repeated messages while the failure
persists; the app currently reports this only on standard error. Historical log
entries from older versions
can remain readable on disk: automatic migration is disabled until the app can
safely verify ownership of the whole log path during replacement. This is not
evidence that all existing local data is encrypted.

Clearing the application log removes its history; retain any history needed for
troubleshooting before clearing it. A safe migration and visible status flow
are not implemented (tracked in the private open-work ledger). Do not delete key material to retry: older settings,
logs and diagnostic data may need that same key. If a settings key is missing,
preserve the existing settings, logs and backups, and seek help restoring the
matching key. Data in other Windows profiles or on disconnected storage may
also depend on it; checking the current profile cannot establish that all
such data is safe.

Earlier local-key and desktop security drafts are retained in Git history for
continued work. Their presence in branch ancestry does not mean every draft
behavior is implemented or validated in the current source tree.
The older Safe Paste handoff prototype is also retained in history only; it is
not the current implementation or an established confinement boundary.
Sanitized snapshots of older vault dismount and build drafts are likewise
retained in history; they do not replace the current vault implementation.
Incomplete DLP and Fleet reporting source snapshots are retained in history
with sensitive fixture files omitted; they are not operational release trees.
An incomplete Fleet authority source snapshot is also retained in history only:
its test-only code, fixtures and integration wiring were omitted, and it does
not implement or enable a recovery authorization boundary.
A separate partial Fleet admission source snapshot is also retained in history
only; files with secret or personal-data indicators and dependent integration
files were omitted. It does not enable or complete Fleet recovery.

## Local maintenance

Local maintenance scans do not establish that every byte on a volume was
inspected. Protected locations, reparse points, cancellation, and traversal
limits can produce partial results. Displayed file sizes are logical lengths;
hard links, compression, sparse files, and filesystem behavior can make actual
space recovery differ. Supported project cleanup uses a native folder picker,
backend-owned candidate identifiers, preview, and live path/identity checks.
It does not accept frontend-supplied deletion paths for project artifacts.
Local operation history is a clearable display aid, not a trusted audit log.

## Reporting non-security defects

Use the normal public issue process for public Free bugs that do not disclose a
security weakness, private implementation, customer data, credentials, or
internal infrastructure. When unsure, email the security address.

Two additional historical Fleet and Shield source variants are preserved in inactive history. Other snapshot files were omitted; this does not enable or complete Fleet recovery.

An earlier Fleet DNS projection test is retained in inactive history. The current filtered Fleet DNS scope remains in effect.
