// SPDX-License-Identifier: AGPL-3.0-or-later
//! A stand-in for a machine with far more files than the index budget can hold: tens of
//! thousands of small files in three roots plus binaries, churned across restarts, under a
//! tiny cap. Proves the on-disk size never passes the cap, that "full" and the number of
//! files left out are reported, that the newest files in the first root are indexed in
//! preference to old ones, and that raising the cap lets indexing resume.
//! Run: cargo run --release --example enormous_corpus_proof -p wincmd-search -- [cap_mb] [files]

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime};
use wincmd_search::types::{BudgetState, ContentQuery, IndexConfig};
use wincmd_search::{IndexBudget, SearchEngine};

fn noise(seed: u64, words: usize) -> String {
    let mut state = seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
    let mut out = String::with_capacity(words * 8);
    for _ in 0..words {
        state = state.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
        out.push_str(&format!("w{:06} ", (state >> 33) % 1_000_000));
    }
    out
}

fn write_file(path: &Path, text: &str, age_days: u64) {
    fs::write(path, text).unwrap();
    let when = SystemTime::now() - Duration::from_secs(age_days * 86_400);
    fs::File::options().write(true).open(path).unwrap().set_modified(when).unwrap();
}

/// Every file carries a marker for its age class, so the proof can count which were indexed.
fn populate(root: &Path, files: u64, seed: u64) {
    for n in 0..files {
        let dir = root.join(format!("d{:03}", n / 50));
        fs::create_dir_all(&dir).unwrap();
        let (marker, age) = if n % 2 == 0 { ("freshmarker", 0) } else { ("ancientmarker", 1500) };
        write_file(&dir.join(format!("n{n}.txt")), &format!("{marker} {}", noise(seed + n, 120)), age);
        if n % 12 == 0 {
            fs::write(dir.join(format!("x{n}.dll")), vec![0u8; 2048]).unwrap();
        }
    }
}

fn dir_bytes(dir: &Path) -> u64 {
    fs::read_dir(dir).map(|e| e.flatten().filter_map(|e| e.metadata().ok()).filter(|m| m.is_file()).map(|m| m.len()).sum()).unwrap_or(0)
}

fn open(index: &Path, roots: &[PathBuf], budget: &IndexBudget) -> SearchEngine {
    let make = || {
        let engine = SearchEngine::open(IndexConfig {
            roots: roots.to_vec(),
            exclusions: vec![],
            skip_paths: vec![],
            max_file_bytes: 50 * 1024 * 1024,
            index_dir: index.to_path_buf(),
        })
        .unwrap();
        engine.set_budget(budget.clone());
        engine
    };
    let engine = make();
    if engine.needs_budget_rebuild() {
        engine.stop();
        drop(engine);
        for entry in fs::read_dir(index).unwrap().flatten() {
            let _ = fs::remove_file(entry.path());
        }
        return make();
    }
    engine
}

fn index_session(index: &Path, roots: &[PathBuf], budget: &IndexBudget) -> (SearchEngine, Duration) {
    let started = Instant::now();
    let engine = open(index, roots, budget);
    engine.start_indexing().unwrap();
    std::thread::sleep(Duration::from_millis(300));
    while engine.status().is_indexing {
        assert!(started.elapsed() < Duration::from_secs(1500), "indexing did not finish");
        std::thread::sleep(Duration::from_millis(100));
    }
    (engine, started.elapsed())
}

fn hits(engine: &SearchEngine, marker: &str) -> usize {
    let query = ContentQuery { terms: marker.into(), roots: vec![], limit: 200_000, offset: 0, keyword_only: true };
    engine.search(&query).map(|h| h.len()).unwrap_or(0)
}

fn main() {
    let mut args = std::env::args().skip(1);
    let cap = args.next().and_then(|v| v.parse::<u64>().ok()).unwrap_or(20) * 1_000_000;
    let per_root = args.next().and_then(|v| v.parse::<u64>().ok()).unwrap_or(8_000);
    let base = tempfile::tempdir().unwrap();
    let index = tempfile::tempdir().unwrap();
    let roots: Vec<PathBuf> = ["Documents", "Downloads", "Projects"].iter().map(|n| base.path().join(n)).collect();
    for (i, root) in roots.iter().enumerate() {
        populate(root, per_root, (i as u64 + 1) * 10_000_000);
    }
    let total_files = per_root * roots.len() as u64;
    println!("corpus: {total_files} text files in {} roots (plus binaries), cap {:.1} MB", roots.len(), cap as f64 / 1e6);

    let max_seen = Arc::new(AtomicU64::new(0));
    let stop = Arc::new(AtomicBool::new(false));
    let sampler = {
        let (m, s, dir) = (max_seen.clone(), stop.clone(), index.path().to_path_buf());
        std::thread::spawn(move || {
            while !s.load(Ordering::Relaxed) {
                m.fetch_max(dir_bytes(&dir), Ordering::Relaxed);
                std::thread::sleep(Duration::from_millis(15));
            }
        })
    };

    let budget = IndexBudget::fixed(cap);
    let (engine, took) = index_session(index.path(), &roots, &budget);
    let first_docs = engine.indexed_document_count().unwrap();
    let status = engine.status();
    let (fresh, ancient) = (hits(&engine, "freshmarker"), hits(&engine, "ancientmarker"));
    println!(
        "first build: {first_docs} docs, state {:?}, {} of {} eligible files left out, size {:.1} MB, {:.0}s",
        status.budget_state, status.skipped_for_budget, status.eligible_files, dir_bytes(index.path()) as f64 / 1e6, took.as_secs_f64()
    );
    println!("  priority: {fresh} fresh-file hits vs {ancient} ancient-file hits");
    assert!(first_docs > 0 && first_docs < total_files, "the cap must stop indexing part-way");
    assert_eq!(status.budget_state, BudgetState::Full, "full must be reported");
    assert!(status.skipped_for_budget > 0 && status.eligible_files >= first_docs);
    assert!(fresh > ancient, "recent files must be indexed before old ones");
    engine.stop();
    drop(engine);

    // Churn across restarts: new files appear, many old ones are deleted, others rewritten.
    for round in 1..=4u64 {
        let docs_root = &roots[0];
        for n in 0..per_root / 8 {
            let gone = docs_root.join(format!("d{:03}", (n * 2) / 50)).join(format!("n{}.txt", n * 2));
            let _ = fs::remove_file(gone);
            let dir = docs_root.join(format!("d9{round}{:02}", n / 50));
            fs::create_dir_all(&dir).unwrap();
            write_file(&dir.join(format!("new{round}_{n}.txt")), &format!("freshmarker {}", noise(round * 1_000_000 + n, 120)), 0);
        }
        let (engine, took) = index_session(index.path(), &roots, &budget);
        let status = engine.status();
        println!(
            "churn round {round}: {} docs, state {:?}, left out {}, size {:.1} MB, peak {:.1} MB, {:.0}s",
            engine.indexed_document_count().unwrap(), status.budget_state, status.skipped_for_budget,
            dir_bytes(index.path()) as f64 / 1e6, max_seen.load(Ordering::Relaxed) as f64 / 1e6, took.as_secs_f64()
        );
        engine.stop();
    }
    let peak_capped = max_seen.load(Ordering::Relaxed);
    assert!(peak_capped <= cap, "index peaked at {peak_capped} bytes, above the {cap} byte cap");

    // The user raises the limit: the files that were left out are indexed on the next pass.
    let docs_before = {
        let engine = open(index.path(), &roots, &budget);
        let n = engine.indexed_document_count().unwrap();
        engine.stop();
        n
    };
    let raised = cap * 10;
    budget.max_total_bytes.store(raised, Ordering::Relaxed);
    let (engine, took) = index_session(index.path(), &roots, &budget);
    let docs_after = engine.indexed_document_count().unwrap();
    let status = engine.status();
    println!(
        "after raising the cap to {:.0} MB: {docs_before} -> {docs_after} docs, state {:?}, left out {}, size {:.1} MB, {:.0}s",
        raised as f64 / 1e6, status.budget_state, status.skipped_for_budget, dir_bytes(index.path()) as f64 / 1e6, took.as_secs_f64()
    );
    assert!(docs_after > docs_before, "raising the cap must resume indexing");
    engine.stop();
    drop(engine);

    stop.store(true, Ordering::Relaxed);
    sampler.join().unwrap();
    let peak = max_seen.load(Ordering::Relaxed);
    assert!(peak <= raised, "index peaked at {peak} bytes, above the raised cap");
    println!("PASS: peak {:.1} MB; capped phase peak {:.1} MB <= cap {:.1} MB; raising resumed indexing", peak as f64 / 1e6, peak_capped as f64 / 1e6, cap as f64 / 1e6);
}
