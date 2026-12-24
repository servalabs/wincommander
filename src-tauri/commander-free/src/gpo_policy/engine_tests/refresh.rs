// SPDX-License-Identifier: AGPL-3.0-or-later
// src-tauri/commander-free/src/gpo_policy/engine_tests/refresh.rs
//
// Engine tests: read caching, failed refreshes, panicking readers and invalidation.
// Moved out of engine_tests.rs unchanged; the shared fakes and helpers stay in the parent.

use super::*;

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
