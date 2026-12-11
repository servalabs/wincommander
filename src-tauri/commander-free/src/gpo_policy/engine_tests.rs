// SPDX-License-Identifier: AGPL-3.0-or-later
// Pure tests for the policy engine. The registry is an in-memory fake and the
// clock is a counter: nothing here reads or writes the real registry.

use super::engine::{Clock, PolicyEngine, FAILURE_RETRY_MS, SUCCESS_TTL_MS};
use super::model::{Kind, FIX_ALL_EXCLUSIONS_PATH, HIDDEN_ACTIONS_PATH, HIDDEN_PANELS_PATH, POLICIES};
use super::reader::{PolicyReader, PolicyRoot, RawValue, ReadError};
use super::resolve::{
    effective_value, locked_change_refusal, restore_forced_echoes, write_refusal, LockMode, LockSource,
    LockState,
};
use wincmd_rollout::{merge_policy, PolicyKind, PolicySource, POLICY_REGISTRY};
use serde_json::{json, Value};
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

type Values = Vec<(String, RawValue)>;

#[derive(Default)]
struct Hive {
    gp: Values,
    gp_list: Values,
    fleet: Values,
    fleet_list: Values,
    fail: bool,
    panic_next: bool,
    reads: u32,
}

#[derive(Clone, Default)]
struct Fake(Arc<Mutex<Hive>>);

impl PolicyReader for Fake {
    fn read_values(&self, root: PolicyRoot, list: bool) -> Result<Values, ReadError> {
        let mut h = self.0.lock().unwrap();
        h.reads += 1;
        if h.panic_next {
            h.panic_next = false;
            drop(h);
            panic!("reader blew up");
        }
        if h.fail {
            return Err(ReadError("access denied".into()));
        }
        Ok(match (root, list) {
            (PolicyRoot::GroupPolicy, false) => h.gp.clone(),
            (PolicyRoot::GroupPolicy, true) => h.gp_list.clone(),
            (PolicyRoot::Fleet, false) => h.fleet.clone(),
            (PolicyRoot::Fleet, true) => h.fleet_list.clone(),
        })
    }
}

#[derive(Clone, Default)]
struct Tick(Arc<AtomicU64>);

impl Tick {
    fn advance(&self, ms: u64) {
        self.0.fetch_add(ms, Ordering::SeqCst);
    }
}

impl Clock for Tick {
    fn now_ms(&self) -> u64 {
        self.0.load(Ordering::SeqCst)
    }
}

struct Rig {
    hive: Fake,
    clock: Tick,
    engine: PolicyEngine<Fake, Tick>,
}

fn rig() -> Rig {
    let hive = Fake::default();
    let clock = Tick::default();
    let engine = PolicyEngine::new(hive.clone(), clock.clone());
    Rig { hive, clock, engine }
}

fn dw(name: &str, v: u32) -> (String, RawValue) {
    (name.to_string(), RawValue::Dword(v))
}
fn sz(name: &str, v: &str) -> (String, RawValue) {
    (name.to_string(), RawValue::Str(v.to_string()))
}

impl Rig {
    fn set(&self, f: impl FnOnce(&mut Hive)) {
        f(&mut self.hive.0.lock().unwrap());
        self.clock.advance(SUCCESS_TTL_MS + 1);
    }
}

fn assert_free(s: &LockState) {
    assert!(!s.locked && s.confirmed && s.source == LockSource::None && s.value.is_none(), "{s:?}");
}

#[test]
fn unmanaged_machine_is_free_and_confirmed() {
    let r = rig();
    assert_free(&r.engine.lock_state("app.persona"));
    assert_free(&r.engine.lock_state("anything.else"));
}

#[test]
fn group_policy_flag_locks_to_the_forced_value() {
    let r = rig();
    r.set(|h| h.gp = vec![dw("ForceCasualPersona", 1)]);
    let s = r.engine.lock_state("app.persona");
    assert!(s.locked && s.confirmed);
    assert_eq!(s.source, LockSource::GroupPolicy);
    assert_eq!(s.mode, Some(LockMode::Replace));
    assert_eq!(s.value, Some(json!("casual")));
    assert_eq!(s.policy.as_deref(), Some("ForceCasualPersona"));
    assert_free(&r.engine.lock_state("app.density"));
}

#[test]
fn interface_lock_covers_density_and_legacy_experience_level() {
    let r = rig();
    r.set(|h| h.gp = vec![dw("ForceGuidedInterface", 1)]);
    assert_eq!(r.engine.lock_state("app.density").value, Some(json!("guided")));
    assert_eq!(r.engine.lock_state("app.experienceLevel").value, Some(json!("simple")));
}

#[test]
fn skip_tour_and_updates_policies_lock_both_of_their_settings() {
    let r = rig();
    r.set(|h| h.gp = vec![dw("SkipFirstRunTour", 1), dw("UpdatesManagedByIT", 1)]);
    for (path, v) in [
        ("app.hasSeenMandatoryTour", true),
        ("app.hideTour", true),
        ("app.disableUpdates", true),
        ("app.autoUpdate", false),
    ] {
        assert_eq!(r.engine.lock_state(path).value, Some(json!(v)), "{path}");
    }
}

#[test]
fn existing_five_policies_lock_what_they_say() {
    let r = rig();
    r.set(|h| {
        h.gp = vec![
            dw("LockTelemetryOff", 1),
            sz("ForceSecureDNS", "https://1.1.1.1/dns-query"),
            dw("DisableSelfDestruct", 1),
            dw("RequireStartupPin", 1),
            sz("ManagedBannerText", "Call IT"),
        ]
    });
    assert_eq!(r.engine.lock_state("ideal.privacy.telemetry.windowsDisabled").value, Some(json!(true)));
    assert_eq!(r.engine.lock_state("ideal.privacy.selfDestruct.enabled").value, Some(json!(false)));
    assert_eq!(r.engine.lock_state("ideal.privacy.startupPin.enabled").value, Some(json!(true)));
    // The DNS settings object is locked as a whole; the URL is the policy's value, reported with the lock.
    let dns = r.engine.lock_state("ideal.network.dns");
    assert_eq!(dns.value, Some(json!("https://1.1.1.1/dns-query")));
    assert_eq!(dns.policy.as_deref(), Some("ForceSecureDNS"));
    for field in ["provider", "controlDFilterSlug", "censorshipProtection", "ipv4Preference", "swissFirewallConfig.dohId"] {
        let state = r.engine.lock_state(&format!("ideal.network.dns.{field}"));
        assert!(state.locked && state.mode == Some(LockMode::Subtree), "{field}: {state:?}");
        assert_eq!(state.policy.as_deref(), Some("ForceSecureDNS"));
    }
    assert_free(&r.engine.lock_state("ideal.network.hosts.enabledBlocklists"));
    assert_free(&r.engine.lock_state("ideal.network.wifiGuard.enabled"));
    assert_eq!(r.engine.banner_text().as_deref(), Some("Call IT"));
}

#[test]
fn zero_or_absent_flag_does_not_lock() {
    let r = rig();
    r.set(|h| h.gp = vec![dw("ForceCasualPersona", 0)]);
    assert_free(&r.engine.lock_state("app.persona"));
}

#[test]
fn flag_accepts_any_nonzero_dword_and_any_name_case() {
    let r = rig();
    r.set(|h| h.gp = vec![dw("forcecasualpersona", 7), dw("HideFlowsPanel", 1)]);
    assert!(r.engine.lock_state("app.persona").locked);
    assert!(r.engine.lock_state(HIDDEN_PANELS_PATH).locked);
}

#[test]
fn fleet_alone_can_lock_and_is_labelled_fleet() {
    let r = rig();
    r.set(|h| h.fleet = vec![dw("ForceCasualPersona", 1)]);
    let s = r.engine.lock_state("app.persona");
    assert!(s.locked);
    assert_eq!(s.source, LockSource::Fleet);
    assert_eq!(s.value, Some(json!("casual")));
}

#[test]
fn group_policy_value_beats_fleet_for_the_same_setting() {
    let r = rig();
    r.set(|h| {
        h.gp_list = vec![sz("app.persona", "secure")];
        h.fleet = vec![dw("ForceCasualPersona", 1)];
    });
    let s = r.engine.lock_state("app.persona");
    assert_eq!(s.source, LockSource::GroupPolicy);
    assert_eq!(s.value, Some(json!("secure")));
}

#[test]
fn group_policy_zero_masks_the_same_policy_from_fleet() {
    let r = rig();
    r.set(|h| {
        h.gp = vec![dw("ForceCasualPersona", 0)];
        h.fleet = vec![dw("ForceCasualPersona", 1), dw("ForceGuidedInterface", 1)];
    });
    assert_free(&r.engine.lock_state("app.persona"));
    // Policies GP did not set still come from Fleet.
    assert_eq!(r.engine.lock_state("app.density").source, LockSource::Fleet);
}

#[test]
fn removing_the_policy_returns_the_users_own_value() {
    let r = rig();
    let user = json!("secure"); // what the user stored; the engine must never touch it
    r.set(|h| h.gp = vec![dw("ForceCasualPersona", 1)]);
    let locked = r.engine.lock_state("app.persona");
    assert_eq!(effective_value(&locked, Some(&user)), Some(json!("casual")));

    r.set(|h| h.gp.clear());
    let free = r.engine.lock_state("app.persona");
    assert_free(&free);
    assert_eq!(effective_value(&free, Some(&user)), Some(json!("secure")));
    assert_eq!(user, json!("secure"));
}

#[test]
fn locked_settings_list_locks_arbitrary_paths_with_typed_values() {
    let r = rig();
    r.set(|h| {
        h.gp_list = vec![sz("app.hideNotificationBell", "TRUE"), sz("app.theme", "dark"), sz("app.startMinimized", "0")]
    });
    assert_eq!(r.engine.lock_state("app.hideNotificationBell").value, Some(json!(true)));
    assert_eq!(r.engine.lock_state("app.theme").value, Some(json!("dark")));
    assert_eq!(r.engine.lock_state("app.startMinimized").value, Some(json!(false)));
    assert_eq!(r.engine.lock_state("app.theme").policy.as_deref(), Some("LockedSettings"));
}

#[test]
fn named_policy_beats_a_list_entry_for_the_same_path_in_one_source() {
    let r = rig();
    r.set(|h| {
        h.gp = vec![dw("ForceCasualPersona", 1)];
        h.gp_list = vec![sz("app.persona", "secure")];
    });
    assert_eq!(r.engine.lock_state("app.persona").value, Some(json!("casual")));
}

#[test]
fn list_path_matching_is_segment_aware() {
    let r = rig();
    r.set(|h| h.gp_list = vec![sz("app.persona", "casual"), sz("app.fileSearch", "locked")]);
    assert_free(&r.engine.lock_state("app.personaX"));
    assert_free(&r.engine.lock_state("app.fileSearchX.resultLimit"));
    let child = r.engine.lock_state("app.fileSearch.resultLimit");
    assert!(child.locked);
    assert_eq!(child.mode, Some(LockMode::Subtree));
    assert!(write_refusal("app.fileSearch.resultLimit", &child, None, None).is_some());
}

#[test]
fn unusable_list_names_are_ignored() {
    let r = rig();
    r.set(|h| h.gp_list = vec![sz("", "1"), sz("a..b", "1"), sz("has space", "1"), sz("a.b\\c", "1")]);
    assert_free(&r.engine.lock_state("a.b"));
}

#[test]
fn hide_panels_union_with_the_users_own_list_per_item() {
    let r = rig();
    r.set(|h| {
        h.gp = vec![dw("HideFlowsPanel", 1), dw("HideSavedSitesPanel", 1)];
        h.fleet = vec![dw("HideProductivityPanel", 1)];
    });
    let s = r.engine.lock_state(HIDDEN_PANELS_PATH);
    assert_eq!(s.mode, Some(LockMode::RequireItems));
    assert_eq!(s.source, LockSource::GroupPolicy);
    let Some(Value::Array(items)) = &s.value else { panic!("{s:?}") };
    for want in ["flows", "server-apps", "productivity"] {
        assert!(items.contains(&json!(want)), "missing {want}");
    }
    let user = json!(["tweaks", "flows"]);
    let Some(Value::Array(eff)) = effective_value(&s, Some(&user)) else { panic!() };
    assert_eq!(eff[..2], [json!("tweaks"), json!("flows")]);
    assert_eq!(eff.len(), 4, "user items first, no duplicates: {eff:?}");

    r.set(|h| h.gp.clear());
    let after = r.engine.lock_state(HIDDEN_PANELS_PATH);
    assert_eq!(after.source, LockSource::Fleet);
    r.set(|h| h.fleet.clear());
    let free = r.engine.lock_state(HIDDEN_PANELS_PATH);
    assert_eq!(effective_value(&free, Some(&user)), Some(user));
}

#[test]
fn hide_actions_use_the_sidebar_action_keys() {
    let r = rig();
    r.set(|h| h.gp = vec![dw("HideLockdown", 1), dw("HideShred", 1), dw("HideTraceWipes", 1)]);
    let Some(Value::Array(items)) = r.engine.lock_state(HIDDEN_ACTIONS_PATH).value else { panic!() };
    assert_eq!(items, vec![json!("lockdown"), json!("delete"), json!("scrubMeta")]);
}

#[test]
fn fix_all_exclusions_cover_drift_variants() {
    let r = rig();
    r.set(|h| {
        h.gp = vec![
            dw("FixAllExcludeServiceProfile", 1),
            dw("FixAllExcludeClipboardHistory", 1),
            dw("FixAllExcludeClipboardSync", 1),
        ]
    });
    let Some(Value::Array(items)) = r.engine.lock_state(FIX_ALL_EXCLUSIONS_PATH).value else { panic!() };
    let ids: Vec<&str> = items.iter().filter_map(Value::as_str).collect();
    assert_eq!(
        ids,
        ["services-profile", "clipboardHistory", "drift:clipboardHistory", "cloudClipboard", "drift:cloudClipboard"]
    );
}

#[test]
fn require_lists_never_refuse_the_users_own_edits() {
    let r = rig();
    r.set(|h| h.gp = vec![dw("HideFlowsPanel", 1)]);
    let s = r.engine.lock_state(HIDDEN_PANELS_PATH);
    assert!(write_refusal(HIDDEN_PANELS_PATH, &s, None, None).is_none());
}

// ── malformed values: not enforced, and Group Policy's name stays closed to Fleet ──

#[test]
fn malformed_gp_value_enforces_nothing_and_fleet_cannot_take_the_name() {
    let r = rig();
    r.set(|h| {
        h.gp = vec![sz("ForceCasualPersona", "maybe")];
        h.fleet = vec![dw("ForceCasualPersona", 1)];
    });
    assert_free(&r.engine.lock_state("app.persona"));
}

#[test]
fn malformed_values_alone_leave_the_user_in_charge() {
    let r = rig();
    r.set(|h| {
        h.gp = vec![
            sz("ForceCasualPersona", "yes"),
            ("ForceGuidedInterface".into(), RawValue::Unsupported),
            sz("DisableSelfDestruct", ""),
            dw("AdminModeIdleMinutes", 0),
            dw("ForceSecureDNS", 1),
            sz("ManagedBannerText", &"x".repeat(1025)),
        ]
    });
    for path in ["app.persona", "app.density", "ideal.privacy.selfDestruct.enabled", "ideal.network.dns", "ideal.network.dns.provider"] {
        assert_free(&r.engine.lock_state(path));
    }
    assert!(r.engine.effective_policy().values.is_empty());
    assert!(r.engine.banner_text().is_none());
}

#[test]
fn count_policy_enforces_its_range() {
    for (v, ok) in [(0u32, false), (1, true), (10, true), (60, true), (61, false)] {
        let r = rig();
        r.set(|h| h.gp = vec![dw("AdminModeIdleMinutes", v)]);
        let p = r.engine.effective_policy();
        assert_eq!(p.values.contains_key("AdminModeIdleMinutes"), ok, "{v}");
        if ok {
            assert_eq!(p.values["AdminModeIdleMinutes"].value, json!(v));
        }
    }
}

#[test]
fn malformed_list_entries_are_ignored_and_only_valid_ones_lock() {
    let r = rig();
    r.set(|h| {
        h.gp_list = vec![sz("app.theme", ""), ("app.other".into(), RawValue::Unsupported), sz("app.ok", "true")]
    });
    assert_free(&r.engine.lock_state("app.theme"));
    assert_free(&r.engine.lock_state("app.other"));
    assert!(r.engine.lock_state("app.ok").locked);
}

#[test]
fn unknown_value_names_are_ignored() {
    let r = rig();
    r.set(|h| h.gp = vec![dw("SomeFuturePolicy", 1)]);
    assert_free(&r.engine.lock_state("app.persona"));
}

// ── write refusal ───────────────────────────────────────────────────────────

#[test]
fn refusal_names_the_source() {
    let r = rig();
    r.set(|h| {
        h.gp = vec![dw("ForceCasualPersona", 1)];
        h.fleet = vec![dw("ForceGuidedInterface", 1)];
    });
    let gp = r.engine.lock_state("app.persona");
    let m = write_refusal("app.persona", &gp, None, None).unwrap();
    assert!(m.contains("Group Policy") && m.contains("ForceCasualPersona") && m.contains("app.persona"), "{m}");
    let fl = r.engine.lock_state("app.density");
    let m = write_refusal("app.density", &fl, None, None).unwrap();
    assert!(m.contains("Fleet") && !m.contains("Group Policy"), "{m}");
}

#[test]
fn unchanged_value_in_a_whole_document_save_is_not_a_write() {
    let r = rig();
    r.set(|h| h.gp = vec![dw("ForceCasualPersona", 1)]);
    let s = r.engine.lock_state("app.persona");
    let same = json!("secure");
    assert!(write_refusal("app.persona", &s, Some(&same), Some(&same)).is_none());
    assert!(write_refusal("app.persona", &s, Some(&same), Some(&json!("casual"))).is_some());
}

#[test]
fn free_setting_is_never_refused() {
    let r = rig();
    let s = r.engine.lock_state("app.persona");
    assert!(write_refusal("app.persona", &s, None, None).is_none());
}

// ── cache, failure, and robustness ──────────────────────────────────────────

#[test]
fn reads_are_cached_for_the_ttl_then_refreshed() {
    let r = rig();
    r.engine.lock_state("a");
    r.engine.lock_state("b");
    r.engine.lock_state("c");
    assert_eq!(r.hive.0.lock().unwrap().reads, 3, "GP values + GP list + Fleet values, once");

    r.hive.0.lock().unwrap().gp = vec![dw("ForceCasualPersona", 1)];
    r.clock.advance(SUCCESS_TTL_MS - 1);
    assert_free(&r.engine.lock_state("app.persona"));
    r.clock.advance(1);
    assert!(r.engine.lock_state("app.persona").locked);
    assert_eq!(r.hive.0.lock().unwrap().reads, 6);
}

#[test]
fn unreadable_state_is_unconfirmed_not_unlocked_and_is_retried_soon() {
    let r = rig();
    r.hive.0.lock().unwrap().fail = true;
    let s = r.engine.lock_state("app.persona");
    assert!(!s.locked && !s.confirmed);
    assert!(write_refusal("app.persona", &s, None, None).unwrap().contains("Can't confirm"));

    // Failure is not cached for the full TTL.
    r.hive.0.lock().unwrap().fail = false;
    r.clock.advance(FAILURE_RETRY_MS - 1);
    assert!(!r.engine.lock_state("app.persona").confirmed);
    r.clock.advance(1);
    assert_free(&r.engine.lock_state("app.persona"));
}

#[test]
fn fleet_read_failure_also_blocks_confirmation() {
    struct FleetDown(Fake);
    impl PolicyReader for FleetDown {
        fn read_values(&self, root: PolicyRoot, list: bool) -> Result<Values, ReadError> {
            if root == PolicyRoot::Fleet {
                return Err(ReadError("denied".into()));
            }
            self.0.read_values(root, list)
        }
    }
    let engine = PolicyEngine::new(FleetDown(Fake::default()), Tick::default());
    let s = engine.lock_state("app.persona");
    assert!(!s.locked && !s.confirmed);
}

#[test]
fn a_failed_refresh_keeps_known_locks_and_never_calls_other_paths_free() {
    let r = rig();
    r.set(|h| h.gp = vec![dw("ForceCasualPersona", 1)]);
    assert!(r.engine.lock_state("app.persona").locked);

    r.set(|h| h.fail = true);
    let still = r.engine.lock_state("app.persona");
    assert!(still.locked && still.value == Some(json!("casual")), "{still:?}");
    let other = r.engine.lock_state("app.density");
    assert!(!other.locked && !other.confirmed, "{other:?}");

    r.set(|h| h.fail = false);
    assert!(r.engine.lock_state("app.persona").locked);
    assert_free(&r.engine.lock_state("app.density"));
}

#[test]
fn a_panicking_reader_does_not_poison_the_engine_forever() {
    let r = rig();
    r.hive.0.lock().unwrap().panic_next = true;
    let first = catch_unwind(AssertUnwindSafe(|| r.engine.lock_state("app.persona")));
    assert!(first.is_err());
    r.hive.0.lock().unwrap().gp = vec![dw("ForceCasualPersona", 1)];
    assert!(r.engine.lock_state("app.persona").locked);
}

#[test]
fn invalidate_forces_a_reread() {
    let r = rig();
    assert_free(&r.engine.lock_state("app.persona"));
    r.hive.0.lock().unwrap().gp = vec![dw("ForceCasualPersona", 1)];
    r.engine.invalidate();
    assert!(r.engine.lock_state("app.persona").locked);
}

// ── banner view (parse_policy) ──────────────────────────────────────────────

#[test]
fn managed_banner_view_recognises_new_names_in_canonical_case() {
    use super::parse_policy;
    let p = parse_policy(&[
        ("forceguidedinterface".to_string(), json!(1u32)),
        ("HideFlowsPanel".to_string(), json!(0u32)),
    ]);
    assert!(p.managed);
    assert_eq!(p.values["ForceGuidedInterface"], json!(true));
    assert_eq!(p.values["HideFlowsPanel"], json!(false));
}

// ── contract alignment ──────────────────────────────────────────────────────

#[test]
fn catalogue_contains_every_contract_policy_with_the_same_type() {
    for d in POLICY_REGISTRY {
        let mine = POLICIES.iter().find(|p| p.name == d.name).unwrap_or_else(|| panic!("{} missing", d.name));
        assert_eq!(mine.fleet_settable, d.fleet_settable, "{}", d.name);
        match (d.kind, mine.kind) {
            (PolicyKind::Flag, Kind::Flag) => {}
            (PolicyKind::Count { min, max }, Kind::Count { min: a, max: b }) => assert_eq!((min, max), (a, b), "{}", d.name),
            (PolicyKind::Text, Kind::Text { max_len }) => assert_eq!(max_len, 1024, "{}", d.name),
            other => panic!("{}: type mismatch {other:?}", d.name),
        }
    }
}

#[test]
fn every_catalogue_policy_is_in_the_contract_registry_so_fleet_can_deliver_it() {
    for p in POLICIES {
        let d = wincmd_rollout::policy_def(p.name).unwrap_or_else(|| panic!("{} is not in POLICY_REGISTRY", p.name));
        assert_eq!(d.fleet_settable, p.fleet_settable, "{}", p.name);
    }
    assert_eq!(POLICIES.len(), POLICY_REGISTRY.len());
}

fn contract_raw(values: &Values) -> Vec<(String, Value)> {
    values
        .iter()
        .map(|(n, v)| {
            let j = match v {
                RawValue::Dword(d) => json!(*d),
                RawValue::Str(s) => json!(s),
                RawValue::Unsupported => Value::Null,
            };
            (n.clone(), j)
        })
        .collect()
}

#[test]
fn a_wrong_typed_group_policy_value_enforces_nothing_and_fleet_cannot_fill_the_name() {
    let r = rig();
    // HideShred is a DWORD flag; Group Policy wrote a string (or a different letter case).
    r.set(|h| {
        h.gp = vec![sz("HideShred", "junk"), sz("hidelockdown", "yes")];
        h.fleet = vec![dw("HideShred", 1), dw("HideLockdown", 1), dw("HideTraceWipes", 1)];
    });
    let p = r.engine.effective_policy();
    assert!(!p.is_locked("HideShred"));
    assert!(!p.is_locked("HideLockdown"));
    assert_eq!(p.values["HideTraceWipes"].source, PolicySource::Fleet, "names Group Policy left alone still come from Fleet");
    // Only Fleet's HideTraceWipes reaches the hidden-actions list; the two Group Policy names stay out.
    assert_eq!(r.engine.lock_state(HIDDEN_ACTIONS_PATH).value, Some(json!(["scrubMeta"])));
}

#[test]
fn group_policy_names_match_the_registry_in_any_letter_case() {
    let r = rig();
    r.set(|h| {
        h.gp = vec![dw("hideshred", 0)];
        h.fleet = vec![dw("HideShred", 1)];
    });
    let p = r.engine.effective_policy();
    assert_eq!(p.values["HideShred"].value, json!(false));
    assert_eq!(p.values["HideShred"].source, PolicySource::Group);
}

#[test]
fn effective_policy_matches_the_contract_merge_rule() {
    let cases: Vec<(Values, Values)> = vec![
        (vec![dw("HideShred", 0)], vec![dw("HideShred", 1)]),
        (vec![dw("HideShred", 1)], vec![dw("HideLockdown", 1), dw("HideShred", 0)]),
        (vec![], vec![dw("EnableMachineMode", 1), sz("FleetServerUrl", "https://x")]),
        (vec![sz("HideShred", "junk")], vec![dw("HideShred", 1)]),
        (vec![dw("hideshred", 0)], vec![dw("HideShred", 1)]),
        (vec![dw("AdminModeIdleMinutes", 99)], vec![dw("AdminModeIdleMinutes", 15)]),
        (vec![sz("ManagedBannerText", "Call IT"), dw("LockTelemetryOff", 1)], vec![sz("ManagedBannerText", "Fleet")]),
        (vec![sz("UpdateSharePath", "\\\\srv\\share")], vec![sz("UpdateSharePath", "other")]),
    ];
    for (gp, fleet) in cases {
        let r = rig();
        r.set(|h| {
            h.gp = gp.clone();
            h.fleet = fleet.clone();
        });
        let mine = r.engine.effective_policy();
        let theirs = merge_policy(&contract_raw(&gp), &contract_raw(&fleet));
        assert_eq!(mine.values.len(), theirs.values.len(), "gp={gp:?} fleet={fleet:?}");
        for (name, entry) in &theirs.values {
            let got = &mine.values[name];
            assert_eq!(got.value, entry.value, "{name}");
            assert_eq!(got.source, entry.source, "{name}");
        }
        assert_eq!(mine.locked_by_group, theirs.locked_by_group);
        assert_eq!(mine.locked_by_fleet, theirs.locked_by_fleet);
    }
}

#[test]
fn policy_level_lock_counts_a_zero_set_by_group_policy() {
    let r = rig();
    r.set(|h| h.gp = vec![dw("HideShred", 0)]);
    let p = r.engine.effective_policy();
    assert!(p.is_locked("HideShred"));
    assert_eq!(p.values["HideShred"].source, PolicySource::Group);
    // ...but a 0 locks no setting path.
    assert_free(&r.engine.lock_state(HIDDEN_ACTIONS_PATH));
}

#[test]
fn provisioning_inputs_come_from_group_policy_only() {
    let r = rig();
    r.set(|h| h.fleet = vec![dw("EnableMachineMode", 1), sz("UpdateSharePath", "x"), sz("FleetServerUrl", "y")]);
    assert!(r.engine.effective_policy().values.is_empty());
    r.set(|h| h.gp = vec![dw("EnableMachineMode", 1)]);
    assert!(r.engine.effective_policy().is_locked("EnableMachineMode"));
}

#[test]
fn fleet_ignores_the_locked_settings_subkey() {
    let r = rig();
    r.set(|h| h.fleet_list = vec![sz("app.persona", "casual")]);
    assert_free(&r.engine.lock_state("app.persona"));
}

#[test]
fn effective_policy_survives_a_failed_refresh_with_the_last_good_read() {
    let r = rig();
    r.set(|h| h.gp = vec![dw("HideShred", 1)]);
    assert!(r.engine.effective_policy().is_locked("HideShred"));
    r.set(|h| h.fail = true);
    assert!(r.engine.effective_policy().is_locked("HideShred"));
}

// ── whole-document change check (the settings write path) ───────────────────

#[test]
fn settings_change_touching_a_locked_path_is_refused_with_the_source() {
    let r = rig();
    r.set(|h| {
        h.gp = vec![dw("ForceCasualPersona", 1), dw("HideFlowsPanel", 1)];
        h.fleet = vec![dw("UpdatesManagedByIT", 1)];
    });
    let snap = r.engine.snapshot();
    let before = json!({"app": {"persona": "secure", "density": "expert", "disableUpdates": false, "permanentlyHiddenPanels": []}});

    // Unrelated change: fine.
    let ok = json!({"app": {"persona": "secure", "density": "guided", "disableUpdates": false, "permanentlyHiddenPanels": []}});
    assert!(locked_change_refusal(&snap, &before, &ok).is_none());

    // Locked by Group Policy.
    let bad = json!({"app": {"persona": "casual", "density": "expert", "disableUpdates": false, "permanentlyHiddenPanels": []}});
    let m = locked_change_refusal(&snap, &before, &bad).unwrap();
    assert!(m.contains("Group Policy") && m.contains("app.persona"), "{m}");

    // Locked by Fleet.
    let bad = json!({"app": {"persona": "secure", "density": "expert", "disableUpdates": true, "permanentlyHiddenPanels": []}});
    let m = locked_change_refusal(&snap, &before, &bad).unwrap();
    assert!(m.contains("Fleet") && m.contains("app.disableUpdates"), "{m}");

    // Hidden-panel lists stay editable; the overlay keeps the forced item.
    let edit = json!({"app": {"persona": "secure", "density": "expert", "disableUpdates": false, "permanentlyHiddenPanels": ["tweaks"]}});
    assert!(locked_change_refusal(&snap, &before, &edit).is_none());
}

#[test]
fn doubtful_policy_state_refuses_changes_to_any_catalogue_setting() {
    let r = rig();
    r.hive.0.lock().unwrap().fail = true;
    let snap = r.engine.snapshot();
    let before = json!({"app": {"persona": "secure", "theme": "dark"}});
    let theme = json!({"app": {"persona": "secure", "theme": "light"}});
    assert!(locked_change_refusal(&snap, &before, &theme).is_none(), "settings no policy can lock stay editable");
    let persona = json!({"app": {"persona": "casual", "theme": "dark"}});
    let m = locked_change_refusal(&snap, &before, &persona).unwrap();
    assert!(m.contains("Can't confirm"), "{m}");
}

#[test]
fn removing_a_policy_never_rewrites_the_users_document() {
    // The check only reads: a locked path's stored value is whatever the user had.
    let r = rig();
    r.set(|h| h.gp = vec![dw("ForceCasualPersona", 1)]);
    let snap = r.engine.snapshot();
    let doc = json!({"app": {"persona": "secure"}});
    assert!(locked_change_refusal(&snap, &doc, &doc).is_none(), "unchanged echo is not a write");
    r.set(|h| h.gp.clear());
    let snap = r.engine.snapshot();
    let edit = json!({"app": {"persona": "casual"}});
    assert!(locked_change_refusal(&snap, &doc, &edit).is_none());
    assert_eq!(doc["app"]["persona"], "secure");
}

#[test]
fn echoing_the_forced_value_keeps_the_users_stored_value() {
    let r = rig();
    r.set(|h| h.gp = vec![dw("ForceCasualPersona", 1), dw("UpdatesManagedByIT", 1)]);
    let snap = r.engine.snapshot();

    // Stored "secure"; the UI/wizard writes back the effective "casual".
    let before = json!({"app": {"persona": "secure", "autoUpdate": true}});
    let mut after = json!({"app": {"persona": "casual", "autoUpdate": false, "other": 1}});
    assert!(restore_forced_echoes(&snap, &before, &mut after));
    assert_eq!(after, json!({"app": {"persona": "secure", "autoUpdate": true, "other": 1}}));
    assert!(locked_change_refusal(&snap, &before, &after).is_none(), "the corrected write passes");

    // Stored value absent (unset Option): the echo must not create it.
    let before = json!({"app": {}});
    let mut after = json!({"app": {"persona": "casual"}});
    assert!(restore_forced_echoes(&snap, &before, &mut after));
    assert_eq!(after, json!({"app": {}}));

    // Nothing to restore when the stored value already is the forced one.
    let before = json!({"app": {"persona": "casual"}});
    let mut after = before.clone();
    assert!(!restore_forced_echoes(&snap, &before, &mut after));
}

#[test]
fn enforce_wifi_guard_forces_the_switch_on_and_the_trust_flow_still_saves() {
    use super::model::WIFI_GUARD_ENABLED_PATH;
    let r = rig();
    r.set(|h| h.gp = vec![dw("EnforceWifiGuard", 1)]);
    let snap = r.engine.snapshot();

    let state = r.engine.lock_state(WIFI_GUARD_ENABLED_PATH);
    assert!(state.locked);
    assert_eq!(state.value, Some(json!(true)));
    assert_eq!(effective_value(&state, Some(&json!(false))), Some(json!(true)), "stored off, shown and run as on");
    assert_eq!(effective_value(&state, None), Some(json!(true)));
    assert!(!r.engine.lock_state("ideal.network.wifiGuard.baseline").locked, "trust data stays editable");
    assert!(!r.engine.lock_state("ideal.network.wifiGuard.pollIntervalSecs").locked);

    // "Trust current access point and enable" writes enabled:true with the new baseline over a stored off.
    let before = json!({"ideal": {"network": {"wifiGuard": {"enabled": false, "baseline": []}}}});
    let mut after = json!({"ideal": {"network": {"wifiGuard": {"enabled": true, "baseline": [{"ssid": "Office"}]}}}});
    assert!(restore_forced_echoes(&snap, &before, &mut after));
    assert_eq!(after["ideal"]["network"]["wifiGuard"]["baseline"], json!([{"ssid": "Office"}]), "the trust is saved");
    assert_eq!(after["ideal"]["network"]["wifiGuard"]["enabled"], json!(false), "the stored switch is never rewritten");
    assert!(locked_change_refusal(&snap, &before, &after).is_none());

    // Switching it off from a stored on is refused.
    let before = json!({"ideal": {"network": {"wifiGuard": {"enabled": true}}}});
    let mut off = json!({"ideal": {"network": {"wifiGuard": {"enabled": false}}}});
    assert!(!restore_forced_echoes(&snap, &before, &mut off));
    assert!(locked_change_refusal(&snap, &before, &off).unwrap().contains("Group Policy"));
}

#[test]
fn enforce_wifi_guard_set_to_zero_or_absent_forces_nothing() {
    use super::model::WIFI_GUARD_ENABLED_PATH;
    let r = rig();
    assert!(!r.engine.lock_state(WIFI_GUARD_ENABLED_PATH).locked);
    r.set(|h| h.gp = vec![dw("EnforceWifiGuard", 0)]);
    assert!(!r.engine.lock_state(WIFI_GUARD_ENABLED_PATH).locked);
}

#[test]
fn changing_a_stored_forced_value_to_something_else_is_still_refused() {
    let r = rig();
    r.set(|h| h.gp = vec![dw("ForceCasualPersona", 1)]);
    let snap = r.engine.snapshot();
    let before = json!({"app": {"persona": "casual"}});
    let mut after = json!({"app": {"persona": "secure"}});
    assert!(!restore_forced_echoes(&snap, &before, &mut after), "not an echo");
    let m = locked_change_refusal(&snap, &before, &after).unwrap();
    assert!(m.contains("Group Policy") && m.contains("app.persona"), "{m}");
}

#[test]
fn force_secure_dns_makes_every_dns_setting_read_only_and_nothing_else() {
    let r = rig();
    r.set(|h| h.gp = vec![sz("ForceSecureDNS", "https://1.1.1.1/dns-query")]);
    let before = json!({ "ideal": { "network": {
        "dns": { "provider": "adguard", "censorshipProtection": false },
        "hosts": { "enabledBlocklists": [] },
    } } });
    let snapshot = r.engine.snapshot();

    let mut provider = before.clone();
    provider["ideal"]["network"]["dns"]["provider"] = json!("controld");
    let refusal = locked_change_refusal(&snapshot, &before, &provider).expect("a DNS change is refused");
    assert!(refusal.contains("ForceSecureDNS"), "{refusal}");

    let mut censorship = before.clone();
    censorship["ideal"]["network"]["dns"]["censorshipProtection"] = json!(true);
    assert!(locked_change_refusal(&snapshot, &before, &censorship).is_some());

    let mut hosts = before.clone();
    hosts["ideal"]["network"]["hosts"]["enabledBlocklists"] = json!(["ads"]);
    assert!(locked_change_refusal(&snapshot, &before, &hosts).is_none(), "hosts are not DNS");

    // Removing the policy hands the settings back.
    r.set(|h| h.gp = vec![]);
    assert!(locked_change_refusal(&r.engine.snapshot(), &before, &provider).is_none());
}

#[test]
fn force_secure_dns_from_fleet_locks_the_same_settings_and_group_policy_wins() {
    let r = rig();
    r.set(|h| h.fleet = vec![sz("ForceSecureDNS", "https://fleet.example/dns-query")]);
    let state = r.engine.lock_state("ideal.network.dns.provider");
    assert!(state.locked);
    assert_eq!(state.source, LockSource::Fleet);
    r.set(|h| h.gp = vec![sz("ForceSecureDNS", "https://gp.example/dns-query")]);
    let state = r.engine.lock_state("ideal.network.dns");
    assert_eq!(state.source, LockSource::GroupPolicy);
    assert_eq!(state.value, Some(json!("https://gp.example/dns-query")));
}
