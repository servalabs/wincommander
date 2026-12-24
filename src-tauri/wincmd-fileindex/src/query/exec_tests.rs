// SPDX-License-Identifier: AGPL-3.0-or-later
use super::*;
use crate::build::build;
use crate::build::tests::scan_of;
use crate::query::{parse, Clock};

const NOW: u32 = 1_796_617_800;
const CLOCK: Clock = Clock {
    now: NOW as i64,
    utc_offset: 19_800,
};

/// A small disk with personal, system and tool-generated areas.
fn disk() -> VolumeIndex {
    build(
        "C:",
        &scan_of(&[
            (100, 5, "Users", true, 0),
            (101, 100, "Meera", true, 0),
            (102, 101, "Documents", true, 0),
            (103, 102, "Invoices", true, 0),
            (104, 103, "2026", true, 0),
            (110, 104, "acme.pdf", false, 40_000),
            (111, 104, "Zenith Invoice 2026.PDF", false, 90_000),
            (112, 102, "Annual Report 2026.docx", false, 2_000_000),
            (113, 102, "report.txt", false, 100),
            (114, 102, "2026 report draft.txt", false, 300),
            (115, 102, "Résumé.pdf", false, 5_000),
            (200, 5, "Windows", true, 0),
            (201, 200, "System32", true, 0),
            (210, 201, "report.dll", false, 70_000),
            (211, 201, "ab.sys", false, 10),
            (212, 201, "ba.sys", false, 10),
            (300, 5, "Projects", true, 0),
            (301, 300, "site", true, 0),
            (302, 301, "node_modules", true, 0),
            (310, 302, "report.js", false, 900),
            (311, 301, "movie.mkv", false, 3_000_000_000),
            (312, 301, "Reports", true, 0),
            (313, 312, "q1.xlsx", false, 20_000),
        ]),
    )
}

fn run(index: &VolumeIndex, text: &str) -> (u64, Vec<String>) {
    let found = search(index, &parse(text, CLOCK).unwrap(), 50, NOW);
    (
        found.total,
        found
            .hits
            .iter()
            .map(|hit| index.path(hit.row as usize))
            .collect(),
    )
}

fn names(index: &VolumeIndex, text: &str) -> Vec<String> {
    let mut names: Vec<String> = run(index, text)
        .1
        .iter()
        .map(|path| path.rsplit('\\').next().unwrap().to_owned())
        .collect();
    names.sort();
    names
}

#[test]
fn words_match_in_any_order_and_any_case() {
    let index = disk();
    let expected = vec!["2026 report draft.txt", "Annual Report 2026.docx"];
    assert_eq!(names(&index, "report 2026"), expected);
    assert_eq!(names(&index, "2026 REPORT"), expected);
}

#[test]
fn a_word_may_be_supplied_by_a_parent_folder() {
    let index = disk();
    assert_eq!(names(&index, "invoices acme"), vec!["acme.pdf"]);
    assert_eq!(names(&index, r"Invoices\2026\acme"), vec!["acme.pdf"]);
}

#[test]
fn a_folder_name_alone_does_not_pull_in_everything_under_it() {
    let index = disk();
    assert_eq!(names(&index, "windows"), vec!["Windows"]);
    assert_eq!(names(&index, "reports"), vec!["Reports"]);
}

#[test]
fn text_does_not_match_across_two_neighbouring_names() {
    let index = disk();
    // "ab.sys" and "ba.sys" sit next to each other in the table.
    assert_eq!(run(&index, "sysba").0, 0);
    assert_eq!(run(&index, "sysab").0, 0);
}

#[test]
fn accented_names_match_in_either_case() {
    let index = disk();
    assert_eq!(names(&index, "RÉSUMÉ"), vec!["Résumé.pdf"]);
    assert_eq!(names(&index, "résu"), vec!["Résumé.pdf"]);
}

#[test]
fn personal_file_ranks_above_system_and_tool_files_of_the_same_name() {
    let index = disk();
    let (total, paths) = run(&index, "report");
    assert_eq!(total, 6);
    assert_eq!(paths[0], r"C:\Users\Meera\Documents\report.txt");
    let position = |needle: &str| paths.iter().position(|path| path.contains(needle)).unwrap();
    assert!(position("Annual Report") < position("System32"));
    assert!(position("System32") < position("node_modules"));
}

#[test]
fn total_counts_every_match_even_when_fewer_are_returned() {
    let index = disk();
    let found = search(&index, &parse("report", CLOCK).unwrap(), 2, NOW);
    assert_eq!((found.total, found.hits.len()), (6, 2));
}

#[test]
fn pattern_must_match_the_whole_name() {
    let index = disk();
    assert_eq!(
        names(&index, "*.pdf"),
        vec!["Résumé.pdf", "Zenith Invoice 2026.PDF", "acme.pdf"]
    );
    assert_eq!(
        names(&index, "report.*"),
        vec!["report.dll", "report.js", "report.txt"]
    );
    assert_eq!(names(&index, "??.sys"), vec!["ab.sys", "ba.sys"]);
    assert_eq!(names(&index, "repor?"), Vec::<String>::new());
}

#[test]
fn type_kind_and_size_limits_narrow_results() {
    let index = disk();
    assert_eq!(
        names(&index, "ext:pdf;docx 2026"),
        vec!["Annual Report 2026.docx", "Zenith Invoice 2026.PDF"]
    );
    assert_eq!(names(&index, "folder: 2026"), vec!["2026"]);
    assert_eq!(names(&index, "file: 2026").len(), 3);
    assert_eq!(names(&index, "size:>1gb"), vec!["movie.mkv"]);
    assert_eq!(
        names(&index, "size:<1kb report"),
        vec!["2026 report draft.txt", "report.js", "report.txt"]
    );
    assert_eq!(names(&index, "ext:mkv"), vec!["movie.mkv"]);
    assert_eq!(names(&index, "ext:nosuchtype"), Vec::<String>::new());
}

#[test]
fn folder_scope_keeps_results_inside_that_folder_only() {
    let index = disk();
    assert_eq!(
        names(&index, r"in:C:\Projects report"),
        vec!["Reports", "report.js"]
    );
    assert_eq!(
        names(&index, r#"in:"c:\users\meera\documents" ext:pdf"#),
        vec!["Résumé.pdf", "Zenith Invoice 2026.PDF", "acme.pdf"]
    );
    assert_eq!(run(&index, r"in:D:\Projects report").0, 0);
    assert_eq!(run(&index, r"in:C:\Missing report").0, 0);
}

#[test]
fn date_limit_excludes_files_changed_before_the_range() {
    let index = disk();
    // Every fixture file was last changed in mid-2025.
    assert_eq!(run(&index, "dm:today report").0, 0);
    assert_eq!(run(&index, "dm:thisyear report").0, 0);
}

#[test]
fn empty_query_returns_nothing_rather_than_the_whole_disk() {
    assert_eq!(run(&disk(), "   ").0, 0);
}

#[test]
fn many_rows_across_worker_chunks_are_all_counted() {
    let names: Vec<String> = (0..200_000).map(|n| format!("file{n:06}.dat")).collect();
    let mut rows: Vec<(u64, u64, &str, bool, u64)> = vec![(30, 5, "bulk", true, 0)];
    rows.extend(
        names
            .iter()
            .enumerate()
            .map(|(n, name)| (1000 + n as u64, 30, name.as_str(), false, 1)),
    );
    let mut scan = scan_of(&rows);
    scan.record_slots = 300_000;
    let index = build("C:", &scan);
    let containing = |text: &str| names.iter().filter(|name| name.contains(text)).count() as u64;
    assert_eq!(run(&index, "file").0, 200_000);
    assert_eq!(run(&index, "file1999").0, containing("file1999"));
    assert_eq!(run(&index, "bulk 0655").0, containing("0655"));
    assert_eq!(
        run(&index, "55 06 dat").0,
        names
            .iter()
            .filter(|n| n.contains("55") && n.contains("06"))
            .count() as u64
    );
    assert_eq!(run(&index, "ext:dat").0, 200_000);
    assert_eq!(run(&index, "file19999?.dat").0, 10);
}
