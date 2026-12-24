// SPDX-License-Identifier: AGPL-3.0-or-later
//! Index size under churn: a synthetic corpus with multi-MB logs / jsonl / csv /
//! unknown-extension files, rewritten repeatedly across restarts, with a sampler
//! recording the MAXIMUM on-disk size seen (not just the final one).
//! Run: cargo run --release --example churn_budget_proof -p wincmd-search -- [cap_mb]
//! `cap_mb` (optional) sets the hard budget; omit for an effectively unlimited one.

use std::fs;
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};
use wincmd_search::{types::IndexConfig, IndexBudget, SearchEngine};

struct Rng(u64);
impl Rng {
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
        self.0 >> 33
    }
}

fn log_text(seed: u64, bytes: usize) -> String {
    let mut r = Rng(seed ^ 0x9e3779b97f4a7c15);
    let mut out = String::with_capacity(bytes + 200);
    let mut n = 0u64;
    while out.len() < bytes {
        n += 1;
        out.push_str(&format!(
            "2026-12-14T10:{:02}:{:02}.{:03}Z INFO svc-{} req={:012x} user=u{} path=/api/v1/item/{} status={} latency={}ms trace={:016x}\n",
            (n / 60) % 60, n % 60, r.next() % 1000, r.next() % 40, r.next() << 12 | r.next(), r.next() % 5000,
            r.next() % 90_000, [200, 200, 200, 404, 500][(r.next() % 5) as usize], r.next() % 900, r.next() << 20 ^ r.next()
        ));
    }
    out
}

fn json_text(seed: u64, bytes: usize) -> String {
    let mut r = Rng(seed ^ 0xabcdef12345);
    let mut out = String::with_capacity(bytes + 200);
    while out.len() < bytes {
        out.push_str(&format!(
            "{{\"id\":\"{:016x}\",\"event\":\"click\",\"user\":\"u{}\",\"session\":\"{:012x}\",\"value\":{},\"tag\":\"t{}\"}}\n",
            r.next() << 20 ^ r.next(), r.next() % 8000, r.next() << 12 | r.next(), r.next() % 100_000, r.next() % 300
        ));
    }
    out
}

fn csv_text(seed: u64, bytes: usize) -> String {
    let mut r = Rng(seed ^ 0x1234567);
    let mut out = String::from("id,name,email,amount,note\n");
    while out.len() < bytes {
        out.push_str(&format!(
            "{},cust{},cust{}@example.org,{}.{:02},order {:x} shipped\n",
            r.next() % 10_000_000, r.next() % 50_000, r.next() % 50_000, r.next() % 9000, r.next() % 100, r.next()
        ));
    }
    out
}

fn prose(seed: u64, words: usize) -> String {
    let mut r = Rng(seed);
    let mut text = String::with_capacity(words * 8);
    for _ in 0..words {
        text.push_str(&format!("w{:05} ", r.next() % 20_000));
    }
    text
}

const MB: usize = 1024 * 1024;

fn write_corpus(data: &Path, generation: u64) {
    let g = generation * 1000;
    for n in 0..8u64 {
        fs::write(data.join(format!("big{n}.log")), log_text(g + n, 3 * MB)).unwrap();
        fs::write(data.join(format!("mid{n}.log")), log_text(g + 100 + n, 900 * 1024)).unwrap();
    }
    for n in 0..6u64 {
        fs::write(data.join(format!("big{n}.jsonl")), json_text(g + 200 + n, 3 * MB)).unwrap();
        fs::write(data.join(format!("mid{n}.jsonl")), json_text(g + 300 + n, 700 * 1024)).unwrap();
        fs::write(data.join(format!("dump{n}.trace")), log_text(g + 400 + n, 1_800_000)).unwrap();
        fs::write(data.join(format!("orders{n}.csv")), csv_text(g + 500 + n, 4 * MB)).unwrap();
    }
}

fn write_static_prose(data: &Path) {
    for n in 0..150u64 {
        fs::write(data.join(format!("doc{n:03}.txt")), prose(n, 4_000)).unwrap();
    }
}

fn dir_bytes(dir: &Path) -> u64 {
    fs::read_dir(dir).map(|e| e.flatten().filter_map(|e| e.metadata().ok()).filter(|m| m.is_file()).map(|m| m.len()).sum()).unwrap_or(0)
}

fn open(index: &Path, data: &Path, cap: Option<u64>) -> SearchEngine {
    let open_once = || {
        let engine = SearchEngine::open(IndexConfig {
            roots: vec![data.to_path_buf()],
            exclusions: vec![],
            skip_paths: vec![],
            max_file_bytes: 50 * 1024 * 1024,
            index_dir: index.to_path_buf(),
        })
        .unwrap();
        if let Some(cap) = cap {
            engine.set_budget(IndexBudget::fixed(cap));
        }
        engine
    };
    let engine = open_once();
    // What the app does at open: an index still over budget after cleanup is rebuilt.
    if cap.is_some() && engine.needs_budget_rebuild() {
        engine.stop();
        drop(engine);
        for entry in fs::read_dir(index).unwrap().flatten() {
            let _ = fs::remove_file(entry.path());
        }
        return open_once();
    }
    engine
}

fn wait_idle(engine: &SearchEngine) {
    let deadline = Instant::now() + Duration::from_secs(900);
    std::thread::sleep(Duration::from_millis(300));
    while engine.status().is_indexing {
        assert!(Instant::now() < deadline, "indexing did not finish");
        std::thread::sleep(Duration::from_millis(50));
    }
}

fn main() {
    let cap: Option<u64> = std::env::args().nth(1).and_then(|v| v.parse::<u64>().ok()).map(|mb| mb * 1_000_000);
    let data = tempfile::tempdir().unwrap();
    let index = tempfile::tempdir().unwrap();
    write_static_prose(data.path());
    write_corpus(data.path(), 0);
    let source = dir_bytes(data.path());
    println!("corpus: {:.1} MB of source, cap = {}", source as f64 / 1e6, cap.map_or("none".into(), |c| format!("{:.1} MB", c as f64 / 1e6)));

    let max_seen = Arc::new(AtomicU64::new(0));
    let stop = Arc::new(AtomicBool::new(false));
    let sampler = {
        let (m, s, dir) = (max_seen.clone(), stop.clone(), index.path().to_path_buf());
        std::thread::spawn(move || {
            while !s.load(Ordering::Relaxed) {
                m.fetch_max(dir_bytes(&dir), Ordering::Relaxed);
                std::thread::sleep(Duration::from_millis(20));
            }
        })
    };

    let started = Instant::now();
    let mut peaks = Vec::new();
    for round in 0..6u64 {
        // Restart: rewrite every big file with new content, then a fresh session.
        if round > 0 {
            write_corpus(data.path(), round);
        }
        let engine = open(index.path(), data.path(), cap);
        engine.start_indexing().unwrap();
        wait_idle(&engine);
        // In-session churn: rewrite the mid-size logs while the watcher runs (several commits).
        for pass in 0..3u64 {
            for n in 0..8u64 {
                fs::write(data.path().join(format!("mid{n}.log")), log_text(round * 77 + pass * 13 + n + 5000, 900 * 1024)).unwrap();
            }
            std::thread::sleep(Duration::from_secs(5)); // > 3 s watcher debounce
        }
        let status = engine.status();
        let (state, skipped) = (status.budget_state, status.skipped_for_budget);
        let after_session = dir_bytes(index.path());
        engine.stop();
        drop(engine);
        let at_rest = dir_bytes(index.path());
        peaks.push(max_seen.load(Ordering::Relaxed));
        println!(
            "round {round}: docs {} state {:?} skipped {} | in-session {:.1} MB | at rest {:.1} MB | max-so-far {:.1} MB | {:.0}s",
            status.indexed_docs, state, skipped, after_session as f64 / 1e6, at_rest as f64 / 1e6,
            max_seen.load(Ordering::Relaxed) as f64 / 1e6, started.elapsed().as_secs_f64()
        );
    }
    stop.store(true, Ordering::Relaxed);
    sampler.join().unwrap();
    let final_bytes = dir_bytes(index.path());
    let max = max_seen.load(Ordering::Relaxed);
    println!("RESULT final {:.1} MB, max sampled {:.1} MB (source {:.1} MB)", final_bytes as f64 / 1e6, max as f64 / 1e6, source as f64 / 1e6);
    if let Some(c) = cap {
        assert!(max <= c, "index peaked at {max} bytes, above the {c} byte cap");
        println!("PASS: peak {:.1} MB <= cap {:.1} MB", max as f64 / 1e6, c as f64 / 1e6);
    }
    let _ = peaks;
}
