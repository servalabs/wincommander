// SPDX-License-Identifier: AGPL-3.0-or-later
//! Multi-word queries: all words by default, any word only when that finds nothing.

use std::fs;

use tempfile::TempDir;

use crate::lifecycle_tests::{config, query};
use crate::types::FileMeta;
use crate::SearchEngine;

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
