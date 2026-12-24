// SPDX-License-Identifier: AGPL-3.0-or-later
//! Build the name table for real volumes and time real queries.
//! Usage: bench <drive letters, e.g. CD> [--list] [query ...]   (run elevated)
//! `--list` prints every match as a bare path, for comparing against another engine.
use std::time::{Duration, Instant};

use wincmd_fileindex::query::{parse, Clock};
use wincmd_fileindex::{build, ntfs, search_volumes, VolumeIndex};

const DEFAULT_QUERIES: &[&str] = &[
    "report",
    "invoice 2026",
    "2026 invoice",
    "*.pdf",
    "wincommander",
    "a",
    "e",
    "readme md",
    "ext:pdf dm:thisweek",
    "size:>1gb",
    "folder: assets",
    "notepad",
    "hosts",
    "cargo toml",
    "résumé",
    "main.rs",
    r"in:C:SERS EXT:PDF REPORT",
];

fn median_and_worst(mut samples: Vec<Duration>) -> (f64, f64) {
    samples.sort();
    let milliseconds = |sample: Duration| sample.as_secs_f64() * 1000.0;
    (
        milliseconds(samples[samples.len() / 2]),
        milliseconds(samples[samples.len() - 1]),
    )
}

fn main() {
    let mut args = std::env::args().skip(1);
    let drives = args.next().unwrap_or_else(|| "C".into());
    let mut queries: Vec<String> = args.collect();
    let lists_all = queries.first().is_some_and(|flag| flag == "--list");
    if lists_all {
        queries.remove(0);
    }
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|elapsed| elapsed.as_secs())
        .unwrap_or(0);
    let clock = Clock {
        now: now as i64,
        utc_offset: 19_800,
    };

    let mut volumes: Vec<VolumeIndex> = Vec::new();
    for drive in drives.chars() {
        let started = Instant::now();
        let scan = match ntfs::scan_volume(drive) {
            Ok(scan) => scan,
            Err(error) => {
                eprintln!("{drive}: scan failed: {error}");
                continue;
            }
        };
        let scanned = started.elapsed();
        let index = build(&format!("{drive}:"), &scan);
        println!(
            "{drive}: {} names ({} folders) | read {:.2}s + build {:.2}s | {:.1} MB in memory | {} record slots",
            index.len(),
            index.folder_count(),
            scanned.as_secs_f64(),
            (started.elapsed() - scanned).as_secs_f64(),
            index.memory_bytes() as f64 / 1_048_576.0,
            scan.record_slots,
        );
        volumes.push(index);
    }

    let queries: Vec<&str> = if queries.is_empty() {
        DEFAULT_QUERIES.to_vec()
    } else {
        queries.iter().map(String::as_str).collect()
    };
    for text in queries {
        let query = match parse(text, clock) {
            Ok(query) => query,
            Err(error) => {
                println!("\n[{text}] rejected: {error}");
                continue;
            }
        };
        if lists_all {
            for hit in search_volumes(&volumes, &query, usize::MAX, now as u32).hits {
                println!("{}", hit.path);
            }
            continue;
        }
        let samples = (0..15)
            .map(|_| {
                let started = Instant::now();
                std::hint::black_box(search_volumes(&volumes, &query, 50, now as u32));
                started.elapsed()
            })
            .collect();
        let result = search_volumes(&volumes, &query, 50, now as u32);
        let (median, worst) = median_and_worst(samples);
        println!(
            "\n[{text}] {} matches | median {median:.1} ms, worst {worst:.1} ms",
            result.total
        );
        for hit in result.hits.iter().take(6) {
            println!("   {:>5}  {}", hit.score, hit.path);
        }
    }
}
