// SPDX-License-Identifier: AGPL-3.0-or-later
//! Index size across restarts: 200 generated files, 5 restarts, 10 edits between restarts.
//! Run: cargo run --release --example restart_size_proof -p wincmd-search

use std::collections::HashSet;
use std::fs;
use std::path::Path;
use std::time::{Duration, Instant};
use wincmd_search::{types::IndexConfig, SearchEngine};

fn words(seed: u64, count: usize) -> String {
    let mut state = seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
    let mut text = String::with_capacity(count * 8);
    for _ in 0..count {
        state = state.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
        text.push_str(&format!("w{:05} ", (state >> 33) % 20_000));
    }
    text
}

fn session(index: &Path, data: &Path) {
    let engine = SearchEngine::open(IndexConfig {
        roots: vec![data.to_path_buf()],
        exclusions: vec![],
        skip_paths: vec![],
        max_file_bytes: 50_000_000,
        index_dir: index.to_path_buf(),
    })
    .unwrap();
    engine.start_indexing().unwrap();
    let deadline = Instant::now() + Duration::from_secs(300);
    while engine.status().is_indexing {
        assert!(Instant::now() < deadline, "indexing did not finish");
        std::thread::sleep(Duration::from_millis(50));
    }
    engine.stop();
}

fn total_bytes(dir: &Path) -> u64 {
    fs::read_dir(dir).unwrap().flatten().map(|e| e.metadata().unwrap().len()).sum()
}

/// Segment files whose segment id meta.json does not list.
fn unreferenced(dir: &Path) -> Vec<String> {
    let meta: serde_json::Value = serde_json::from_slice(&fs::read(dir.join("meta.json")).unwrap()).unwrap();
    let live: HashSet<String> = meta["segments"]
        .as_array()
        .unwrap()
        .iter()
        .map(|s| s["segment_id"].as_str().unwrap().replace('-', ""))
        .collect();
    fs::read_dir(dir)
        .unwrap()
        .flatten()
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .filter(|name| name.len() > 33 && name.as_bytes()[32] == b'.' && name[..32].bytes().all(|b| b.is_ascii_hexdigit()))
        .filter(|name| !live.contains(&name[..32]))
        .collect()
}

fn main() {
    let data = tempfile::tempdir().unwrap();
    let index = tempfile::tempdir().unwrap();
    for n in 0..200 {
        fs::write(data.path().join(format!("doc{n:03}.txt")), words(n, 3_000)).unwrap();
    }
    let source_bytes = total_bytes(data.path());
    session(index.path(), data.path());
    let first = total_bytes(index.path());
    println!("source files: 200, {:.1} MB", source_bytes as f64 / 1e6);
    println!("restart 1 (first build): index {:.1} MB, unreferenced files {}", first as f64 / 1e6, unreferenced(index.path()).len());
    for restart in 2..=5u64 {
        for n in 0..10u64 {
            let file = (restart * 37 + n * 11) % 200;
            fs::write(data.path().join(format!("doc{file:03}.txt")), words(1_000 + restart * 100 + n, 3_000)).unwrap();
        }
        session(index.path(), data.path());
        println!("restart {restart}: index {:.1} MB, unreferenced files {}", total_bytes(index.path()) as f64 / 1e6, unreferenced(index.path()).len());
    }
    let last = total_bytes(index.path());
    let stray = unreferenced(index.path());
    println!("ratio last/first: {:.2}", last as f64 / first as f64);
    if !stray.is_empty() {
        println!("unreferenced: {stray:?}");
    }
    assert!(stray.is_empty(), "{} files on disk are not referenced by meta.json", stray.len());
    assert!(last as f64 <= first as f64 * 1.5, "index grew {:.2}x over 5 restarts", last as f64 / first as f64);
    println!("PASS");
}
