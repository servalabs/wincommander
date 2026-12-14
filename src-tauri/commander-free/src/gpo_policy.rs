// SPDX-License-Identifier: AGPL-3.0-or-later
// src-tauri/commander-free/src/gpo_policy.rs
//
// Group Policy / Fleet policy engine (Free side)
// ──────────────────────────────────────────────────────────────────
// Managed policy comes from two machine-wide registry keys, same value names
// in both:
//
//   1. HKLM\SOFTWARE\Policies\ServaLabs\WinCommander          Group Policy
//   2. HKLM\SOFTWARE\ServaLabs\WinCommander\FleetPolicy        Fleet
//
// Effective value of a setting: Group Policy if set; else Fleet; else the
// user's own value. Fleet cannot override Group Policy and Group Policy binds
// local administrators too. A lock is an overlay: the user's stored value is
// never overwritten, so removing a policy gives the user their own value back.
//
// Layout:
//   gpo_policy/model.rs    policy catalogue (names, types, what each locks)
//   gpo_policy/reader.rs   read-only registry access behind a trait
//   gpo_policy/resolve.rs  pure parsing + lock resolution + write refusal
//   gpo_policy/engine.rs   TTL cache with injected reader/clock
//
// Registry values (REG_DWORD, 1 = enforced; 0 normally enforces nothing but still counts as
// set by Group Policy, so it blocks Fleet for that name; absent = not configured;
// see resolve.rs): LockTelemetryOff, ForceSecureDNS (REG_SZ https URL),
// DisableSelfDestruct, RequireStartupPin, ManagedBannerText (REG_SZ),
// ForceCasualPersona, ForceGuidedInterface, SkipFirstRunTour,
// UpdatesManagedByIT, HideSavedSitesPanel, HideFlowsPanel,
// HideProductivityPanel, HideLockdown, HideShred,
// HideTraceWipes, FixAllExcludeServiceProfile,
// FixAllExcludeClipboardHistory, FixAllExcludeClipboardSync.
// Generic locks: REG_SZ entries under <key>\LockedSettings, value name = the
// setting path ("app.persona"), data = "true" | "false" | text.
//
// Adding a policy: add a row to gpo_policy/model.rs, a <policy> in
// resources/gpo/commander.admx and its strings in en-US/commander.adml (the
// consistency tests fail until all three agree).
//
// Wiring into settings writes and the frontend is documented in
// docs/rollout/LANE-3-HANDOFF.md; nothing here is registered in lib.rs yet.

// Public engine API is consumed by the integration step, not yet by lib.rs.
#[allow(dead_code)]
mod engine;
mod model;
pub(crate) mod network;
pub(crate) mod pages;
pub(crate) mod report;
#[allow(dead_code)]
mod reader;
#[allow(dead_code)]
mod resolve;

#[cfg(test)]
mod admx_tests;
#[cfg(test)]
mod engine_tests;

pub use model::FIX_ALL_EXCLUSIONS_PATH;
pub use resolve::LockState;

use engine::{PolicyEngine, SystemClock};
use reader::{PolicyReader, PolicyRoot, RawValue, RegistryReader};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeMap;

// ── Process-wide engine ──────────────────────────────────────────────────────

/// Tests never read the real registry. The test engine is per thread (each test runs on its own
/// thread) and sees an empty hive unless the test sets one with `test_support`, so a test that
/// pretends a policy is set cannot leak into another test. Policy behaviour itself is tested
/// with injected readers (engine_tests.rs).
#[cfg(test)]
struct NoPolicyReader;
#[cfg(test)]
thread_local! {
    static TEST_GROUP_POLICY: std::cell::RefCell<Vec<(String, RawValue)>> = const { std::cell::RefCell::new(Vec::new()) };
    static TEST_FLEET_POLICY: std::cell::RefCell<Vec<(String, RawValue)>> = const { std::cell::RefCell::new(Vec::new()) };
}
#[cfg(test)]
impl PolicyReader for NoPolicyReader {
    fn read_values(&self, root: PolicyRoot, locked_settings: bool) -> Result<Vec<(String, RawValue)>, reader::ReadError> {
        if locked_settings {
            return Ok(Vec::new());
        }
        Ok(match root {
            PolicyRoot::GroupPolicy => TEST_GROUP_POLICY.with(|v| v.borrow().clone()),
            PolicyRoot::Fleet => TEST_FLEET_POLICY.with(|v| v.borrow().clone()),
        })
    }
}
#[cfg(test)]
type ActiveReader = NoPolicyReader;
#[cfg(not(test))]
type ActiveReader = RegistryReader;

/// Test-only: set the policy the process-wide engine reads, for the calling thread.
#[cfg(test)]
pub(crate) mod test_support {
    use super::{engine, RawValue, TEST_FLEET_POLICY, TEST_GROUP_POLICY};

    fn to_raw(values: &[(&str, u32)]) -> Vec<(String, RawValue)> {
        values.iter().map(|(name, value)| ((*name).to_string(), RawValue::Dword(*value))).collect()
    }

    /// DWORD values of the Group Policy key (replaces the previous ones).
    pub(crate) fn set_group_policy(values: &[(&str, u32)]) {
        TEST_GROUP_POLICY.with(|v| *v.borrow_mut() = to_raw(values));
        engine().invalidate();
    }

    /// DWORD values of the Fleet key (replaces the previous ones).
    pub(crate) fn set_fleet_policy(values: &[(&str, u32)]) {
        TEST_FLEET_POLICY.with(|v| *v.borrow_mut() = to_raw(values));
        engine().invalidate();
    }

    /// REG_SZ values of the Group Policy key (replaces the previous ones, DWORDs included).
    pub(crate) fn set_group_policy_text(values: &[(&str, &str)]) {
        TEST_GROUP_POLICY.with(|v| {
            *v.borrow_mut() = values.iter().map(|(n, t)| ((*n).to_string(), RawValue::Str((*t).to_string()))).collect();
        });
        engine().invalidate();
    }

    /// REG_SZ values of the Fleet key (replaces the previous ones, DWORDs included).
    pub(crate) fn set_fleet_policy_text(values: &[(&str, &str)]) {
        TEST_FLEET_POLICY.with(|v| {
            *v.borrow_mut() = values.iter().map(|(n, t)| ((*n).to_string(), RawValue::Str((*t).to_string()))).collect();
        });
        engine().invalidate();
    }

    pub(crate) fn clear() {
        set_group_policy(&[]);
        set_fleet_policy(&[]);
    }
}

fn engine() -> &'static PolicyEngine<ActiveReader, SystemClock> {
    #[cfg(not(test))]
    {
        static ENGINE: std::sync::OnceLock<PolicyEngine<ActiveReader, SystemClock>> = std::sync::OnceLock::new();
        ENGINE.get_or_init(|| PolicyEngine::new(RegistryReader, SystemClock::new()))
    }
    #[cfg(test)]
    {
        thread_local! {
            static ENGINE: &'static PolicyEngine<ActiveReader, SystemClock> =
                Box::leak(Box::new(PolicyEngine::new(NoPolicyReader, SystemClock::new())));
        }
        ENGINE.with(|engine| *engine)
    }
}

/// Contract view: every policy name set by Group Policy, else Fleet.
pub fn effective_policy() -> wincmd_rollout::EffectivePolicy {
    engine().effective_policy()
}

/// Is the policy registry name (for example "HideShred") set by Group Policy
/// or Fleet? A set value of 0 still counts: Group Policy decided.
pub fn is_policy_locked(name: &str) -> bool {
    effective_policy().is_locked(name)
}

/// Lock state of one setting path ("app.persona"). Cheap: served from a
/// cache. `confirmed == false` means policy state could not be determined;
/// treat it as "cannot confirm", not as free.
#[allow(dead_code)]
pub fn is_setting_locked(path: &str) -> LockState {
    engine().lock_state(path)
}

/// `Err` with a message naming the source when `path` is locked (or its policy
/// state cannot be confirmed). Re-reads policy first. For handlers that change
/// one setting.
#[allow(dead_code)]
pub fn refuse_if_locked(path: &str) -> Result<(), String> {
    engine().invalidate();
    match resolve::write_refusal(path, &engine().lock_state(path), None, None) {
        Some(msg) => Err(msg),
        None => Ok(()),
    }
}

/// Refusal text for a command that changes Windows DNS (Set/Clear-SecureDNS, DNS censorship
/// protection) while `ForceSecureDNS` owns the DNS settings, or while that cannot be confirmed.
/// Re-reads policy first. The settings lock alone is not enough: the DNS panel applies the change to
/// Windows before it records it, so the command itself is refused.
pub fn dns_change_refusal() -> Option<String> {
    let engine = engine();
    engine.invalidate();
    let state = engine.lock_state(model::DNS_SETTINGS_PATH);
    if !state.confirmed {
        return Some("Can't confirm whether DNS settings are controlled by your organisation's policy right now, so nothing was changed. Try again in a moment.".to_string());
    }
    if !state.locked {
        return None;
    }
    let by = match state.source {
        resolve::LockSource::Fleet => "your Fleet administrator",
        _ => "Group Policy",
    };
    Some(format!("DNS settings are managed by {by} (ForceSecureDNS) and can't be changed here. Ask your IT administrator."))
}

/// The settings write path: refuse a change that touches any policy-locked
/// setting. `documents` yields the full settings JSON before and after the
/// change; it only runs when a policy is active or its state is doubtful, so
/// an unmanaged PC pays one cached check. Re-reads policy first.
pub fn refuse_locked_changes(
    documents: impl FnOnce() -> Result<(Value, Value), String>,
) -> Result<(), String> {
    let engine = engine();
    engine.invalidate();
    if !engine.needs_checking() {
        return Ok(());
    }
    let (before, after) = documents()?;
    match resolve::locked_change_refusal(&engine.snapshot(), &before, &after) {
        Some(msg) => Err(msg),
        None => Ok(()),
    }
}

/// Settings write path, step 1: where the change echoes a policy-forced value
/// over a different stored value, put the stored value back (never overwrite
/// the user's own value while locked). `documents` yields the full settings
/// JSON before and after; it only runs when a policy is active. Returns the
/// corrected `after` document, or `None` when nothing needed restoring.
pub fn restore_forced_echoes(
    documents: impl FnOnce() -> Result<(Value, Value), String>,
) -> Result<Option<Value>, String> {
    let engine = engine();
    engine.invalidate();
    if !engine.needs_checking() {
        return Ok(None);
    }
    let (before, mut after) = documents()?;
    Ok(resolve::restore_forced_echoes(&engine.snapshot(), &before, &mut after).then_some(after))
}

/// The value to show and act on: the policy overlay when locked, else the
/// user's own value. Never persist the result.
#[allow(dead_code)]
pub fn effective_setting_value(path: &str, user: Option<&Value>) -> Option<Value> {
    resolve::effective_value(&engine().lock_state(path), user)
}

/// Finding ids Fix All must skip because policy excludes them.
#[allow(dead_code)]
pub fn fix_all_excluded_finding_ids() -> Vec<String> {
    match engine().lock_state(FIX_ALL_EXCLUSIONS_PATH).value {
        Some(Value::Array(items)) => items
            .into_iter()
            .filter_map(|v| v.as_str().map(str::to_string))
            .collect(),
        _ => Vec::new(),
    }
}

/// IPC wrapper for the path-level lock view (registered in lib.rs). Named
/// differently from `settings::is_setting_locked`, which answers for
/// signed-epoch locks.
#[tauri::command]
pub fn get_policy_lock(path: String) -> LockState {
    is_setting_locked(&path)
}

// ── Public types ─────────────────────────────────────────────────────────────

/// Serialised result returned by `get_managed_policy`.
///
/// `managed` is `true` iff at least one recognised policy value was present
/// in the registry.  When `managed` is `false` the UI shows nothing.
///
/// `source` is a human-readable string indicating where the policy came from
/// (e.g. `"HKLM\\SOFTWARE\\Policies\\ServaLabs\\WinCommander"`).  It is the
/// empty string when no policy is present or on non-Windows.
///
/// `values` is a camelCase BTreeMap of all recognised keys that were found with a
/// VALID value, and their normalised values (the same validation the engine uses):
///   - flag DWORD 0/1+   → `serde_json::Value::Bool(false/true)`
///   - count DWORD       → `serde_json::Value::Number` inside the policy's range
///   - REG_SZ text       → `serde_json::Value::String(...)`, trimmed, not blank
///
/// `invalid` lists the recognised names that were set with the wrong type or out of range.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[derive(Default)]
pub struct ManagedPolicy {
    pub managed: bool,
    pub source: String,
    pub values: BTreeMap<String, serde_json::Value>,
    /// Recognised names that Group Policy set to a value of the wrong type or out of range.
    /// They enforce nothing (the engine rejects them) but still block Fleet for that name, so
    /// they are listed here, never in `values`. Names only.
    #[serde(default)]
    pub invalid: Vec<String>,
}

// ── Pure, unit-testable core ─────────────────────────────────────────────────

/// Normalise raw registry reads into a typed `ManagedPolicy`.
///
/// Rules:
///   - Values whose name is not in `the policy catalogue` are dropped.
///   - A value is checked against the type of ITS policy, exactly as the engine does
///     (`resolve::normalise`): a flag must be a DWORD (a `Bool` is a DWORD already normalised by
///     the caller), a count must be a DWORD inside its range, text must be a string no longer
///     than its limit. A blank string is "not configured" and is dropped.
///   - A value of the wrong type or out of range enforces nothing, but Group Policy did set the
///     name (it still blocks Fleet), so the name goes to `invalid`, never into `values`. The
///     banner and the toggle locks must not claim an enforcement that does not happen.
///   - Any other JSON variant (null, array, object) is not a registry type and is dropped.
///
/// `managed` is set to `true` iff at least one recognised name is present (valid or invalid).
pub fn parse_policy(values: &[(String, serde_json::Value)]) -> ManagedPolicy {
    let mut map: BTreeMap<String, serde_json::Value> = BTreeMap::new();
    let mut invalid: Vec<String> = Vec::new();

    for (name, raw) in values {
        // Only accept values we explicitly recognise.
        let Some(def) = model::find_policy(name) else {
            continue;
        };

        let normalised = match (def.kind, raw) {
            (model::Kind::Flag, serde_json::Value::Bool(b)) => Some(serde_json::Value::Bool(*b)),
            (model::Kind::Flag, serde_json::Value::Number(n)) => {
                // DWORD: any non-zero value → true.
                let as_u = n.as_u64().unwrap_or_else(|| n.as_i64().unwrap_or(0) as u64);
                Some(serde_json::Value::Bool(as_u != 0))
            }
            (model::Kind::Count { min, max }, serde_json::Value::Number(n)) => n
                .as_u64()
                .filter(|v| *v >= u64::from(min) && *v <= u64::from(max))
                .map(serde_json::Value::from),
            (model::Kind::Text { max_len }, serde_json::Value::String(s)) => {
                let t = s.trim();
                if t.is_empty() {
                    continue; // blank = not configured
                }
                (t.chars().count() <= max_len).then(|| serde_json::Value::String(t.to_string()))
            }
            // null, array, object: not a registry type at all.
            (_, serde_json::Value::Null | serde_json::Value::Array(_) | serde_json::Value::Object(_)) => continue,
            // A recognised name with a value of the wrong type.
            _ => None,
        };

        match normalised {
            Some(value) => {
                map.insert(def.name.to_string(), value);
            }
            None => {
                if !invalid.iter().any(|n| n == def.name) {
                    invalid.push(def.name.to_string());
                }
            }
        }
    }

    let managed = !map.is_empty() || !invalid.is_empty();
    ManagedPolicy {
        managed,
        source: if managed {
            model::GP_SOURCE_LABEL.to_string()
        } else {
            String::new()
        },
        values: map,
        invalid,
    }
}

// ── Registry reader ───────────────────────────────────────────────────────────

/// Raw values of the Group Policy key for the banner overlay. An absent or
/// unreadable key yields an empty list here; lock decisions never use this
/// path (they go through the engine, which tells the two cases apart).
pub fn read_registry_policy() -> Vec<(String, serde_json::Value)> {
    let values = RegistryReader
        .read_values(PolicyRoot::GroupPolicy, false)
        .unwrap_or_default();
    values
        .into_iter()
        .filter_map(|(name, raw)| match raw {
            RawValue::Dword(n) => Some((name, serde_json::Value::Number(n.into()))),
            RawValue::Str(s) => Some((name, serde_json::Value::String(s))),
            RawValue::Unsupported => None,
        })
        .collect()
}

// ── Tauri command ─────────────────────────────────────────────────────────────

/// Read the managed policy overlay from the Group Policy registry hive and
/// return a normalised `ManagedPolicy`.
///
/// This command is ungated (no `require_paid`): the presence or absence of
/// managed policy is always visible to the user so they know whether their
/// organisation controls any settings.
#[tauri::command]
pub fn get_managed_policy() -> ManagedPolicy {
    let raw = read_registry_policy();
    parse_policy(&raw)
}

// ── Unit tests ────────────────────────────────────────────────────────────────

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn kv(name: &str, v: serde_json::Value) -> (String, serde_json::Value) {
        (name.to_string(), v)
    }

    #[test]
    fn dns_commands_are_refused_while_force_secure_dns_is_set_and_only_then() {
        test_support::clear();
        assert!(dns_change_refusal().is_none(), "no policy, no refusal");

        test_support::set_group_policy_text(&[("ForceSecureDNS", "https://1.1.1.1/dns-query")]);
        let message = dns_change_refusal().expect("refused under Group Policy");
        assert!(message.contains("Group Policy") && message.contains("ForceSecureDNS"), "{message}");

        test_support::clear();
        test_support::set_fleet_policy_text(&[("ForceSecureDNS", "https://1.1.1.1/dns-query")]);
        assert!(dns_change_refusal().expect("refused under Fleet").contains("Fleet"));

        // A value Group Policy set but the engine cannot use (a DWORD for a text policy) locks nothing.
        test_support::clear();
        test_support::set_group_policy(&[("ForceSecureDNS", 1)]);
        assert!(dns_change_refusal().is_none());
        test_support::clear();
    }

    #[test]
    fn empty_input_yields_not_managed() {
        let p = parse_policy(&[]);
        assert!(!p.managed);
        assert!(p.values.is_empty());
        assert!(p.source.is_empty());
    }




    #[test]
    fn unknown_keys_are_ignored() {
        let input = [
            kv("LockTelemetryOff", json!(1u32)),
            kv("SomeUnknownFuturePolicyKey", json!(1u32)),
        ];
        let p = parse_policy(&input);
        assert!(p.managed);
        assert_eq!(p.values.len(), 1);
        assert!(p.values.contains_key("LockTelemetryOff"));
        assert!(!p.values.contains_key("SomeUnknownFuturePolicyKey"));
    }

    #[test]
    fn mixed_types_all_recognised() {
        let input = [
            kv("LockTelemetryOff", json!(1u32)),
            kv("ForceSecureDNS", json!("https://1.1.1.1/dns-query")),
            kv("DisableSelfDestruct", json!(0u32)),
            kv("RequireStartupPin", json!(1u32)),
            kv("ManagedBannerText", json!("Contact IT: helpdesk@acme.com")),
        ];
        let p = parse_policy(&input);
        assert!(p.managed);
        assert_eq!(p.values.len(), 5);
        assert_eq!(p.values["LockTelemetryOff"], json!(true));
        assert_eq!(p.values["DisableSelfDestruct"], json!(false));
        assert_eq!(p.values["RequireStartupPin"], json!(true));
        assert_eq!(
            p.values["ManagedBannerText"],
            json!("Contact IT: helpdesk@acme.com")
        );
    }

    #[test]
    fn bool_variant_passes_through() {
        // Covers the case where the caller pre-normalised a DWORD to bool.
        let input = [kv("RequireStartupPin", json!(true))];
        let p = parse_policy(&input);
        assert!(p.managed);
        assert_eq!(p.values["RequireStartupPin"], json!(true));
    }

    // ── Wrong-typed values (found in the 3.7.0 lab) ─────────────────────────
    // The engine (resolve.rs `normalise`) enforces nothing for a flag that is not a
    // REG_DWORD, yet Group Policy still counts as having set the name. The banner and
    // the toggle locks must not claim an enforcement that does not happen.

    #[test]
    fn flag_written_as_text_is_not_reported_as_a_value() {
        // Lab 2026-12-10: RequireStartupPin = REG_SZ "yes" was shown as "Startup PIN required: yes"
        // although the engine enforces nothing for it.
        let p = parse_policy(&[kv("RequireStartupPin", json!("yes"))]);
        assert!(!p.values.contains_key("RequireStartupPin"), "a wrong-typed flag must not be shown as set");
        assert_eq!(p.invalid, vec!["RequireStartupPin".to_string()]);
        // Group Policy did set the name (it blocks Fleet), so the PC is still managed.
        assert!(p.managed);
        assert!(!p.source.is_empty());
    }

    #[test]
    fn wrong_typed_flag_does_not_lock_a_toggle() {
        // The frontend locks the telemetry toggle when `values.LockTelemetryOff` is truthy; any
        // text, even "no", is truthy, so the value must not reach `values`.
        for text in ["yes", "no", "0", "true"] {
            let p = parse_policy(&[kv("LockTelemetryOff", json!(text))]);
            assert!(p.values.is_empty(), "{text}: {:?}", p.values);
            assert_eq!(p.invalid, vec!["LockTelemetryOff".to_string()]);
        }
    }

    #[test]
    fn text_policy_written_as_dword_is_invalid() {
        let p = parse_policy(&[kv("ForceSecureDNS", json!(1u32))]);
        assert!(p.values.is_empty());
        assert_eq!(p.invalid, vec!["ForceSecureDNS".to_string()]);
        // The same for a DWORD that the caller already turned into a bool.
        let b = parse_policy(&[kv("ForceSecureDNS", json!(true))]);
        assert!(b.values.is_empty());
        assert_eq!(b.invalid, vec!["ForceSecureDNS".to_string()]);
    }

    #[test]
    fn count_policy_is_a_number_inside_its_range() {
        let ok = parse_policy(&[kv("AdminModeIdleMinutes", json!(15u32))]);
        assert_eq!(ok.values["AdminModeIdleMinutes"], json!(15));
        assert!(ok.invalid.is_empty());
        for bad in [json!(0u32), json!(61u32), json!("15"), json!(true)] {
            let p = parse_policy(&[kv("AdminModeIdleMinutes", bad.clone())]);
            assert!(p.values.is_empty(), "{bad}");
            assert_eq!(p.invalid, vec!["AdminModeIdleMinutes".to_string()], "{bad}");
        }
    }

    #[test]
    fn blank_or_overlong_text_follows_the_engine() {
        // A blank string is "not configured": not managed, not invalid.
        let blank = parse_policy(&[kv("ManagedBannerText", json!("   "))]);
        assert!(!blank.managed);
        assert!(blank.invalid.is_empty());
        let long = parse_policy(&[kv("ForceSecureDNS", json!("x".repeat(1025)))]);
        assert!(long.values.is_empty());
        assert_eq!(long.invalid, vec!["ForceSecureDNS".to_string()]);
        let trimmed = parse_policy(&[kv("ManagedBannerText", json!("  Call IT  "))]);
        assert_eq!(trimmed.values["ManagedBannerText"], json!("Call IT"));
    }

    #[test]
    fn valid_and_invalid_values_are_reported_side_by_side() {
        let p = parse_policy(&[
            kv("LockTelemetryOff", json!(1u32)),
            kv("RequireStartupPin", json!("yes")),
            kv("RequireStartupPin", json!("again")),
        ]);
        assert_eq!(p.values["LockTelemetryOff"], json!(true));
        assert_eq!(p.invalid, vec!["RequireStartupPin".to_string()], "listed once");
    }

    #[test]
    fn parse_policy_agrees_with_the_engine_on_what_is_valid() {
        // The banner and the engine must never disagree: a name is in `values` exactly when the
        // engine's validation accepts the raw value.
        use reader::RawValue;
        let cases: [(&str, serde_json::Value, RawValue); 6] = [
            ("RequireStartupPin", json!(1u32), RawValue::Dword(1)),
            ("RequireStartupPin", json!("yes"), RawValue::Str("yes".into())),
            ("ForceSecureDNS", json!("https://dns.example/q"), RawValue::Str("https://dns.example/q".into())),
            ("ForceSecureDNS", json!(1u32), RawValue::Dword(1)),
            ("AdminModeIdleMinutes", json!(70u32), RawValue::Dword(70)),
            ("AdminModeIdleMinutes", json!(30u32), RawValue::Dword(30)),
        ];
        for (name, json_value, raw) in cases {
            let shown = parse_policy(&[kv(name, json_value)]).values.contains_key(name);
            let source = resolve::parse_source(&[(name.to_string(), raw)], &[], &Default::default(), false);
            let enforced_value = source.policies.contains_key(name);
            assert_eq!(shown, enforced_value, "{name}");
        }
    }

    #[test]
    fn source_populated_only_when_managed() {
        let managed = parse_policy(&[kv("LockTelemetryOff", json!(1u32))]);
        assert!(!managed.source.is_empty());

        let not_managed = parse_policy(&[]);
        assert!(not_managed.source.is_empty());
    }
}
