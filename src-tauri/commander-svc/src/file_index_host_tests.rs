// SPDX-License-Identifier: AGPL-3.0-or-later
use std::cell::Cell;

use serde_json::json;
use wincmd_fileindex::{AllowAll, FileHit, HostAnswer, HostKind, HostOrder, HostQuery, Verdict};
use wincmd_shared::file_index::MAX_QUERY_CHARS;

use super::*;

const ME: &str = "S-1-5-21-1-2-3-1001";

struct Fake {
    calls: Cell<u32>,
    seen: std::cell::RefCell<Option<HostQuery>>,
    answer: HostAnswer,
    /// A folder the fake engine asks the gate about, and what the gate said.
    ask_gate: Option<&'static str>,
    verdict: Cell<Option<Verdict>>,
}

impl Fake {
    fn new(answer: HostAnswer) -> Self {
        Self {
            calls: Cell::new(0),
            seen: Default::default(),
            answer,
            ask_gate: None,
            verdict: Cell::new(None),
        }
    }
}

struct Panics;

impl FolderGate for Panics {
    fn check(&mut self, _folder: &str) -> Verdict {
        panic!("an administrator's search must not use a gate");
    }
}

struct Denies;

impl FolderGate for Denies {
    fn check(&mut self, _folder: &str) -> Verdict {
        Verdict::Deny
    }
}

impl Engine for Fake {
    fn search(&self, query: &HostQuery, gate: &mut dyn FolderGate) -> HostAnswer {
        self.calls.set(self.calls.get() + 1);
        if let Some(folder) = self.ask_gate {
            self.verdict.set(Some(gate.check(folder)));
        }
        *self.seen.borrow_mut() = Some(query.clone());
        self.answer.clone()
    }
}

fn user() -> Option<Caller> {
    Some(Caller { sid: ME.into(), is_admin: false })
}

fn profiles() -> Result<Vec<(String, String)>, ()> {
    Ok(vec![
        (ME.into(), r"C:\Users\me".into()),
        ("S-1-5-21-1-2-3-1002".into(), r"C:\Users\other".into()),
    ])
}

fn ready() -> HostAnswer {
    HostAnswer::Ready {
        hits: vec![FileHit { path: r"C:\a.txt".into(), name: "a.txt".into(), size: 7, modified: 99, is_directory: false, score: 5 }],
        has_more: true,
        volumes: vec!["C:".into()],
    }
}

fn base() -> serde_json::Value {
    json!({"query":"a","limit":10,"utc_offset_seconds":0})
}

#[test]
fn unknown_request_field_is_refused() {
    let engine = Fake::new(ready());
    let mut args = base();
    args["include_private"] = json!(true);
    assert_eq!(run(args, user(), &engine, &profiles, Some(&mut AllowAll), 1), Err(INVALID));
    assert_eq!(engine.calls.get(), 0);
}

#[test]
fn oversized_request_is_refused_before_the_engine_is_called() {
    let engine = Fake::new(ready());
    let mut args = base();
    args["query"] = json!("x".repeat(MAX_QUERY_CHARS + 1));
    let read = || -> Result<Vec<(String, String)>, ()> { panic!("profiles read before validation") };
    assert_eq!(run(args, user(), &engine, &read, Some(&mut AllowAll), 1), Err(INVALID));
    assert_eq!(engine.calls.get(), 0);
}

#[test]
fn caller_without_identity_is_refused() {
    let engine = Fake::new(ready());
    assert_eq!(run(base(), None, &engine, &profiles, Some(&mut AllowAll), 1), Err(NO_IDENTITY));
    assert_eq!(engine.calls.get(), 0);
}

#[test]
fn unreadable_profile_list_refuses_a_standard_user() {
    let engine = Fake::new(ready());
    let read = || -> Result<Vec<(String, String)>, ()> { Err(()) };
    assert_eq!(run(base(), user(), &engine, &read, Some(&mut AllowAll), 1), Err(UNAVAILABLE));
    assert_eq!(engine.calls.get(), 0);
}

#[test]
fn standard_user_search_carries_other_profiles_as_exclusions() {
    let engine = Fake::new(ready());
    run(base(), user(), &engine, &profiles, Some(&mut AllowAll), 1).unwrap();
    let seen = engine.seen.borrow().clone().unwrap();
    assert_eq!(seen.excluded_folders, vec![r"C:\Users\other".to_string()]);
}

#[test]
fn administrator_gets_no_exclusions_and_the_list_is_not_even_read() {
    let engine = Fake::new(ready());
    let admin = Some(Caller { sid: ME.into(), is_admin: true });
    let read = || -> Result<Vec<(String, String)>, ()> { panic!("read for admin") };
    run(base(), admin, &engine, &read, Some(&mut AllowAll), 1).unwrap();
    assert!(engine.seen.borrow().clone().unwrap().excluded_folders.is_empty());
}

#[test]
fn request_cannot_name_its_own_exclusions_or_identity() {
    let engine = Fake::new(ready());
    let mut args = base();
    args["excluded_folders"] = json!([]);
    assert_eq!(run(args.clone(), user(), &engine, &profiles, Some(&mut AllowAll), 1), Err(INVALID));
    args = base();
    args["caller_sid"] = json!("S-1-5-18");
    assert_eq!(run(args, user(), &engine, &profiles, Some(&mut AllowAll), 1), Err(INVALID));
}

#[test]
fn reply_carries_no_match_count() {
    let engine = Fake::new(ready());
    let reply = run(base(), user(), &engine, &profiles, Some(&mut AllowAll), 1).unwrap();
    let text = reply.to_string();
    assert!(!text.contains("total") && !text.contains("count") && !text.contains("score"));
    assert_eq!(reply["status"], "ready");
    assert_eq!(reply["hits"][0]["modified_unix"], 99);
    assert_eq!(reply["has_more"], true);
    assert_eq!(reply["volumes"][0], "C:");
}

#[test]
fn building_and_unavailable_answers_carry_no_rows() {
    for (answer, status) in [(HostAnswer::Building, "building"), (HostAnswer::Unavailable, "unavailable")] {
        let engine = Fake::new(answer);
        let reply = run(base(), user(), &engine, &profiles, Some(&mut AllowAll), 1).unwrap();
        assert_eq!(reply["status"], status);
        assert_eq!(reply["hits"], json!([]));
    }
}

#[test]
fn wire_to_host_mapping_covers_every_field() {
    let engine = Fake::new(ready());
    let args = json!({
        "query":"report","limit":25,"offset":50,"utc_offset_seconds":19800,
        "scope_path":r"C:\Work","order":"size_desc",
        "filters":{"kind":"folders","extensions":["pdf","txt"],"min_size":1,"max_size":2,
                   "modified_from":3,"modified_before":4}
    });
    run(args, user(), &engine, &profiles, Some(&mut AllowAll), 777).unwrap();
    let q = engine.seen.borrow().clone().unwrap();
    assert_eq!((q.text.as_str(), q.limit, q.offset, q.utc_offset_seconds), ("report", 25, 50, 19800));
    assert_eq!(q.scope_path.as_deref(), Some(r"C:\Work"));
    assert_eq!(q.kind, Some(HostKind::Folders));
    assert_eq!(q.extensions, vec!["pdf", "txt"]);
    assert_eq!((q.min_size, q.max_size, q.modified_from, q.modified_before), (Some(1), Some(2), Some(3), Some(4)));
    assert_eq!(q.order, HostOrder::SizeDesc);
    assert_eq!(q.now_unix, 777);
}

#[test]
fn files_kind_and_modified_order_map_correctly() {
    let engine = Fake::new(ready());
    let mut args = base();
    args["order"] = json!("modified_desc");
    args["filters"] = json!({"kind":"files"});
    run(args, user(), &engine, &profiles, Some(&mut AllowAll), 1).unwrap();
    let q = engine.seen.borrow().clone().unwrap();
    assert_eq!((q.kind, q.order), (Some(HostKind::Files), HostOrder::ModifiedDesc));
}

#[test]
fn host_to_wire_mapping_keeps_every_hit_field() {
    let response = map::wire_response(ready());
    let hit = &response.hits[0];
    assert_eq!((hit.path.as_str(), hit.name.as_str(), hit.size, hit.modified_unix, hit.is_directory),
        (r"C:\a.txt", "a.txt", 7, 99, false));
}

#[test]
fn caller_needs_a_user_sid() {
    assert!(Caller::from_peer(None, true).is_none());
}

#[test]
fn standard_user_search_without_a_gate_is_refused_before_the_engine_runs() {
    let engine = Fake::new(ready());
    assert_eq!(run(base(), user(), &engine, &profiles, None, 1), Err(UNAVAILABLE));
    assert_eq!(engine.calls.get(), 0);
}

#[test]
fn standard_user_search_reaches_the_engine_with_the_callers_own_gate() {
    let mut engine = Fake::new(ready());
    engine.ask_gate = Some(r"C:\Secret");
    run(base(), user(), &engine, &profiles, Some(&mut Denies), 1).unwrap();
    assert_eq!(engine.verdict.get(), Some(Verdict::Deny));
}

#[test]
fn administrator_search_never_touches_a_gate() {
    let mut engine = Fake::new(ready());
    engine.ask_gate = Some(r"C:\Secret");
    let admin = Some(Caller { sid: ME.into(), is_admin: true });
    let read = || -> Result<Vec<(String, String)>, ()> { panic!("read for admin") };
    run(base(), admin.clone(), &engine, &read, Some(&mut Panics), 1).unwrap();
    assert_eq!(engine.verdict.get(), Some(Verdict::Allow));
    run(base(), admin, &engine, &read, None, 1).unwrap();
}
