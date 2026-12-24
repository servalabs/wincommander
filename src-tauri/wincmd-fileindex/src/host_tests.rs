// SPDX-License-Identifier: AGPL-3.0-or-later
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};

use super::*;
use crate::gate::AllowAll;
use crate::live::apply::tests::DISK;
use crate::ntfs::journal::REASON_FILE_CREATE;
use crate::testing::{found, record, FakeDisk, Row, NOW};

pub(super) const SECOND: u64 = 1_000;
/// Waits long enough for a refresh that a loaded test machine cannot make a search skip it.
pub(super) const PATIENT: Timing = Timing {
    wait_cap: Duration::from_secs(10),
    refresh_after_ms: 2_000,
    idle_ms: 30 * 60 * 1000,
    retry_failed_ms: 60_000,
};
pub(super) const DOCS: &str = r"C:\Users\Meera\Documents";

pub(super) struct Rig {
    pub(super) disk: Arc<FakeDisk>,
    pub(super) allowed: Arc<Mutex<Vec<EligibleVolume>>>,
    asked: Arc<AtomicUsize>,
    clock: Arc<AtomicU64>,
    host: FileIndexHost,
}

pub(super) fn volume(drive: char, identity: &str) -> EligibleVolume {
    EligibleVolume {
        drive,
        identity: identity.into(),
    }
}

pub(super) fn rig(rows: &[Row]) -> Rig {
    let disk = Arc::new(FakeDisk::with_drive('C', rows));
    let allowed = Arc::new(Mutex::new(vec![volume('C', "disk-1")]));
    let asked = Arc::new(AtomicUsize::new(0));
    let clock = Arc::new(AtomicU64::new(10 * SECOND));
    let (list, counter, now) = (allowed.clone(), asked.clone(), clock.clone());
    let host = FileIndexHost::with_parts(
        Box::new(move || {
            counter.fetch_add(1, Ordering::Relaxed);
            list.lock().unwrap().clone()
        }),
        disk.clone(),
        Arc::new(move || now.load(Ordering::Relaxed)),
        PATIENT,
    );
    Rig {
        disk,
        allowed,
        asked,
        clock,
        host,
    }
}

pub(super) fn query(text: &str) -> HostQuery {
    HostQuery {
        text: text.into(),
        limit: 50,
        now_unix: NOW as u64,
        ..HostQuery::default()
    }
}

impl Rig {
    /// Asks until the answer is no longer "building".
    pub(super) fn ask(&self, request: &HostQuery) -> HostAnswer {
        for _ in 0..500 {
            let answer = self.host.search(request, &mut AllowAll);
            if answer != HostAnswer::Building {
                return answer;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        panic!("still building");
    }

    pub(super) fn paths(&self, request: &HostQuery) -> Vec<String> {
        match self.ask(request) {
            HostAnswer::Ready { hits, .. } => hits.into_iter().map(|hit| hit.path).collect(),
            other => panic!("expected an answer, got {other:?}"),
        }
    }

    pub(super) fn advance(&self, milliseconds: u64) {
        self.clock.fetch_add(milliseconds, Ordering::Relaxed);
    }
}

#[test]
fn first_use_answers_building_and_later_use_answers_from_the_table() {
    let rig = rig(DISK);
    assert_eq!(rig.host.search(&query("acme"), &mut AllowAll), HostAnswer::Building);
    assert_eq!(
        rig.paths(&query("acme")),
        vec![format!(r"{DOCS}\Invoices\acme.pdf")]
    );
    let HostAnswer::Ready { volumes, .. } = rig.ask(&query("acme")) else {
        panic!("not ready");
    };
    assert_eq!(volumes, vec!["C:".to_owned()]);
}

#[test]
fn no_allowed_volume_is_unavailable_and_a_failed_scan_too() {
    let rig = rig(DISK);
    rig.allowed.lock().unwrap().clear();
    assert_eq!(rig.host.search(&query("acme"), &mut AllowAll), HostAnswer::Unavailable);
    rig.disk.fail_scans('C');
    *rig.allowed.lock().unwrap() = vec![volume('C', "disk-1")];
    assert_eq!(rig.ask(&query("acme")), HostAnswer::Unavailable);
}

#[test]
fn a_changed_drive_identity_drops_the_volume_before_any_answer_includes_its_rows() {
    let rig = rig(DISK);
    assert!(!rig.paths(&query("acme")).is_empty());
    // The letter now belongs to another disk.
    rig.disk.set_rows(
        'C',
        &[
            (100, 5, "Private", true, 0),
            (101, 100, "vault.txt", false, 1),
        ],
    );
    *rig.allowed.lock().unwrap() = vec![volume('C', "disk-2")];
    let after = rig.host.search(&query("acme"), &mut AllowAll);
    assert_eq!(after, HostAnswer::Building);
    assert!(rig.paths(&query("acme")).is_empty());
    assert_eq!(rig.paths(&query("vault")), vec![r"C:\Private\vault.txt"]);
}

#[test]
fn a_drive_that_leaves_the_list_is_dropped_at_once() {
    let rig = rig(DISK);
    assert!(!rig.paths(&query("acme")).is_empty());
    rig.allowed.lock().unwrap().clear();
    assert_eq!(rig.host.search(&query("acme"), &mut AllowAll), HostAnswer::Unavailable);
    assert!(rig.host.loaded_drives().is_empty());
}

#[test]
fn tables_are_freed_after_thirty_idle_minutes_and_rebuilt_on_the_next_search() {
    let rig = rig(DISK);
    rig.paths(&query("acme"));
    assert_eq!(rig.host.loaded_drives(), vec!['C']);
    rig.advance(29 * 60 * SECOND);
    rig.host.inner.evict_idle();
    assert_eq!(rig.host.loaded_drives(), vec!['C']);
    rig.advance(61 * SECOND);
    rig.host.inner.evict_idle();
    assert!(rig.host.loaded_drives().is_empty());
    assert_eq!(rig.host.search(&query("acme"), &mut AllowAll), HostAnswer::Building);
    rig.paths(&query("acme"));
    assert_eq!(rig.disk.scans('C'), 2);
}

#[test]
fn a_search_after_a_long_idle_gap_rebuilds_even_if_nothing_evicted_the_tables() {
    let rig = rig(DISK);
    rig.paths(&query("acme"));
    rig.advance(31 * 60 * SECOND);
    assert_eq!(rig.host.search(&query("acme"), &mut AllowAll), HostAnswer::Building);
}

#[test]
fn changes_appear_once_the_table_is_two_seconds_old_and_not_before() {
    let rig = rig(DISK);
    rig.paths(&query("acme"));
    rig.disk
        .exists(&format!(r"{DOCS}\arrived.txt"), found(5, 1_700_000_000));
    rig.disk.push(
        'C',
        record(800, 102, REASON_FILE_CREATE, false, "arrived.txt"),
    );
    rig.advance(SECOND);
    assert!(rig.paths(&query("arrived")).is_empty());
    rig.advance(2 * SECOND);
    assert_eq!(
        rig.paths(&query("arrived")),
        vec![format!(r"{DOCS}\arrived.txt")]
    );
}

#[test]
fn the_eligibility_list_is_consulted_on_every_search_and_before_a_refresh() {
    let rig = rig(DISK);
    rig.paths(&query("acme"));
    let before = rig.asked.load(Ordering::Relaxed);
    rig.host.search(&query("acme"), &mut AllowAll);
    assert_eq!(rig.asked.load(Ordering::Relaxed), before + 1);
    rig.advance(3 * SECOND);
    rig.host.search(&query("acme"), &mut AllowAll);
    for _ in 0..200 {
        if rig.asked.load(Ordering::Relaxed) >= before + 3 {
            return;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    panic!("the refresh did not ask whether the volume is still allowed");
}

#[test]
fn a_volume_found_ineligible_during_a_refresh_is_left_out_of_that_answer() {
    let disk = Arc::new(FakeDisk::with_drive('C', DISK));
    let clock = Arc::new(AtomicU64::new(10 * SECOND));
    let calls = Arc::new(AtomicUsize::new(0));
    let (counter, now) = (calls.clone(), clock.clone());
    let host = FileIndexHost::with_parts(
        // Allowed for the search itself, refused when the refresh asks.
        Box::new(move || {
            if counter.fetch_add(1, Ordering::Relaxed) == 2 {
                Vec::new()
            } else {
                vec![volume('C', "disk-1")]
            }
        }),
        disk,
        Arc::new(move || now.load(Ordering::Relaxed)),
        PATIENT,
    );
    for _ in 0..500 {
        if matches!(host.search(&query("acme"), &mut AllowAll), HostAnswer::Ready { .. }) {
            break;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    clock.fetch_add(3 * SECOND, Ordering::Relaxed);
    calls.store(1, Ordering::Relaxed);
    // The volume is dropped and starts over; it must not answer from the old table.
    assert_eq!(host.search(&query("acme"), &mut AllowAll), HostAnswer::Building);
}

#[test]
fn a_slow_refresh_delays_a_search_by_at_most_the_wait_cap() {
    let rig = rig(DISK);
    let impatient = Timing {
        wait_cap: Duration::from_millis(50),
        ..PATIENT
    };
    let host = FileIndexHost::with_parts(
        Box::new(|| vec![volume('C', "disk-1")]),
        rig.disk.clone(),
        rig.host.inner.clock.clone(),
        impatient,
    );
    for _ in 0..500 {
        if matches!(host.search(&query("acme"), &mut AllowAll), HostAnswer::Ready { .. }) {
            break;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    rig.disk.slow_journal(Duration::from_millis(600));
    rig.advance(3 * SECOND);
    let started = Instant::now();
    let answer = host.search(&query("acme"), &mut AllowAll);
    assert!(
        started.elapsed() < Duration::from_millis(400),
        "{:?}",
        started.elapsed()
    );
    assert!(matches!(answer, HostAnswer::Ready { hits, .. } if hits.len() == 1));
}

#[path = "host_query_tests.rs"]
mod query_tests;

#[path = "host_gate_counting.rs"]
mod gate_counting;

#[path = "host_gate_tests.rs"]
mod gate_tests;
