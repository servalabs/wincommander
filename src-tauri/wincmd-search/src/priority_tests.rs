// SPDX-License-Identifier: AGPL-3.0-or-later
//! Behaviour of an ordinary crawl when the index cannot take every file.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, SystemTime};

use crate::budget::IndexBudget;
use crate::reconcile::ReconcileMode;
use crate::types::{BudgetState, IndexConfig};
use crate::SearchEngine;

fn engine(roots: &[&Path], index: &Path) -> SearchEngine {
    SearchEngine::open(IndexConfig {
        roots: roots.iter().map(|r| r.to_path_buf()).collect(),
        exclusions: vec![],
        skip_paths: vec![],
        max_file_bytes: 50 * 1024 * 1024,
        index_dir: index.to_path_buf(),
    })
    .unwrap()
}

fn crawl(engine: &SearchEngine) -> crate::reconcile::ReconcileReport {
    engine.reconcile_with(&AtomicBool::new(false), usize::MAX, ReconcileMode::ORDINARY).unwrap()
}

fn write_aged(dir: &Path, name: &str, text: &str, age_days: u64) -> PathBuf {
    let path = dir.join(name);
    std::fs::write(&path, text).unwrap();
    let modified = SystemTime::now() - Duration::from_secs(age_days * 86_400);
    std::fs::File::options().write(true).open(&path).unwrap().set_modified(modified).unwrap();
    path
}

fn indexed_names(engine: &SearchEngine) -> Vec<String> {
    let mut names: Vec<String> = engine
        .ci
        .index_reader()
        .unwrap()
        .searcher()
        .segment_readers()
        .iter()
        .flat_map(|segment| {
            let searcher = engine.ci.index_reader().unwrap().searcher();
            let ord = searcher.segment_readers().iter().position(|s| s.segment_id() == segment.segment_id()).unwrap();
            segment
                .doc_ids_alive()
                .map(move |doc| {
                    let stored: tantivy::TantivyDocument = searcher.doc(tantivy::DocAddress::new(ord as u32, doc)).unwrap();
                    stored
                })
                .collect::<Vec<_>>()
        })
        .map(|doc| {
            use tantivy::schema::Value;
            Path::new(doc.get_first(engine.ci.f_path).and_then(|v| v.as_str()).unwrap()).file_name().unwrap().to_string_lossy().into_owned()
        })
        .collect();
    names.sort();
    names
}

#[test]
fn when_only_some_files_fit_the_recent_small_documents_are_indexed_first() {
    let data = tempfile::tempdir().unwrap();
    let index = tempfile::tempdir().unwrap();
    for n in 0..5 {
        write_aged(data.path(), &format!("fresh{n}.txt"), "recent note", 0);
        write_aged(data.path(), &format!("ancient{n}.txt"), "old note", 2000);
    }
    let engine = engine(&[data.path()], index.path());
    engine.set_budget(IndexBudget { max_docs_total: 5, ..IndexBudget::fixed(1 << 30) });
    let report = crawl(&engine);
    assert_eq!(indexed_names(&engine), ["fresh0.txt", "fresh1.txt", "fresh2.txt", "fresh3.txt", "fresh4.txt"]);
    assert_eq!(report.eligible, 10);
    let status = engine.status();
    assert_eq!(status.skipped_for_budget, 5, "the files left out are counted");
    assert_eq!(status.eligible_files, 0, "status is only filled by the background pass");
}

#[test]
fn each_root_has_its_own_document_ceiling_and_earlier_roots_come_first() {
    let first = tempfile::tempdir().unwrap();
    let second = tempfile::tempdir().unwrap();
    let index = tempfile::tempdir().unwrap();
    for n in 0..5 {
        write_aged(first.path(), &format!("a{n}.txt"), "alpha", 500);
        write_aged(second.path(), &format!("b{n}.txt"), "beta", 0);
    }
    let engine = engine(&[first.path(), second.path()], index.path());
    engine.set_budget(IndexBudget { max_docs_per_root: 3, ..IndexBudget::fixed(1 << 30) });
    crawl(&engine);
    // Three per root, even though the second root's files are far newer.
    assert_eq!(indexed_names(&engine).len(), 6);
    let names = indexed_names(&engine);
    assert_eq!(names.iter().filter(|n| n.starts_with('a')).count(), 3);
    assert_eq!(names.iter().filter(|n| n.starts_with('b')).count(), 3);
    assert_eq!(engine.status().skipped_for_budget, 4);
}

#[test]
fn a_full_budget_reports_full_and_raising_the_cap_resumes_indexing() {
    let data = tempfile::tempdir().unwrap();
    let index = tempfile::tempdir().unwrap();
    for n in 0..40 {
        std::fs::write(data.path().join(format!("f{n}.txt")), noise(n, 3_000)).unwrap();
    }
    let engine = engine(&[data.path()], index.path());
    let budget = IndexBudget::fixed(450_000);
    engine.set_budget(budget.clone());
    let report = crawl(&engine);
    let stopped_at = engine.indexed_document_count().unwrap();
    assert!(stopped_at > 0 && stopped_at < 40, "indexed {stopped_at}");
    assert_eq!(engine.status().budget_state, BudgetState::Full);
    assert_eq!(report.eligible, 40);
    assert!(engine.status().skipped_for_budget >= 40 - stopped_at);

    budget.max_total_bytes.store(1 << 30, Ordering::Relaxed);
    crawl(&engine);
    assert_eq!(engine.indexed_document_count().unwrap(), 40);
    assert_eq!(engine.status().budget_state, BudgetState::Ok);
    assert_eq!(engine.status().skipped_for_budget, 0, "the count starts afresh each crawl");
}

#[test]
fn binary_files_are_never_queued_or_counted() {
    let data = tempfile::tempdir().unwrap();
    let index = tempfile::tempdir().unwrap();
    std::fs::write(data.path().join("tool.exe"), vec![0u8; 4096]).unwrap();
    std::fs::write(data.path().join("clip.mp4"), vec![1u8; 4096]).unwrap();
    std::fs::write(data.path().join("note.txt"), "plain text").unwrap();
    let engine = engine(&[data.path()], index.path());
    engine.set_budget(IndexBudget::fixed(1 << 30));
    let report = crawl(&engine);
    assert_eq!(report.eligible, 1);
    assert_eq!(engine.extractions.load(Ordering::Relaxed), 1);
}

#[test]
fn an_unextractable_sniffed_file_does_not_count_as_a_missed_file() {
    let data = tempfile::tempdir().unwrap();
    let index = tempfile::tempdir().unwrap();
    std::fs::write(data.path().join("blob.wcsunknown1"), vec![0u8; 4096]).unwrap();
    std::fs::write(data.path().join("note.txt"), "plain text").unwrap();
    let engine = engine(&[data.path()], index.path());
    engine.set_budget(IndexBudget::fixed(1 << 30));
    let report = crawl(&engine);
    assert_eq!(report.eligible, 1, "the binary blob was sniffed and dropped");
}

/// Distinct pseudo-random words, so the index cannot compress a document to nothing.
fn noise(seed: u64, count: usize) -> String {
    let mut state = seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
    (0..count)
        .map(|_| {
            state = state.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
            format!("w{:06} ", (state >> 33) % 1_000_000)
        })
        .collect()
}

#[test]
fn low_free_disk_space_pauses_new_files_and_is_reported_until_space_returns() {
    use std::sync::atomic::AtomicU64;
    use std::sync::Arc;
    let data = tempfile::tempdir().unwrap();
    let index = tempfile::tempdir().unwrap();
    for n in 0..10 {
        std::fs::write(data.path().join(format!("f{n}.txt")), noise(n, 300)).unwrap();
    }
    let engine = engine(&[data.path()], index.path());
    // Plenty of budget, but the volume has no room beyond its free-space reserve.
    let room = Arc::new(AtomicU64::new(0));
    let reader = Arc::clone(&room);
    engine.set_budget(IndexBudget {
        disk_room_bytes: Some(Arc::new(move || reader.load(Ordering::Relaxed))),
        ..IndexBudget::fixed(10 << 30)
    });
    crawl(&engine);
    assert_eq!(engine.indexed_document_count().unwrap(), 0, "nothing is added without free space");
    let status = engine.status();
    assert_eq!(status.budget_state, BudgetState::LowDisk);
    assert_eq!(status.disk_headroom_bytes, Some(0));
    assert!(status.skipped_for_budget >= 10);

    room.store(1 << 30, Ordering::Relaxed);
    crawl(&engine);
    assert_eq!(engine.indexed_document_count().unwrap(), 10);
    assert_eq!(engine.status().budget_state, BudgetState::Ok);
}

#[test]
fn steady_state_total_stays_at_or_under_the_cap_through_churn() {
    let data = tempfile::tempdir().unwrap();
    let index = tempfile::tempdir().unwrap();
    let cap = 3_000_000u64;
    let engine = engine(&[data.path()], index.path());
    engine.set_budget(IndexBudget::fixed(cap));
    let mut reached_limit = false;
    for round in 0..6u64 {
        for n in 0..60u64 {
            std::fs::write(data.path().join(format!("r{}_{n}.txt", round % 2)), noise(round * 1000 + n, 2_500)).unwrap();
            // Same names over and over: every round replaces earlier documents.
            std::fs::write(data.path().join(format!("f{n}_{round}.txt")), noise(round * 77 + n, 2_500)).unwrap();
        }
        for n in 0..60u64 {
            let _ = std::fs::remove_file(data.path().join(format!("f{n}_{}.txt", round.saturating_sub(1))));
        }
        crawl(&engine);
        let size = engine.ci.size_on_disk();
        assert!(size <= cap, "round {round}: {size} bytes on disk, cap {cap}");
        reached_limit |= engine.status().budget_state >= BudgetState::Near;
    }
    assert!(reached_limit, "the corpus must be large enough to reach the limit");
    assert!(engine.indexed_document_count().unwrap() > 0);
}
