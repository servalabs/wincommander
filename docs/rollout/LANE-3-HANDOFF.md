# Lane 3 handoff: Group Policy engine (Free)

Branch `lane/370-l3-policy`. Touches only `commander-free/src/gpo_policy.rs`, `gpo_policy/`, `resources/gpo/*`, this file.
Nothing is registered or wired yet; the items below are the integration step.

## Decided contract

| Item | Value |
| --- | --- |
| Group Policy key | `HKLM\SOFTWARE\Policies\ServaLabs\WinCommander` |
| Fleet key | `HKLM\SOFTWARE\ServaLabs\WinCommander\FleetPolicy` (same value names) |
| Generic locks | subkey `LockedSettings` under either key; value name = setting path (`app.persona`), REG_SZ data `true`/`false`/text |
| Precedence | Group Policy value set (any non-empty value, including 0) > Fleet > user value. Fleet cannot override GP; GP binds admins. |
| Flag type | REG_DWORD, non-zero enforces, 0 = "not enforced" (and masks the same name from Fleet) |
| Lock kind | overlay only: the user's stored value is never changed |

Policies (value name -> what it locks, as settings paths):

- `LockTelemetryOff` -> `ideal.privacy.telemetry.windowsDisabled` = true
- `ForceSecureDNS` (REG_SZ, https only, <=512) -> `ideal.network.dns.forcedResolverUrl` = the URL (virtual path: no such field exists yet)
- `DisableSelfDestruct` -> `ideal.privacy.selfDestruct.enabled` = false
- `RequireStartupPin` -> `ideal.privacy.startupPin.enabled` = true
- `ManagedBannerText` (REG_SZ) -> no lock, banner text
- `ForceCasualPersona` -> `app.persona` = "casual"
- `ForceGuidedInterface` -> `app.density` = "guided", `app.experienceLevel` = "simple"
- `SkipFirstRunTour` -> `app.hasSeenMandatoryTour` = true, `app.hideTour` = true
- `UpdatesManagedByIT` -> `app.disableUpdates` = true, `app.autoUpdate` = false
- `HideSavedSitesPanel` / `HideFlowsPanel` / `HideProductivityPanel` -> items `server-apps` / `flows` / `productivity` required in `app.permanentlyHiddenPanels`
- `HideLockdownAction` / `HideShredderAction` / `HideTraceWipeActions` -> items `lockdown` / `delete` / `scrubMeta` required in `app.hiddenSidebarActions` ("trace wipes" is read as the Scrub Metadata action; confirm with owner)
- `FixAllExcludeServiceProfile` / `FixAllExcludeClipboardHistory` / `FixAllExcludeClipboardSync` -> items required in virtual list `app.fixAllExcludedFindingIds`: `services-profile`; `clipboardHistory` + `drift:clipboardHistory`; `cloudClipboard` + `drift:cloudClipboard`

Lock modes in the result: `replace` (value is the forced value), `requireItems` (value is the list of forced items; the user's own items stay editable and are unioned in), `subtree` (an ancestor path is locked via `LockedSettings`).

## Rust API (`gpo_policy`)

- `is_setting_locked(path) -> LockState { locked, confirmed, source: groupPolicy|fleet|none, mode, value, policy }`. `confirmed == false` means "cannot confirm" (unreadable key or malformed policy value); never treat it as free.
- `refuse_if_locked(path) -> Result<(), String>`; `refuse_changed_if_locked(path, current, proposed)` lets unchanged values through for whole-document saves.
- `effective_setting_value(path, user) -> Option<Value>`.
- `fix_all_excluded_finding_ids() -> Vec<String>`.
- `#[tauri::command] get_policy_lock(path)`. Deliberately NOT named `is_setting_locked`: `settings::is_setting_locked` already exists (signed-epoch locks, used by `useSettings.ts`).
- `get_managed_policy` is unchanged in shape; it now also reports the new names (canonical case).
- Cache: 5 s on success, 1 s retry after a failed read; a failed read keeps the last good locks (stale) and reports other paths as unconfirmed.

## Integration needed (not done here)

lib.rs
1. Register `gpo_policy::get_policy_lock` next to `gpo_policy::get_managed_policy` (line ~3144).

settings.rs (write path)
2. `is_path_locked` (line ~3556) should also OR in `gpo_policy::is_setting_locked(path).locked`.
3. Call `gpo_policy::refuse_changed_if_locked(path, current, proposed)` for every changed leaf in `patch_settings`/`local_write` (return the Err string to the UI as-is; it names the source). Importing a settings file and profile import go through the same check.
4. On read, apply `effective_setting_value` as an overlay for returned settings (do not persist it).
5. `RequireStartupPin` with no `real_hash` is rejected at settings.rs ~3410: the policy forces enabled=true, so the app must prompt PIN setup instead of failing.

updater.rs
6. Line ~220 reads `settings.app.disable_updates` directly and would bypass the overlay: use the effective value (`app.disableUpdates`) there and for `app.autoUpdate`.

Frontend
7. `useManagedPolicy.ts` `LOCK_MAP` only maps `LockTelemetryOff -> telemetry`; extend it or (better) call `get_policy_lock` per setting path.
8. Fix All (`automaticFixAll.ts`, manual Fix All in the dashboard): filter out findings whose id is in `fix_all_excluded_finding_ids()` (ids include `drift:` variants).
9. Panel and sidebar visibility (`visibilityDefaults.ts`, `RightSidebar.tsx`, `VisibilityTable.tsx`): union forced items into `permanentlyHiddenPanels` / `hiddenSidebarActions` and show those rows as locked.
10. `PersonaSwitch.tsx` / `ExperienceLevelSwitch.tsx`: disable and show "managed" when `app.persona` / `app.density` are locked. Both `app.density` and legacy `app.experienceLevel` are locked together.
11. Tour: respect `app.hideTour` / `app.hasSeenMandatoryTour` overlay in `GuideHost.tsx`.

Fleet side
12. Whatever writes `FleetPolicy` (commander-svc / Fleet agent) should ACL the key admin/SYSTEM-write only and use the same value names. Free only reads it. GP and Fleet are read with the 64-bit registry view.

## Template install

`resources/gpo/commander.admx` + `en-US/commander.adml` -> `%SystemRoot%\PolicyDefinitions` or the central store. Namespace, `supportedOn` child element (`windows:SUPPORTED_Windows_10_0`) and the ADML `presentationTable` were corrected in this lane; the old file used a non-Microsoft namespace and would not load. A real load in Group Policy Management / `gpedit.msc` is still unverified: do it on a VM (not on the live-enrolled PC).
