// SPDX-License-Identifier: AGPL-3.0-or-later
// Pure tests for the policy engine. The registry is an in-memory fake and the
// clock is a counter: nothing here reads or writes the real registry.

use super::engine::{Clock, PolicyEngine, FAILURE_RETRY_MS, SUCCESS_TTL_MS};
use super::model::{FIX_ALL_EXCLUSIONS_PATH, HIDDEN_ACTIONS_PATH, HIDDEN_PANELS_PATH};
use super::reader::{PolicyReader, PolicyRoot, RawValue, ReadError};
use super::resolve::{effective_value, write_refusal, LockMode, LockSource, LockState};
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
    assert_eq!(r.engine.lock_state("ideal.network.dns.forcedResolverUrl").value, Some(json!("https://1.1.1.1/dns-query")));
    assert_eq!(r.engine.banner_text().as_deref(), Some("Call IT"));
}

#[test]
fn zero_or_absent_flag_does_not_lock() {
    let r = rig();
    r.set(|h| h.gp = vec![dw("ForceCasualPersona", 0)]);
    assert_free(&r.engine.lock_state("app.persona"));
}

#[test]
fn flag_accepts_nonzero_dword_and_string_spellings_and_any_name_case() {
    let r = rig();
    r.set(|h| h.gp = vec![dw("forcecasualpersona", 7), sz("HideFlowsPanel", "TRUE")]);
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
    r.set(|h| h.gp = vec![dw("HideLockdownAction", 1), dw("HideShredderAction", 1), dw("HideTraceWipeActions", 1)]);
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

// ── malformed values ────────────────────────────────────────────────────────

#[test]
fn malformed_gp_flag_is_unconfirmed_and_does_not_fall_through_to_fleet() {
    let r = rig();
    r.set(|h| {
        h.gp = vec![sz("ForceCasualPersona", "maybe")];
        h.fleet = vec![dw("ForceCasualPersona", 1)];
    });
    let s = r.engine.lock_state("app.persona");
    assert!(!s.locked && !s.confirmed);
    assert_eq!(s.source, LockSource::GroupPolicy);
    let msg = write_refusal("app.persona", &s, None, None).unwrap();
    assert!(msg.contains("Can't confirm"), "{msg}");
    // Unrelated settings are unaffected.
    assert_free(&r.engine.lock_state("app.density"));
}

#[test]
fn wrongly_typed_values_are_malformed() {
    let r = rig();
    r.set(|h| {
        h.gp = vec![
            ("ForceCasualPersona".into(), RawValue::Unsupported),
            dw("ForceSecureDNS", 1),
            sz("DisableSelfDestruct", ""),
        ]
    });
    assert!(!r.engine.lock_state("app.persona").confirmed);
    assert!(!r.engine.lock_state("ideal.network.dns.forcedResolverUrl").confirmed);
    // An empty string is "not configured", not malformed.
    assert_free(&r.engine.lock_state("ideal.privacy.selfDestruct.enabled"));
}

#[test]
fn secure_dns_accepts_only_https_urls() {
    for bad in ["http://1.1.1.1/dns-query", "1.1.1.1", "https://", "https://a b/x", "ftp://x/y"] {
        let r = rig();
        r.set(|h| h.gp = vec![sz("ForceSecureDNS", bad)]);
        let s = r.engine.lock_state("ideal.network.dns.forcedResolverUrl");
        assert!(!s.locked && !s.confirmed, "{bad}: {s:?}");
    }
    let r = rig();
    r.set(|h| h.gp = vec![sz("ForceSecureDNS", &format!("https://{}", "a".repeat(600)))]);
    assert!(!r.engine.lock_state("ideal.network.dns.forcedResolverUrl").confirmed);
}

#[test]
fn malformed_list_data_makes_only_that_path_unconfirmed() {
    let r = rig();
    r.set(|h| {
        h.gp_list = vec![sz("app.theme", ""), ("app.other".into(), RawValue::Unsupported), sz("app.ok", "true")]
    });
    assert!(!r.engine.lock_state("app.theme").confirmed);
    assert!(!r.engine.lock_state("app.other").confirmed);
    assert!(r.engine.lock_state("app.ok").locked);
    assert_free(&r.engine.lock_state("app.third"));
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
    assert_eq!(r.hive.0.lock().unwrap().reads, 4, "two roots x two keys, once");

    r.hive.0.lock().unwrap().gp = vec![dw("ForceCasualPersona", 1)];
    r.clock.advance(SUCCESS_TTL_MS - 1);
    assert_free(&r.engine.lock_state("app.persona"));
    r.clock.advance(1);
    assert!(r.engine.lock_state("app.persona").locked);
    assert_eq!(r.hive.0.lock().unwrap().reads, 8);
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
