# Lane 3 handoff: Group Policy / Fleet policy engine (Free)

Branch `lane/370-l3-policy-r2` (on `feat/rollout-370`). Files: `gpo_policy.rs`, `gpo_policy/`, `rollout_policy.rs`, `resources/gpo/*`, one hook in `settings_local_write.rs`, this file. `lib.rs` untouched.

## Contract alignment

- Keys, value names, types, `fleet_settable` and the merge rule are the contract's (`wincmd_rollout::POLICY_REGISTRY` / `merge_policy`). Tests assert the Rust catalogue contains every contract policy with the same type and that `effective_policy` equals `merge_policy` on the same inputs.
- An invalid value (wrong type, out of range, over 1024 chars) counts as "not set" for that layer, as the contract says. Consequence: a mistyped Group Policy value silently leaves the setting to Fleet or the user.
- Group Policy value 0 still beats Fleet (per policy name).
- Fleet cannot set `UpdateSharePath`, `FleetServerUrl`, `EnableMachineMode`.

## Implemented

- `rollout_policy::get_effective_policy` / `is_setting_locked(name)` / `is_setting_locked_cmd`: real (policy-name level, any set value incl. 0 counts as locked).
- Path-level locks (what a policy locks in the settings document): `gpo_policy::is_setting_locked(path) -> LockState {locked, confirmed, source: groupPolicy|fleet|none, mode: replace|requireItems|subtree, value, policy}`.
- Write path (`settings_local_write.rs`, two small hunks, edited with the contract's Lane 3 ownership; coordinator please review): `prepare` first calls `gpo_policy::restore_forced_echoes` (a save that echoes the forced value over a different stored value keeps the stored value; absent stays absent, so the first-run wizard and a UI showing effective values still save), then `validate` calls `gpo_policy::refuse_locked_changes`, which re-reads policy and refuses any other change to a locked path with a message naming Group Policy or Fleet. Unchanged fields pass. Locks are an overlay: nothing here ever rewrites the user's stored value, so removing a policy returns the user's own value.
- Cache 60 s (contract), re-read on every settings write. Unreadable key: last good locks stay (stale), other catalogue settings are refused as "can't confirm" until a read succeeds (retry after 1 s). Never panics on a poisoned lock.

## Policies beyond the contract registry (need adding to `POLICY_REGISTRY` by the integrator, or they stay Group Policy / registry only)

`ForceCasualPersona`, `ForceGuidedInterface`, `SkipFirstRunTour`, `UpdatesManagedByIT`, `HideSavedSitesPanel`, `HideFlowsPanel`, `HideProductivityPanel`, `FixAllExcludeServiceProfile`, `FixAllExcludeClipboardHistory`, `FixAllExcludeClipboardSync` (all DWORD flags, Fleet settable), plus the `LockedSettings` subkey (Group Policy only; Fleet ignores it).

What each locks (settings paths): see `gpo_policy/model.rs` (`POLICIES`). Notable: `HideLockdown`/`HideShred`/`HideTraceWipes` require items `lockdown`/`delete`/`scrubMeta` in `app.hiddenSidebarActions` (trace wipes read as the Scrub Metadata action; confirm); `ForceSecureDNS` locks virtual path `ideal.network.dns.forcedResolverUrl` (no such settings field yet); Fix All exclusions are the virtual list `app.fixAllExcludedFindingIds` (`gpo_policy::fix_all_excluded_finding_ids()`: `services-profile`, `clipboardHistory`, `cloudClipboard` and their `drift:` variants).

## Integration still needed (not done here)

1. `lib.rs`: register `gpo_policy::get_policy_lock` (path-level lock view for the UI) next to `get_managed_policy`. Not registered by this lane.
2. `settings::is_path_locked` (signed-epoch locks) is separate; `gpo_policy::is_setting_locked` is deliberately a different name.
3. `updater.rs` ~220 reads `settings.app.disable_updates` directly and bypasses the overlay: use `gpo_policy::effective_setting_value("app.disableUpdates", ..)` (and `app.autoUpdate`).
4. `RequireStartupPin` forces `startupPin.enabled = true`; `settings.rs` ~3410 rejects enabling with no PIN hash, so the app must prompt PIN setup.
5. Frontend (Lane 4): `useManagedPolicy.ts` `LOCK_MAP`; panel/sidebar visibility unions (`requireItems` values) into `permanentlyHiddenPanels` / `hiddenSidebarActions`; persona/interface switches disabled when `app.persona` / `app.density` locked (both density and legacy `experienceLevel` are locked together); Fix All filter by excluded ids; tour via `app.hideTour`.
6. Backend entry-point guards for Lockdown / Shred / trace wipes (Lane 4): check that `get_effective_policy().values["HideShred"].value` is `true` (not `is_setting_locked`, which is also true when Group Policy sets the value to 0), plus admin mode.
6b. Overlay on read: for `app.permanentlyHiddenPanels` / `app.hiddenSidebarActions`, when the user's value is absent start from the defaults in `settings.rs` (line ~26) before unioning the forced items; `effective_setting_value` unions onto an empty list.
7. Fleet agent (Lane 5): the FleetPolicy key must be SYSTEM/Administrators write only, and Users must keep READ access: if Free cannot read it, every catalogue setting is refused as "can't confirm". Free reads it with the 64-bit view.

## Template

`resources/gpo/commander.admx` + `en-US/commander.adml`: Microsoft namespace, `supportedOn` as a child element (`windows:SUPPORTED_Windows_10_0`), presentation table, `decimal`/`text`/`list` elements. 24 policies = 23 catalogue + `LockedSettings`. Not yet loaded in a real Group Policy console: verify on a VM (never on the live-enrolled PC).
