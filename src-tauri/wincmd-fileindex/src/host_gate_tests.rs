// SPDX-License-Identifier: AGPL-3.0-or-later
//! The folder gate: hidden names never show, however the page falls, and the work follows
//! the page, not the number of matches.
use std::collections::HashSet;

use super::*;
use crate::gate::{FolderGate, Verdict};

/// Answers from a deny list and records every folder it was asked about.
struct Counting {
    denied: Vec<String>,
    asked: Vec<String>,
    stop_after: Option<usize>,
}

impl Counting {
    fn denying(denied: &[&str]) -> Self {
        Self {
            denied: denied.iter().map(|d| (*d).to_owned()).collect(),
            asked: Vec::new(),
            stop_after: None,
        }
    }
}

impl FolderGate for Counting {
    fn check(&mut self, folder: &str) -> Verdict {
        if self.stop_after.is_some_and(|n| self.asked.len() >= n) {
            return Verdict::Stop;
        }
        self.asked.push(folder.to_owned());
        if self.denied.iter().any(|d| d.eq_ignore_ascii_case(folder)) {
            Verdict::Deny
        } else {
            Verdict::Allow
        }
    }
}

fn leak(text: String) -> &'static str {
    Box::leak(text.into_boxed_str())
}

/// `folders` folders under the root, `files` files named alike spread over them.
fn broad_rows(files: u64, folders: u64) -> Vec<Row> {
    let mut rows: Vec<Row> = (0..folders)
        .map(|i| (1_000 + i, 5, leak(format!("dir{i}")), true, 0))
        .collect();
    rows.extend((0..files).map(|j| (1_000 + folders + j, 1_000 + j % folders, "report q.txt", false, 7)));
    rows
}

fn ready(answer: HostAnswer) -> (Vec<String>, bool) {
    match answer {
        HostAnswer::Ready { hits, has_more, .. } => {
            (hits.into_iter().map(|hit| hit.path).collect(), has_more)
        }
        other => panic!("expected an answer, got {other:?}"),
    }
}

fn ask_gated(rig: &Rig, request: &HostQuery, gate: &mut dyn FolderGate) -> (Vec<String>, bool) {
    for _ in 0..500 {
        let answer = rig.host.search(request, gate);
        if answer != HostAnswer::Building {
            return ready(answer);
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    panic!("still building");
}

fn parent_of(path: &str) -> &str {
    path.rsplit_once('\\').unwrap().0
}

fn checks_follow_the_page(files: u64, folders: u64) {
    let rig = rig(&broad_rows(files, folders));
    let mut request = query("report");
    request.limit = 5;
    let mut gate = Counting::denying(&[]);
    let started = Instant::now();
    let (paths, has_more) = ask_gated(&rig, &request, &mut gate);
    println!(
        "{files} matches in {folders} folders: {} checks, {:?}",
        gate.asked.len(),
        started.elapsed()
    );
    assert_eq!(paths.len(), 5);
    assert!(has_more);
    // One more than the page is needed to know about "more": 6 distinct folders at most.
    assert!(gate.asked.len() <= 6, "asked {} folders", gate.asked.len());
}

#[test]
fn checks_are_bounded_by_the_page_not_by_the_matches() {
    checks_follow_the_page(30_000, 3_000);
}

#[test]
#[ignore = "bench: 500k matches in 50k folders; run with --release -- --ignored --nocapture"]
fn bench_broad_query_over_half_a_million_names() {
    checks_follow_the_page(500_000, 50_000);
}

#[test]
fn a_few_folders_holding_many_matches_cost_a_few_checks() {
    let rig = rig(&broad_rows(3_000, 3));
    let mut gate = Counting::denying(&[]);
    let mut request = query("report");
    request.limit = 5;
    let (paths, _) = ask_gated(&rig, &request, &mut gate);
    assert_eq!(paths.len(), 5);
    assert!(gate.asked.len() <= 3);
    let distinct: HashSet<_> = gate.asked.iter().collect();
    assert_eq!(distinct.len(), gate.asked.len(), "a folder was checked twice");
}

#[test]
fn a_denied_folder_never_shows_and_pages_still_line_up() {
    let rig = rig(&broad_rows(12, 4));
    let denied = r"C:\dir1";
    let mut all = query("report");
    all.limit = 100;
    let (everything, _) = ask_gated(&rig, &all, &mut Counting::denying(&[]));
    let expected: Vec<String> = everything
        .into_iter()
        .filter(|path| !parent_of(path).eq_ignore_ascii_case(denied))
        .collect();
    assert_eq!(expected.len(), 9);

    let mut joined = Vec::new();
    for (offset, more) in [(0, true), (3, true), (6, false)] {
        let mut page = query("report");
        page.limit = 3;
        page.offset = offset;
        let (paths, has_more) = ask_gated(&rig, &page, &mut Counting::denying(&[denied]));
        assert_eq!(has_more, more, "offset {offset}");
        joined.extend(paths);
    }
    assert_eq!(joined, expected);
}

#[test]
fn denying_everything_gives_an_empty_page_whatever_the_match_count() {
    let rig = rig(&broad_rows(2_000, 20));
    let all: Vec<String> = (0..20).map(|i| format!(r"C:\dir{i}")).collect();
    let refs: Vec<&str> = all.iter().map(String::as_str).collect();
    let mut gate = Counting::denying(&refs);
    let (paths, has_more) = ask_gated(&rig, &query("report"), &mut gate);
    assert!(paths.is_empty() && !has_more);
    assert!(gate.asked.len() <= 20);
}

#[test]
fn a_shortfall_looks_deeper_and_finds_the_one_visible_folder() {
    // 60 folders hold one match each; 59 are denied, so the first rounds come up short.
    let rig = rig(&broad_rows(60, 60));
    let all: Vec<String> = (0..59).map(|i| format!(r"C:\dir{i}")).collect();
    let refs: Vec<&str> = all.iter().map(String::as_str).collect();
    let mut request = query("report");
    request.limit = 5;
    let mut gate = Counting::denying(&refs);
    let (paths, has_more) = ask_gated(&rig, &request, &mut gate);
    assert_eq!(paths.len(), 1);
    assert!(paths[0].starts_with(r"C:\dir59\"));
    assert!(!has_more);
    assert!(gate.asked.len() <= 60);
}

#[test]
fn a_gate_that_stops_leaves_undecided_hits_hidden() {
    let rig = rig(&broad_rows(40, 10));
    let mut gate = Counting::denying(&[]);
    gate.stop_after = Some(2);
    let mut request = query("report");
    request.limit = 30;
    let (paths, has_more) = ask_gated(&rig, &request, &mut gate);
    let checked: HashSet<&str> = gate.asked.iter().map(String::as_str).collect();
    assert_eq!(checked.len(), 2);
    assert!(!paths.is_empty() && paths.len() <= 8);
    assert!(paths.iter().all(|path| checked.contains(parent_of(path))));
    assert!(!has_more);
}

#[test]
fn a_gate_with_no_budget_gives_a_well_formed_empty_answer() {
    let rig = rig(&broad_rows(40, 10));
    let mut gate = Counting::denying(&[]);
    gate.stop_after = Some(0);
    let (paths, has_more) = ask_gated(&rig, &query("report"), &mut gate);
    assert!(paths.is_empty() && !has_more);
}

#[test]
fn a_match_beyond_a_cut_off_volume_is_found_across_two_volumes() {
    let rig = rig(&broad_rows(20, 20));
    rig.disk.add_drive('D', &broad_rows(3, 3));
    rig.allowed.lock().unwrap().push(volume('D', "disk-d"));
    let denied: Vec<String> = (0..20).map(|i| format!(r"C:\dir{i}")).collect();
    let refs: Vec<&str> = denied.iter().map(String::as_str).collect();
    let mut request = query("report");
    request.limit = 2;
    let mut seen = Vec::new();
    for _ in 0..200 {
        seen = ask_gated(&rig, &request, &mut Counting::denying(&refs)).0;
        if seen.len() == 2 {
            break;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    assert_eq!(seen.len(), 2);
    assert!(seen.iter().all(|path| path.starts_with(r"D:\")));
    let (_, has_more) = ask_gated(&rig, &request, &mut Counting::denying(&refs));
    assert!(has_more);
}

#[test]
fn one_match_per_folder_costs_one_check_per_hit_plus_one_for_more() {
    let rig = rig(&broad_rows(1_000, 1_000));
    let mut request = query("report");
    request.limit = 5;
    let mut gate = Counting::denying(&[]);
    let (paths, has_more) = ask_gated(&rig, &request, &mut gate);
    assert_eq!(paths.len(), 5);
    assert!(has_more);
    assert_eq!(gate.asked.len(), 6);
}
