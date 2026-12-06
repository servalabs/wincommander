// SPDX-License-Identifier: AGPL-3.0-or-later
use super::*;

const CLOCK: Clock = Clock {
    now: 1_796_617_800,
    utc_offset: 19_800,
};

fn text(words: &[&str]) -> Vec<Term> {
    words
        .iter()
        .map(|word| Term::Text((*word).to_owned()))
        .collect()
}

fn parsed(input: &str) -> Query {
    parse(input, CLOCK).unwrap()
}

#[test]
fn words_are_lower_cased_and_kept_separate() {
    assert_eq!(
        parsed("Tax  REPORT 2026").terms,
        text(&["tax", "report", "2026"])
    );
}

#[test]
fn quoted_phrase_stays_one_literal_even_with_special_characters() {
    assert_eq!(
        parsed(r#""Annual Report*" ext"#).terms,
        text(&["annual report*", "ext"])
    );
    assert_eq!(parsed(r#""ext:pdf""#).terms, text(&["ext:pdf"]));
}

#[test]
fn unterminated_quote_still_yields_the_phrase() {
    assert_eq!(parsed(r#""my file"#).terms, text(&["my file"]));
}

#[test]
fn wildcard_word_becomes_a_pattern() {
    assert_eq!(
        parsed("*.PDF inv?ice").terms,
        vec![
            Term::Pattern("*.pdf".into()),
            Term::Pattern("inv?ice".into()),
        ]
    );
}

#[test]
fn typed_path_fragment_splits_into_folder_and_name_words() {
    assert_eq!(
        parsed(r"Projects\site/index").terms,
        text(&["projects", "site", "index"])
    );
}

#[test]
fn kind_extension_and_scope_limits_are_read() {
    let query = parsed(r#"folder: ext:PDF;.docx, in:"C:\Program Files\" assets"#);
    assert_eq!(query.kind, Kind::Folders);
    assert_eq!(query.extensions, vec!["pdf", "docx"]);
    assert_eq!(query.scope.as_deref(), Some(r"C:\Program Files"));
    assert_eq!(query.terms, text(&["assets"]));
    assert_eq!(parsed("file:notes").terms, text(&["notes"]));
    assert_eq!(parsed("file:notes").kind, Kind::Files);
}

#[test]
fn size_limits_cover_every_form_the_filter_chips_send() {
    let megabyte = 1u64 << 20;
    assert_eq!(parsed("size:<1mb").max_size, Some(megabyte - 1));
    assert_eq!(parsed("size:>100mb").min_size, Some(100 * megabyte + 1));
    let range = parsed("size:1mb..100mb");
    assert_eq!(
        (range.min_size, range.max_size),
        (Some(megabyte), Some(100 * megabyte))
    );
    assert_eq!(parsed("size:>=1.5gb").min_size, Some(3 << 29));
    assert_eq!(parsed("size:<=10kb").max_size, Some(10 << 10));
}

#[test]
fn bad_size_and_date_are_reported_not_ignored() {
    assert!(parse("size:big", CLOCK)
        .unwrap_err()
        .contains("not a number"));
    assert!(parse("size:5xb", CLOCK).unwrap_err().contains("unit"));
    assert!(parse("dm:whenever", CLOCK)
        .unwrap_err()
        .contains("not known"));
}

#[test]
fn date_limit_sets_a_start() {
    let query = parsed("dm:thisweek invoice");
    assert!(query.modified_from.is_some() && query.modified_before.is_none());
    assert!(query.has_limits());
    assert!(!parsed("invoice").has_limits());
}

#[test]
fn unknown_prefix_is_searched_as_text() {
    assert_eq!(parsed("note:draft").terms, text(&["note:draft"]));
}

#[test]
fn more_words_than_the_engine_tracks_is_an_error() {
    assert!(parse("a b c d e f g h i", CLOCK)
        .unwrap_err()
        .contains("Too many"));
    assert!(parse("a b c d e f g h", CLOCK).is_ok());
}
