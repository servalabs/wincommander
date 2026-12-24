// SPDX-License-Identifier: AGPL-3.0-or-later
use std::sync::{Arc, Mutex};

use chrono::FixedOffset;
use serde_json::{json, Value};
use wincmd_shared::file_index::{
    FileIndexFilters, FileIndexHit, FileIndexOrder, FileIndexSearchRequest,
    FileIndexSearchResponse, FileIndexStatus,
};

use super::*;

type Calls = Arc<Mutex<Vec<(u32, u32)>>>;

fn hit(path: &str) -> FileIndexHit {
    FileIndexHit {
        name: path.rsplit('\\').next().unwrap().to_string(),
        path: path.to_string(),
        size: 10,
        modified_unix: 1_700_000_000,
        is_directory: false,
    }
}

fn request(query: &str, limit: u32) -> FileIndexSearchRequest {
    FileIndexSearchRequest {
        query: query.into(),
        limit,
        offset: 0,
        utc_offset_seconds: 0,
        scope_path: None,
        filters: FileIndexFilters::default(),
        order: FileIndexOrder::default(),
    }
}

// Volume V: is private; everything else is an ordinary disk.
fn inspect(path: &Path) -> Option<ObservedVolume> {
    let private = path.to_str().is_some_and(|text| text.starts_with("V:"));
    let root = if private { r"V:\" } else { r"C:\" };
    Some(ObservedVolume {
        root: root.into(),
        identity: "id".into(),
        is_private: private,
    })
}

fn unchanged(_: &PublicSearchPolicy) -> bool {
    true
}

fn changed(_: &PublicSearchPolicy) -> bool {
    false
}

fn policy() -> PublicSearchPolicy {
    PublicSearchPolicy::new(Vec::new(), "generation".into())
}

/// A service holding `universe`: it serves `[offset, offset + limit)` like the real verb
/// and records every (offset, limit) it was asked for.
fn service(
    universe: Vec<FileIndexHit>,
) -> (impl FnMut(Value) -> std::future::Ready<Result<Value, String>>, Calls) {
    let calls: Calls = Arc::default();
    let seen = calls.clone();
    let call = move |args: Value| {
        let asked: FileIndexSearchRequest = serde_json::from_value(args).unwrap();
        seen.lock().unwrap().push((asked.offset, asked.limit));
        let start = (asked.offset as usize).min(universe.len());
        let end = (start + asked.limit as usize).min(universe.len());
        let reply = FileIndexSearchResponse {
            status: FileIndexStatus::Ready,
            hits: universe[start..end].to_vec(),
            has_more: end < universe.len(),
            volumes: vec!["C:".into()],
        };
        std::future::ready(Ok(serde_json::to_value(reply).unwrap()))
    };
    (call, calls)
}

async fn search_with(
    limit: usize,
    universe: Vec<FileIndexHit>,
    still_valid: PolicyUnchanged,
) -> (Result<EsResponse, String>, Calls) {
    let (call, calls) = service(universe);
    let result = run_search(
        request("report", limit as u32),
        "report".into(),
        limit,
        policy(),
        inspect,
        still_valid,
        call,
    )
    .await;
    (result, calls)
}

fn error_of(result: Result<EsResponse, String>) -> String {
    match result {
        Ok(_) => panic!("expected the search to fail"),
        Err(message) => message,
    }
}

fn paths(response: &EsResponse) -> Vec<&str> {
    response.results.iter().map(|row| row.full_path.as_str()).collect()
}

#[tokio::test]
async fn row_on_a_private_volume_is_never_returned() {
    let universe = vec![hit(r"C:\a.txt"), hit(r"V:\secret.txt"), hit(r"C:\b.txt")];
    let (result, _) = search_with(50, universe, unchanged).await;
    assert_eq!(paths(&result.unwrap()), [r"C:\a.txt", r"C:\b.txt"]);
}

#[tokio::test]
async fn dropped_rows_are_refilled_from_the_next_offset() {
    let mut universe: Vec<_> = (0..51).map(|n| hit(&format!(r"V:\p{n}.txt"))).collect();
    universe.extend((0..60).map(|n| hit(&format!(r"C:\ok{n}.txt"))));
    let (result, calls) = search_with(50, universe, unchanged).await;
    let response = result.unwrap();
    assert_eq!(response.results.len(), 50);
    assert!(response.has_more && !response.incomplete);
    // Page size is limit + 1; the second request starts where the first ended.
    assert_eq!(*calls.lock().unwrap(), [(0, 51), (51, 51)]);
}

#[tokio::test]
async fn refill_stops_at_the_raw_row_bound_and_marks_incomplete() {
    let universe: Vec<_> = (0..25_000).map(|n| hit(&format!(r"V:\p{n}.txt"))).collect();
    let (result, calls) = search_with(2_000, universe, unchanged).await;
    let response = result.unwrap();
    assert!(response.incomplete && !response.has_more);
    assert!(response.results.is_empty());
    let calls = calls.lock().unwrap();
    assert!(calls.len() <= 40, "asked {} pages", calls.len());
    assert!(calls.iter().map(|(_, limit)| *limit as usize).sum::<usize>() <= 20_000);
}

#[tokio::test]
async fn total_is_the_number_of_rows_returned_not_a_provider_count() {
    let universe: Vec<_> = (0..300).map(|n| hit(&format!(r"C:\f{n}.txt"))).collect();
    let (result, _) = search_with(50, universe, unchanged).await;
    let response = result.unwrap();
    assert_eq!(response.total, response.results.len());
    assert_eq!(response.total, 50);
    assert!(response.has_more);
}

#[tokio::test]
async fn building_and_unavailable_map_to_the_exact_error_strings() {
    for (status, expected) in [
        (FileIndexStatus::Building, "FILE_INDEX_BUILDING"),
        (FileIndexStatus::Unavailable, "FILE_INDEX_UNAVAILABLE"),
    ] {
        let reply = serde_json::to_value(FileIndexSearchResponse::without_hits(status)).unwrap();
        let result = run_search(
            request("a", 50),
            "a".into(),
            50,
            policy(),
            inspect,
            unchanged,
            move |_| std::future::ready(Ok(reply.clone())),
        )
        .await;
        assert_eq!(error_of(result), expected);
    }
}

#[tokio::test]
async fn pipe_error_maps_to_unavailable() {
    let failing = |_: Value| std::future::ready(Err(r"service connect failed: C:\secret".to_string()));
    let result = run_search(request("a", 50), "a".into(), 50, policy(), inspect, unchanged, failing)
        .await;
    assert_eq!(error_of(result), "FILE_INDEX_UNAVAILABLE");
    // A reply the app cannot decode is the same failure.
    let garbage = |_: Value| std::future::ready(Ok(json!({"status": "sideways"})));
    let result = run_search(request("a", 50), "a".into(), 50, policy(), inspect, unchanged, garbage)
        .await;
    assert_eq!(error_of(result), "FILE_INDEX_UNAVAILABLE");
}

#[test]
fn folder_row_has_the_same_shape_as_an_everything_folder_row() {
    let folder = FileIndexHit {
        name: "Reports".into(),
        path: r"C:\Users\me\Reports".into(),
        size: 0,
        modified_unix: 1_700_000_000,
        is_directory: true,
    };
    let row = map::es_result_from_hit(&folder);
    assert_eq!(row.size, "");
    assert_eq!(row.directory, r"C:\Users\me");
    assert_eq!(row.full_path, r"C:\Users\me\Reports");
    assert_eq!(row.name, "Reports");
    assert!(row.icon_data.is_none());
    // es.exe prints a file's size in plain bytes and a drive-root parent as "C:\".
    let file = map::es_result_from_hit(&hit(r"C:\a.txt"));
    assert_eq!((file.size.as_str(), file.directory.as_str()), ("10", r"C:\"));
}

#[test]
fn modified_time_uses_the_everything_format() {
    // 2023-11-14 22:13:20 UTC at +05:30.
    let zone = FixedOffset::east_opt(19_800).unwrap();
    assert_eq!(map::format_modified_in(1_700_000_000, &zone), "2023-11-15T03:43:20");
    assert_eq!(map::format_modified_in(0, &zone), "");
    let local = map::format_modified(1_700_000_000);
    let shape = regex::Regex::new(r"^\d{4}-\d{2}-\d{2}T\d{2}:\d{2}:\d{2}$").unwrap();
    assert!(shape.is_match(&local), "{local}");
}

#[tokio::test]
async fn duplicate_paths_from_two_pages_appear_once() {
    // Page one (101 rows) holds Dup plus five private rows, so a second page is fetched.
    let mut universe: Vec<_> = (0..96).map(|n| hit(&format!(r"C:\f{n}.txt"))).collect();
    universe[10] = hit(r"C:\Dup.txt");
    universe.extend((0..5).map(|n| hit(&format!(r"V:\p{n}.txt"))));
    universe.push(hit(r"c:\dup.txt"));
    universe.push(hit(r"C:\last.txt"));
    let (result, calls) = search_with(100, universe, unchanged).await;
    let response = result.unwrap();
    assert_eq!(calls.lock().unwrap().len(), 2);
    let found = paths(&response);
    let dups = found.iter().filter(|p| p.eq_ignore_ascii_case(r"C:\dup.txt")).count();
    assert_eq!(dups, 1);
    assert_eq!(found.len(), 97);
}

#[tokio::test]
async fn policy_change_during_the_search_fails_the_search() {
    let (result, _) = search_with(50, vec![hit(r"C:\a.txt")], changed).await;
    assert_eq!(error_of(result), "Search volume state changed. Run the search again.");
}

#[tokio::test]
async fn oversized_query_is_refused_before_calling_the_service() {
    let long = "x".repeat(513);
    let (call, calls) = service(vec![hit(r"C:\a.txt")]);
    let result = run_search(request(&long, 50), long.clone(), 50, policy(), inspect, unchanged, call)
        .await;
    assert!(error_of(result).contains("too long"));
    assert!(calls.lock().unwrap().is_empty());
}
