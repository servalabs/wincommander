// SPDX-License-Identifier: AGPL-3.0-or-later
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;

use crate::budget::IndexBudget;
use crate::index::ContentIndex;
use crate::types::{BudgetState, ContentQuery, DocProps, FileMeta, IndexConfig};
use crate::SearchEngine;

fn meta(id: u64, name: &str, ext: &str) -> FileMeta {
    FileMeta { doc_id: id, path: format!("C:/budget/{name}").into(), name: name.into(), ext: ext.into(), mtime: 0, size: 1 }
}

fn words(seed: u64, count: usize) -> String {
    let mut state = seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
    let mut text = String::new();
    for _ in 0..count {
        state = state.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
        text.push_str(&format!("w{:06} ", (state >> 33) % 1_000_000));
    }
    text
}

fn query(terms: &str) -> ContentQuery {
    ContentQuery { terms: terms.into(), roots: vec![], limit: 20, offset: 0, keyword_only: true }
}

fn hits(ci: &ContentIndex, terms: &str) -> usize {
    ci.search_keyword(&query(terms)).unwrap().len()
}

/// Fill a small budget until it reports `Full`, committing after each document.
fn fill_until_full(ci: &ContentIndex, writer: &mut tantivy::IndexWriter) -> u64 {
    let mut id = 0;
    while ci.budget_state() != BudgetState::Full {
        id += 1;
        assert!(id < 2000, "budget never filled");
        let name = format!("fill{id}.txt");
        ci.upsert(writer, &meta(id, &name, "txt"), &name, &words(id, 3000), &DocProps::default()).unwrap();
        ci.commit(writer).unwrap();
    }
    id
}

#[test]
fn full_budget_refuses_new_documents_but_still_applies_updates_and_deletes() {
    let dir = tempfile::tempdir().unwrap();
    let ci = ContentIndex::open_or_create(dir.path()).unwrap();
    ci.set_budget(IndexBudget::fixed(3_000_000));
    let mut writer = ci.writer().unwrap();
    let filled = fill_until_full(&ci, &mut writer);
    let before = ci.doc_count();
    assert_eq!(before, filled);

    // A new file is refused (and counted), whatever its content.
    ci.upsert(&mut writer, &meta(10_000, "late.txt", "txt"), "late", "lateunseentoken", &DocProps::default()).unwrap();
    ci.commit(&mut writer).unwrap();
    assert_eq!(ci.doc_count(), before);
    assert_eq!(hits(&ci, "lateunseentoken"), 0);
    assert!(ci.budget_summary().1 >= 1, "refusals are reported");

    // An already-indexed file can still change.
    let name = "fill1.txt";
    ci.upsert(&mut writer, &meta(1, name, "txt"), name, "updatedcontenttoken", &DocProps::default()).unwrap();
    ci.commit(&mut writer).unwrap();
    assert_eq!(hits(&ci, "updatedcontenttoken"), 1);
    assert_eq!(ci.doc_count(), before);

    // Removals are never blocked, and free the document.
    ci.delete(&mut writer, 2);
    ci.commit(&mut writer).unwrap();
    assert_eq!(ci.doc_count(), before - 1);
}

#[test]
fn deleting_documents_lets_a_full_budget_accept_files_again() {
    let dir = tempfile::tempdir().unwrap();
    let ci = ContentIndex::open_or_create(dir.path()).unwrap();
    ci.set_budget(IndexBudget::fixed(3_000_000));
    let mut writer = ci.writer().unwrap();
    let filled = fill_until_full(&ci, &mut writer);
    for id in 1..=filled {
        ci.delete(&mut writer, id);
    }
    ci.commit(&mut writer).unwrap();
    // Compaction runs on the next commit once the deleted segments can be rewritten.
    for _ in 0..3 {
        ci.commit(&mut writer).unwrap();
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    ci.maintain_for_budget();
    assert_ne!(ci.budget_state(), BudgetState::Full, "size {} after deleting everything", ci.size_on_disk());
    ci.upsert(&mut writer, &meta(99_999, "again.txt", "txt"), "again", "againtoken", &DocProps::default()).unwrap();
    ci.commit(&mut writer).unwrap();
    assert_eq!(hits(&ci, "againtoken"), 1);
}

#[test]
fn another_index_using_the_budget_counts_against_this_one() {
    let dir = tempfile::tempdir().unwrap();
    let ci = ContentIndex::open_or_create(dir.path()).unwrap();
    let other = Arc::new(AtomicU64::new(0));
    let reader = Arc::clone(&other);
    ci.set_budget(IndexBudget {
        max_total_bytes: Arc::new(AtomicU64::new(1_000_000)),
        other_used_bytes: Some(Arc::new(move || reader.load(Ordering::Relaxed))),
        disk_room_bytes: None,
        max_docs_total: 0,
        max_docs_per_root: 0,
    });
    assert_eq!(ci.budget_state(), BudgetState::Ok);
    other.store(900_000, Ordering::Relaxed);
    assert_eq!(ci.budget_state(), BudgetState::Full);
    // The other index is the larger one, so this small index is not the one to rebuild...
    assert!(!ci.exceeds_budget());
    other.store(0, Ordering::Relaxed);
    assert_eq!(ci.budget_state(), BudgetState::Ok);
}

#[test]
fn an_index_that_alone_exceeds_the_budget_asks_for_a_rebuild_once_cleaned_up() {
    let dir = tempfile::tempdir().unwrap();
    {
        let ci = ContentIndex::open_or_create(dir.path()).unwrap();
        let mut writer = ci.writer().unwrap();
        for id in 1..=40 {
            let name = format!("old{id}.txt");
            ci.upsert(&mut writer, &meta(id, &name, "txt"), &name, &words(id, 3000), &DocProps::default()).unwrap();
        }
        ci.commit(&mut writer).unwrap();
        ci.finish_writer(writer).unwrap();
    }
    let ci = ContentIndex::open_or_create(dir.path()).unwrap();
    let live = ci.size_on_disk();
    ci.set_budget(IndexBudget::fixed(live / 2));
    ci.maintain_for_budget();
    assert!(ci.exceeds_budget(), "{live} bytes of live index under a {} byte budget", live / 2);
    // A budget that fits does not ask for a rebuild: stopping adds is enough.
    ci.set_budget(IndexBudget::fixed(live * 2));
    ci.maintain_for_budget();
    assert!(!ci.exceeds_budget());
}

#[test]
fn orphan_segments_from_an_older_build_are_swept_before_the_rebuild_decision() {
    let dir = tempfile::tempdir().unwrap();
    let ci = ContentIndex::open_or_create(dir.path()).unwrap();
    let mut writer = ci.writer().unwrap();
    let name = "a.txt";
    ci.upsert(&mut writer, &meta(1, name, "txt"), name, "hello", &DocProps::default()).unwrap();
    ci.commit(&mut writer).unwrap();
    ci.finish_writer(writer).unwrap();
    drop(ci);
    // 5 MB of unreferenced "dead segment" data, as older builds left behind.
    std::fs::write(dir.path().join("0123456789abcdef0123456789abcdef.store"), vec![7u8; 5_000_000]).unwrap();
    let ci = ContentIndex::open_or_create(dir.path()).unwrap();
    ci.set_budget(IndexBudget::fixed(2_000_000));
    ci.maintain_for_budget();
    assert!(!ci.exceeds_budget(), "orphans must not force a rebuild; size {}", ci.size_on_disk());
}

#[test]
fn refused_files_are_not_extracted_when_the_budget_is_full() {
    let data = tempfile::tempdir().unwrap();
    let index = tempfile::tempdir().unwrap();
    for n in 0..5 {
        std::fs::write(data.path().join(format!("f{n}.txt")), words(n, 200)).unwrap();
    }
    let engine = SearchEngine::open(IndexConfig {
        roots: vec![data.path().to_path_buf()],
        exclusions: vec![],
        skip_paths: vec![],
        max_file_bytes: 1_000_000,
        index_dir: index.path().to_path_buf(),
    })
    .unwrap();
    engine.set_budget(IndexBudget::fixed(1)); // always full
    engine
        .reconcile_with(&std::sync::atomic::AtomicBool::new(false), usize::MAX, crate::reconcile::ReconcileMode::ORDINARY)
        .unwrap();
    assert_eq!(engine.extractions.load(Ordering::Relaxed), 0, "nothing is read for files that cannot be stored");
    let status = engine.status();
    assert_eq!(status.budget_state, BudgetState::Full);
    assert_eq!(status.skipped_for_budget, 5);
    assert_eq!(status.max_index_bytes, 1);
    assert_eq!(engine.indexed_document_count().unwrap(), 0);
}

#[test]
fn a_file_that_grows_past_its_size_limit_loses_its_stale_index_entry() {
    let data = tempfile::tempdir().unwrap();
    let index = tempfile::tempdir().unwrap();
    let log = data.path().join("app.log");
    std::fs::write(&log, "staleloglinetoken").unwrap();
    let engine = SearchEngine::open(IndexConfig {
        roots: vec![data.path().to_path_buf()],
        exclusions: vec![],
        skip_paths: vec![],
        max_file_bytes: 50 * 1024 * 1024,
        index_dir: index.path().to_path_buf(),
    })
    .unwrap();
    let ordinary = crate::reconcile::ReconcileMode::ORDINARY;
    let never = std::sync::atomic::AtomicBool::new(false);
    engine.reconcile_with(&never, usize::MAX, ordinary).unwrap();
    assert_eq!(engine.search(&query("staleloglinetoken")).unwrap().len(), 1);
    std::fs::write(&log, vec![b'x'; 1024 * 1024 + 10]).unwrap();
    engine.reconcile_with(&never, usize::MAX, ordinary).unwrap();
    assert!(engine.search(&query("staleloglinetoken")).unwrap().is_empty());
}

#[test]
fn only_a_short_preview_is_stored_but_the_whole_body_is_searchable() {
    let data = tempfile::tempdir().unwrap();
    let index = tempfile::tempdir().unwrap();
    let file = data.path().join("big.txt");
    let mut text = words(1, 40_000); // ~280 KB
    text.push_str(" tailonlytoken");
    std::fs::write(&file, &text).unwrap();
    let engine = SearchEngine::open(IndexConfig {
        roots: vec![data.path().to_path_buf()],
        exclusions: vec![],
        skip_paths: vec![],
        max_file_bytes: 50 * 1024 * 1024,
        index_dir: index.path().to_path_buf(),
    })
    .unwrap();
    engine.reconcile_with(&std::sync::atomic::AtomicBool::new(false), usize::MAX, crate::reconcile::ReconcileMode::ORDINARY).unwrap();
    // Found through the indexed body, though it lies far beyond the stored preview.
    assert_eq!(engine.search(&query("tailonlytoken")).unwrap().len(), 1);

    let stored: usize = {
        let reader = engine.ci.index_reader().unwrap();
        let searcher = reader.searcher();
        let doc: tantivy::TantivyDocument = searcher.doc(tantivy::DocAddress::new(0, 0)).unwrap();
        use tantivy::schema::Value;
        doc.get_first(engine.ci.f_preview).and_then(|v| v.as_str()).unwrap().len()
    };
    assert!(stored <= crate::limits::PREVIEW_MAX_BYTES, "stored preview is {stored} bytes");

    let doc_id = crate::crawler::doc_id_for(&file);
    let preview_chars = |chunks: Vec<crate::types::Chunk>| chunks.iter().map(|c| c.text.len()).sum::<usize>();
    // Restricted (checked) retrieval re-reads the unchanged file for the full text.
    let full = engine.get_chunks_restricted(doc_id).unwrap();
    assert!(preview_chars(full) >= text.len(), "the full text is re-read");
    // The unchecked path never re-reads files.
    let short = engine.get_chunks(doc_id).unwrap();
    assert!(preview_chars(short) <= crate::limits::PREVIEW_MAX_BYTES + 64);
    // A changed file is not re-read: the stored preview is used.
    std::fs::write(&file, "completely different").unwrap();
    let after = engine.get_chunks_restricted(doc_id).unwrap();
    assert!(preview_chars(after) <= crate::limits::PREVIEW_MAX_BYTES + 64);
}

#[test]
fn new_files_stop_just_below_the_cap_and_the_warning_starts_at_ninety_percent() {
    use crate::budget::{budget_state_for, fill_limit, state_for, update_limit};
    let cap = 100_000_000;
    assert_eq!(state_for(0, cap), BudgetState::Ok);
    assert_eq!(state_for(89_999_999, cap), BudgetState::Ok);
    assert_eq!(state_for(90_000_000, cap), BudgetState::Near);
    assert_eq!(state_for(97_999_999, cap), BudgetState::Near);
    assert_eq!(state_for(98_000_000, cap), BudgetState::Full, "the last 2% is the flush reserve");
    assert_eq!(state_for(500_000_000, cap), BudgetState::Full);
    assert_eq!(budget_state_for(5000, 0), BudgetState::Ok);
    assert!(fill_limit(cap) <= cap && update_limit(cap) <= cap && fill_limit(cap) < update_limit(cap));
}
