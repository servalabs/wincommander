// SPDX-License-Identifier: AGPL-3.0-or-later
//! What a page of answers holds: paging, order, typed filters, exclusions, several volumes.
use super::*;
use crate::live::apply::tests::DISK;
use crate::testing::Row;

fn many_reports() -> Vec<Row> {
    let mut rows: Vec<Row> = vec![(100, 5, "Docs", true, 0)];
    let names: [&'static str; 6] = [
        "report a.txt",
        "report b.txt",
        "report c.txt",
        "report d.txt",
        "report e.txt",
        "report f.txt",
    ];
    for (number, name) in names.into_iter().enumerate() {
        rows.push((
            200 + number as u64,
            100,
            name,
            false,
            10 * (number as u64 + 1),
        ));
    }
    rows
}

#[test]
fn page_one_plus_page_two_equals_one_double_size_page() {
    let rig = rig(&many_reports());
    let mut first = query("report");
    first.limit = 3;
    let mut second = first.clone();
    second.offset = 3;
    let mut both = query("report");
    both.limit = 6;
    let mut joined = rig.paths(&first);
    joined.extend(rig.paths(&second));
    assert_eq!(joined, rig.paths(&both));
    assert_eq!(joined.len(), 6);
}

#[test]
fn has_more_is_true_only_when_a_match_remains_after_the_page() {
    let rig = rig(&many_reports());
    let mut request = query("report");
    request.limit = 5;
    let HostAnswer::Ready { has_more, .. } = rig.ask(&request) else {
        panic!()
    };
    assert!(has_more);
    request.limit = 6;
    let HostAnswer::Ready { has_more, .. } = rig.ask(&request) else {
        panic!()
    };
    assert!(!has_more);
    request.limit = 3;
    request.offset = 3;
    let HostAnswer::Ready { has_more, hits, .. } = rig.ask(&request) else {
        panic!()
    };
    assert!(!has_more && hits.len() == 3);
}

#[test]
fn the_order_decides_which_rows_survive_the_limit() {
    let rig = rig(&many_reports());
    let mut request = query("report");
    request.limit = 1;
    request.order = HostOrder::SizeDesc;
    assert_eq!(rig.paths(&request), vec![r"C:\Docs\report f.txt"]);
    // All were written at the same time, so the newest is decided by relevance then row.
    request.order = HostOrder::ModifiedDesc;
    assert_eq!(rig.paths(&request).len(), 1);
}

#[test]
fn typed_filters_replace_the_same_filter_typed_in_the_text() {
    let rig = rig(DISK);
    let mut request = query("ext:xlsx a");
    request.extensions = vec!["pdf".into()];
    assert_eq!(
        rig.paths(&request),
        vec![format!(r"{DOCS}\Invoices\acme.pdf")]
    );
    let mut request = query("acme");
    request.kind = Some(HostKind::Folders);
    assert!(rig.paths(&request).is_empty());
    let mut request = query("size:>1gb acme");
    request.min_size = Some(1);
    request.max_size = Some(100_000);
    assert_eq!(rig.paths(&request).len(), 1);
    let mut request = query("acme");
    request.scope_path = Some(r"C:\Projects".into());
    assert!(rig.paths(&request).is_empty());
}

#[test]
fn excluded_folders_never_count_toward_the_page_or_has_more() {
    let rig = rig(&many_reports());
    let mut request = query("report");
    request.limit = 6;
    request.excluded_folders = vec![r"c:\DOCS".into()];
    let HostAnswer::Ready { hits, has_more, .. } = rig.ask(&request) else {
        panic!()
    };
    assert!(hits.is_empty() && !has_more);
    request.scope_path = Some(r"C:\Docs".into());
    assert!(rig.paths(&request).is_empty());
    request.scope_path = None;
    request.text = r"in:C:\Docs report".into();
    assert!(rig.paths(&request).is_empty());
}

#[test]
fn text_the_parser_rejects_gives_an_empty_answer_not_an_error() {
    let rig = rig(DISK);
    assert!(rig.paths(&query("size:lots")).is_empty());
}

#[test]
fn several_volumes_answer_together_in_one_order() {
    let rig = rig(&[
        (100, 5, "Docs", true, 0),
        (110, 100, "plan one.txt", false, 5),
    ]);
    rig.disk.add_drive(
        'D',
        &[
            (100, 5, "Backup", true, 0),
            (110, 100, "plan two.txt", false, 5),
        ],
    );
    rig.allowed.lock().unwrap().push(volume('D', "disk-d"));
    let mut request = query("plan");
    request.limit = 10;
    let mut paths = rig.paths(&request);
    // The first search builds C: only; wait for D: as well.
    for _ in 0..200 {
        if paths.len() == 2 {
            break;
        }
        std::thread::sleep(Duration::from_millis(10));
        paths = rig.paths(&request);
    }
    paths.sort();
    assert_eq!(
        paths,
        vec![r"C:\Docs\plan one.txt", r"D:\Backup\plan two.txt"]
    );
}
