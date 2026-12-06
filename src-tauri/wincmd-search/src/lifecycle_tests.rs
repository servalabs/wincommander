// SPDX-License-Identifier: AGPL-3.0-or-later
//! Behaviour of the ordinary index across restarts, watcher events, orphaned files and all-words search.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;
use std::sync::mpsc;
use std::time::{Duration, Instant};

use notify::event::{CreateKind, ModifyKind, RemoveKind, RenameMode};
use notify::{Event, EventKind};
use tempfile::TempDir;

use crate::crawler::build_globset;
use crate::drain::{drain_events, DrainContext};
use crate::index::ContentIndex;
use crate::types::{ContentQuery, DocProps, FileMeta, IndexConfig};
use crate::watch::apply_fs_event_all;
use crate::SearchEngine;

fn config(index: &Path, root: &Path) -> IndexConfig {
    IndexConfig {
        roots: vec![root.to_path_buf()],
        exclusions: vec![],
        skip_paths: vec![],
        max_file_bytes: 10_000_000,
        index_dir: index.to_path_buf(),
    }
}

fn query(terms: &str, limit: usize, offset: usize) -> ContentQuery {
    ContentQuery { terms: terms.into(), roots: vec![], limit, offset, keyword_only: true }
}

/// Starts indexing, waits until the initial pass is done, stops, and reports how many files were extracted.
fn run_session(index: &Path, root: &Path) -> u64 {
    let engine = SearchEngine::open(config(index, root)).unwrap();
    engine.start_indexing().unwrap();
    let deadline = Instant::now() + Duration::from_secs(60);
    while engine.status().is_indexing {
        assert!(Instant::now() < deadline, "initial indexing did not finish");
        std::thread::sleep(Duration::from_millis(20));
    }
    assert!(engine.status().last_error.is_none(), "{:?}", engine.status().last_error);
    engine.stop();
    engine.extractions.load(Ordering::Relaxed)
}

fn hits(index: &Path, root: &Path, terms: &str) -> Vec<String> {
    let engine = SearchEngine::open(config(index, root)).unwrap();
    engine.search(&query(terms, 50, 0)).unwrap().into_iter().map(|h| h.path).collect()
}

#[test]
fn unchanged_files_are_not_re_read_on_restart() {
    let data = TempDir::new().unwrap();
    let index = TempDir::new().unwrap();
    for n in 0..5 {
        fs::write(data.path().join(format!("f{n}.txt")), format!("restarttoken{n} body")).unwrap();
    }
    assert_eq!(run_session(index.path(), data.path()), 5);
    assert_eq!(run_session(index.path(), data.path()), 0, "unchanged files were extracted again");
    fs::write(data.path().join("f2.txt"), "restarttoken2 body with more text").unwrap();
    assert_eq!(run_session(index.path(), data.path()), 1);
    assert_eq!(hits(index.path(), data.path(), "more").len(), 1);
}

#[test]
fn file_deleted_while_app_was_closed_is_removed_at_next_start() {
    let data = TempDir::new().unwrap();
    let index = TempDir::new().unwrap();
    let doomed = data.path().join("doomed.txt");
    fs::write(&doomed, "vanishingtoken").unwrap();
    fs::write(data.path().join("kept.txt"), "survivingtoken").unwrap();
    run_session(index.path(), data.path());
    assert_eq!(hits(index.path(), data.path(), "vanishingtoken").len(), 1);
    fs::remove_file(&doomed).unwrap();
    run_session(index.path(), data.path());
    assert!(hits(index.path(), data.path(), "vanishingtoken").is_empty());
    assert_eq!(hits(index.path(), data.path(), "survivingtoken").len(), 1);
}

#[test]
fn unsupported_and_oversized_files_stay_out_of_the_ordinary_index() {
    let data = TempDir::new().unwrap();
    let index = TempDir::new().unwrap();
    fs::write(data.path().join("blob.bin"), [0u8, 1, 2, 0, 3]).unwrap();
    fs::write(data.path().join("note.txt"), "plainnote").unwrap();
    let mut settings = config(index.path(), data.path());
    settings.max_file_bytes = 20;
    fs::write(data.path().join("huge.txt"), "x".repeat(100)).unwrap();
    let engine = SearchEngine::open(settings).unwrap();
    engine.start_indexing().unwrap();
    while engine.status().is_indexing {
        std::thread::sleep(Duration::from_millis(20));
    }
    engine.stop();
    assert_eq!(engine.indexed_document_count().unwrap(), 1);
}

fn orphan(dir: &Path, name: &str) -> PathBuf {
    let path = dir.join(name);
    fs::write(&path, b"stale segment bytes").unwrap();
    path
}

const ORPHAN_ID: &str = "00112233445566778899aabbccddeeff";

#[test]
fn orphaned_segment_files_are_removed_at_open() {
    let index = TempDir::new().unwrap();
    {
        let ci = ContentIndex::open_or_create(index.path()).unwrap();
        let mut writer = ci.writer().unwrap();
        ci.commit(&mut writer).unwrap();
    }
    let orphans: Vec<PathBuf> = ["idx", "pos", "term", "store", "fast", "fieldnorm", "42.del"]
        .iter()
        .map(|ext| orphan(index.path(), &format!("{ORPHAN_ID}.{ext}")))
        .collect();
    let _ci = ContentIndex::open_or_create(index.path()).unwrap();
    for path in orphans {
        assert!(!path.exists(), "{path:?} survived the sweep");
    }
}

#[test]
fn lock_and_scope_files_survive_the_orphan_sweep() {
    let index = TempDir::new().unwrap();
    {
        let ci = ContentIndex::open_or_create(index.path()).unwrap();
        let mut writer = ci.writer().unwrap();
        let meta = FileMeta { doc_id: 1, path: "C:\\x\\a.txt".into(), name: "a.txt".into(), ext: "txt".into(), mtime: 1, size: 1 };
        ci.upsert(&mut writer, &meta, "a", "keepme", &DocProps::default()).unwrap();
        ci.commit(&mut writer).unwrap();
    }
    let protected = [
        ".tantivy-writer.lock", ".tantivy-meta.lock", "scope-v2.dpapi", "scope-v1.json", "generation-7.json",
        "space-guard.state", "selection.json", "key-0001.bin", &format!("{ORPHAN_ID}.unknown"), ORPHAN_ID,
    ];
    for name in protected {
        if !index.path().join(name).exists() {
            orphan(index.path(), name);
        }
    }
    let gone = orphan(index.path(), &format!("{ORPHAN_ID}.idx"));
    let ci = ContentIndex::open_or_create(index.path()).unwrap();
    assert!(!gone.exists());
    for name in protected.iter().copied().chain(["meta.json", ".managed.json", "schema.version"]) {
        assert!(index.path().join(name).exists(), "{name} was removed");
    }
    assert_eq!(ci.doc_count(), 1);
}

#[test]
fn sweep_does_nothing_while_another_instance_holds_the_writer_lock() {
    let index = TempDir::new().unwrap();
    let first = ContentIndex::open_or_create(index.path()).unwrap();
    let held = first.writer().unwrap();
    let stray = orphan(index.path(), &format!("{ORPHAN_ID}.idx"));
    let _second = ContentIndex::open_or_create(index.path()).unwrap();
    assert!(stray.exists(), "swept without the writer lock");
    drop(held);
    let _third = ContentIndex::open_or_create(index.path()).unwrap();
    assert!(!stray.exists());
}

fn indexed(index: &Path, root: &Path, files: &[(&str, &str)]) -> Vec<PathBuf> {
    let engine = SearchEngine::open(config(index, root)).unwrap();
    let metas: Vec<FileMeta> = files
        .iter()
        .map(|(name, text)| {
            let path = root.join(name);
            fs::write(&path, text).unwrap();
            crate::crawler::collect_files(&[root.to_path_buf()], &build_globset(&[]).unwrap(), &[], u64::MAX)
                .into_iter()
                .find(|meta| meta.path == path)
                .unwrap()
        })
        .collect();
    engine.index_files_sync(metas.clone()).unwrap();
    metas.into_iter().map(|m| m.path).collect()
}

/// Feeds events through the real drain loop and waits for its final flush.
fn drain(index: &Path, root: &Path, events: Vec<Event>) {
    let engine = SearchEngine::open(config(index, root)).unwrap();
    let exclusions = build_globset(&[]).unwrap();
    let (tx, rx) = mpsc::channel();
    for event in events {
        for action in apply_fs_event_all(&event, &[], &exclusions, u64::MAX) {
            tx.send(action).unwrap();
        }
    }
    drop(tx);
    drain_events(
        DrainContext {
            ci: engine.ci.clone(),
            path_policy: engine.path_policy.clone(),
            status: engine.status.clone(),
            stop: engine.stop.clone(),
            invalid: engine.watcher_invalid.clone(),
            invalid_generation: engine.watcher_generation.clone(),
            recovery: None,
            debounce: crate::drain::COMMIT_DEBOUNCE,
            max_uncommitted: crate::drain::MAX_UNCOMMITTED,
        },
        rx,
    );
}

fn event(kind: EventKind, paths: &[&Path]) -> Event {
    Event { kind, paths: paths.iter().map(|p| p.to_path_buf()).collect(), attrs: Default::default() }
}

#[test]
fn watcher_delete_removes_the_document() {
    let data = TempDir::new().unwrap();
    let index = TempDir::new().unwrap();
    let paths = indexed(index.path(), data.path(), &[("gone.txt", "deletiontoken")]);
    assert_eq!(hits(index.path(), data.path(), "deletiontoken").len(), 1);
    fs::remove_file(&paths[0]).unwrap();
    drain(index.path(), data.path(), vec![event(EventKind::Remove(RemoveKind::File), &[&paths[0]])]);
    assert!(hits(index.path(), data.path(), "deletiontoken").is_empty());
}

#[test]
fn rename_removes_the_old_path() {
    let data = TempDir::new().unwrap();
    let index = TempDir::new().unwrap();
    let paths = indexed(index.path(), data.path(), &[("before.txt", "renametoken")]);
    let after = data.path().join("after.txt");
    fs::rename(&paths[0], &after).unwrap();
    // One event carrying both paths, then the split From/To form some backends use.
    drain(index.path(), data.path(), vec![event(EventKind::Modify(ModifyKind::Name(RenameMode::Both)), &[&paths[0], &after])]);
    assert_eq!(hits(index.path(), data.path(), "renametoken"), vec![after.to_string_lossy().into_owned()]);

    let back = data.path().join("back.txt");
    fs::rename(&after, &back).unwrap();
    drain(index.path(), data.path(), vec![
        event(EventKind::Modify(ModifyKind::Name(RenameMode::From)), &[&after]),
        event(EventKind::Modify(ModifyKind::Name(RenameMode::To)), &[&back]),
        event(EventKind::Create(CreateKind::File), &[&back]),
    ]);
    assert_eq!(hits(index.path(), data.path(), "renametoken"), vec![back.to_string_lossy().into_owned()]);
}

fn word_index(docs: &[(&str, &str)]) -> (TempDir, TempDir, SearchEngine) {
    let data = TempDir::new().unwrap();
    let index = TempDir::new().unwrap();
    let engine = SearchEngine::open(config(index.path(), data.path())).unwrap();
    let metas: Vec<FileMeta> = docs
        .iter()
        .map(|(name, text)| {
            fs::write(data.path().join(name), text).unwrap();
            FileMeta { doc_id: crate::crawler::doc_id_for(&data.path().join(name)), path: data.path().join(name), name: (*name).into(), ext: "txt".into(), mtime: 1, size: text.len() as u64 }
        })
        .collect();
    engine.index_files_sync(metas).unwrap();
    (data, index, engine)
}

#[test]
fn second_word_narrows_results() {
    let (_data, _index, engine) = word_index(&[
        ("both.txt", "quarterly forecast"),
        ("first.txt", "quarterly summary"),
        ("second.txt", "annual forecast"),
    ]);
    let found = engine.search(&query("quarterly forecast", 10, 0)).unwrap();
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].name, "both.txt");
    assert_eq!(engine.search(&query("quarterly", 10, 0)).unwrap().len(), 2);
}

#[test]
fn all_words_results_page_consistently() {
    let mut docs: Vec<(String, String)> = (0..5).map(|n| (format!("both{n}.txt"), format!("crimson apple {n}"))).collect();
    docs.extend((0..3).map(|n| (format!("red{n}.txt"), format!("crimson pear {n}"))));
    let refs: Vec<(&str, &str)> = docs.iter().map(|(a, b)| (a.as_str(), b.as_str())).collect();
    let (_data, _index, engine) = word_index(&refs);
    let mut seen = Vec::new();
    for offset in [0, 2, 4, 6] {
        seen.extend(engine.search(&query("crimson apple", 2, offset)).unwrap().into_iter().map(|h| h.name));
    }
    seen.sort();
    assert_eq!(seen, ["both0.txt", "both1.txt", "both2.txt", "both3.txt", "both4.txt"]);
}

#[test]
fn any_word_fallback_is_the_same_on_every_page() {
    let mut docs: Vec<(String, String)> = (0..4).map(|n| (format!("z{n}.txt"), format!("zebra stripes {n}"))).collect();
    docs.extend((0..4).map(|n| (format!("a{n}.txt"), format!("apple orchard {n}"))));
    let refs: Vec<(&str, &str)> = docs.iter().map(|(a, b)| (a.as_str(), b.as_str())).collect();
    let (_data, _index, engine) = word_index(&refs);
    assert!(engine.search(&query("zebra apple", 10, 0)).unwrap().len() == 8, "no all-words match, so any word must match");
    let mut seen = Vec::new();
    for offset in [0, 3, 6] {
        let page = engine.search(&query("zebra apple", 3, offset)).unwrap();
        assert!(!page.is_empty(), "page at offset {offset} lost the fallback");
        seen.extend(page.into_iter().map(|h| h.name));
    }
    let unique: std::collections::HashSet<_> = seen.iter().collect();
    assert_eq!((seen.len(), unique.len()), (8, 8));
}

#[test]
fn status_reports_index_size() {
    let data = TempDir::new().unwrap();
    let index = TempDir::new().unwrap();
    fs::write(data.path().join("a.txt"), "sizetoken content").unwrap();
    let engine = SearchEngine::open(config(index.path(), data.path())).unwrap();
    engine.start_indexing().unwrap();
    while engine.status().is_indexing {
        std::thread::sleep(Duration::from_millis(20));
    }
    engine.stop();
    let on_disk: u64 = fs::read_dir(index.path()).unwrap().flatten().map(|e| e.metadata().unwrap().len()).sum();
    assert!(on_disk > 0);
    assert_eq!(engine.status().index_size_bytes, on_disk);
}

#[test]
fn continuous_churn_still_commits_within_the_age_cap() {
    let data = TempDir::new().unwrap();
    let index = TempDir::new().unwrap();
    let engine = SearchEngine::open(config(index.path(), data.path())).unwrap();
    let (tx, rx) = mpsc::channel();
    let ci = engine.ci.clone();
    let context = DrainContext {
        ci: engine.ci.clone(),
        path_policy: engine.path_policy.clone(),
        status: engine.status.clone(),
        stop: engine.stop.clone(),
        invalid: engine.watcher_invalid.clone(),
        invalid_generation: engine.watcher_generation.clone(),
        recovery: None,
        debounce: Duration::from_millis(500),
        max_uncommitted: Duration::from_millis(1500),
    };
    let worker = std::thread::spawn(move || drain_events(context, rx));
    let exclusions = build_globset(&[]).unwrap();
    let mut committed_while_streaming = false;
    // Events arrive every 100 ms, so the 500 ms quiet period never occurs.
    for n in 0..40 {
        let path = data.path().join(format!("churn{n}.txt"));
        fs::write(&path, format!("churntoken{n}")).unwrap();
        for action in apply_fs_event_all(&event(EventKind::Create(CreateKind::File), &[&path]), &[], &exclusions, u64::MAX) {
            tx.send(action).unwrap();
        }
        std::thread::sleep(Duration::from_millis(100));
        committed_while_streaming |= ci.doc_count() > 0;
    }
    drop(tx);
    worker.join().unwrap();
    assert!(committed_while_streaming, "no commit happened during continuous churn");
}
