// SPDX-License-Identifier: AGPL-3.0-or-later
// Consistency tests: resources/gpo/commander.admx and en-US/commander.adml
// against each other and against the Rust policy catalogue. These catch the
// mistakes that make Group Policy Management refuse to load a template.

use super::model::{Kind, GP_KEY, LOCKED_SETTINGS_SUBKEY, POLICIES};
use regex::Regex;
use std::collections::BTreeSet;

const ADMX: &str = include_str!("../../../../resources/gpo/commander.admx");
const ADML: &str = include_str!("../../../../resources/gpo/en-US/commander.adml");
const NS: &str = "http://schemas.microsoft.com/GroupPolicy/2006/07/PolicyDefinitions";
const LIST_POLICY: &str = "LockedSettings";
/// Read by Pro's scanner setup straight from the registry (`scanner_setup/provider_pin.rs`), outside
/// the catalogue: its values are multi-string, which the policy engine does not read.
const EXTERNAL_POLICY: &str = "ManagedScannerPin";
const EXTERNAL_KEY: &str = r"SOFTWARE\Policies\ServaLabs\WinCommander\ManagedScanner";

fn strip_comments(xml: &str) -> String {
    Regex::new(r"(?s)<!--.*?-->").unwrap().replace_all(xml, "").into_owned()
}

fn policy_blocks(admx: &str) -> Vec<(String, String)> {
    let re = Regex::new(r#"(?s)<policy\s+name="([^"]+)"(.*?)</policy>"#).unwrap();
    re.captures_iter(admx)
        .map(|c| (c[1].to_string(), c[0].to_string()))
        .collect()
}

fn attr(block: &str, name: &str) -> Option<String> {
    let re = Regex::new(&format!(r#"\b{name}="([^"]*)""#)).unwrap();
    re.captures(block).map(|c| c[1].to_string())
}

#[test]
fn both_files_are_well_formed() {
    let tag = Regex::new(r"<(/?)([A-Za-z][\w:.-]*)([^>]*?)(/?)>").unwrap();
    for (label, xml) in [("admx", ADMX), ("adml", ADML)] {
        let clean = strip_comments(xml);
        let mut stack: Vec<String> = Vec::new();
        for c in tag.captures_iter(&clean) {
            let (closing, name, selfclose) = (&c[1] == "/", c[2].to_string(), &c[4] == "/");
            if selfclose {
                continue;
            }
            if closing {
                assert_eq!(stack.pop().as_deref(), Some(name.as_str()), "{label}: unbalanced </{name}>");
            } else {
                stack.push(name);
            }
        }
        assert!(stack.is_empty(), "{label}: unclosed tags {stack:?}");
        assert!(clean.trim_start().starts_with("<?xml"), "{label}: missing XML declaration");
    }
}

#[test]
fn both_files_use_the_microsoft_policy_namespace() {
    for (label, xml) in [("admx", ADMX), ("adml", ADML)] {
        assert!(xml.contains(&format!("xmlns=\"{NS}\"")), "{label}: wrong default namespace");
    }
    assert!(ADMX.contains("<target prefix=\"commander\" namespace=\"ServaLabs.Policies.WinCommander\""));
    assert!(ADMX.contains("<using prefix=\"windows\" namespace=\"Microsoft.Policies.Windows\""));
}

#[test]
fn admx_policies_match_the_rust_catalogue() {
    let in_admx: BTreeSet<String> = policy_blocks(&strip_comments(ADMX)).into_iter().map(|(n, _)| n).collect();
    let mut expected: BTreeSet<String> = POLICIES.iter().map(|p| p.name.to_string()).collect();
    expected.insert(LIST_POLICY.to_string());
    expected.insert(EXTERNAL_POLICY.to_string());
    assert_eq!(in_admx, expected);
}

#[test]
fn every_policy_has_the_right_shape_for_its_kind() {
    let admx = strip_comments(ADMX);
    for (name, block) in policy_blocks(&admx) {
        assert_eq!(attr(&block, "class").as_deref(), Some("Machine"), "{name}");
        let want_key = if name == EXTERNAL_POLICY { EXTERNAL_KEY } else { GP_KEY };
        assert_eq!(attr(&block, "key").as_deref(), Some(want_key), "{name}: key");
        let kind = POLICIES.iter().find(|p| p.name == name).map(|p| p.kind);
        match kind {
            Some(Kind::Flag) => {
                assert_eq!(attr(&block, "valueName").as_deref(), Some(name.as_str()), "{name}");
                assert!(block.contains("<enabledValue>") && block.contains("<decimal value=\"1\""), "{name}");
                assert!(block.contains("<disabledValue>") && block.contains("<decimal value=\"0\""), "{name}");
                assert!(!block.contains("<elements>"), "{name}");
                assert!(attr(&block, "presentation").is_none(), "{name}");
            }
            Some(Kind::Text { max_len }) => {
                assert!(block.contains(&format!("<text id=\"{name}_Value\" valueName=\"{name}\"")), "{name}");
                assert!(block.contains(&format!("maxLength=\"{max_len}\"")), "{name}: maxLength");
            }
            Some(Kind::Count { min, max }) => {
                assert!(block.contains(&format!("<decimal id=\"{name}_Value\" valueName=\"{name}\"")), "{name}");
                assert!(block.contains(&format!("minValue=\"{min}\" maxValue=\"{max}\"")), "{name}: range");
            }
            None if name == EXTERNAL_POLICY => {
                assert!(block.contains("<multiText id=\"ManagedScanner_ServerUrls\" valueName=\"ServerUrls\""), "{name}");
                assert!(block.contains("<text id=\"ManagedScanner_CaSha256\" valueName=\"CaSha256\""), "{name}");
            }
            None => {
                assert_eq!(name, LIST_POLICY);
                let want = format!("key=\"{GP_KEY}\\{LOCKED_SETTINGS_SUBKEY}\"");
                assert!(block.contains("<list "), "{name}");
                assert!(block.contains(&want), "{name}: list key");
                assert!(block.contains("explicitValue=\"true\""), "{name}: explicitValue");
            }
        }
    }
}

#[test]
fn policy_children_follow_schema_order() {
    let r = Regex::new(r#"<supportedOn ref="([^"]+)""#).unwrap();
    for (name, block) in policy_blocks(&strip_comments(ADMX)) {
        let pos = |needle: &str| block.find(needle);
        let cat = pos("<parentCategory").unwrap_or_else(|| panic!("{name}: parentCategory"));
        let sup = pos("<supportedOn").unwrap_or_else(|| panic!("{name}: supportedOn child"));
        assert!(cat < sup, "{name}: parentCategory must precede supportedOn");
        assert!(attr(&block, "supported").is_none(), "{name}: supported= attribute is not valid");
        for later in ["<enabledValue", "<disabledValue", "<elements"] {
            if let Some(p) = pos(later) {
                assert!(sup < p, "{name}: supportedOn must precede {later}");
            }
        }
        let reference = r.captures(&block).map(|c| c[1].to_string()).unwrap();
        let prefix = reference.split(':').next().unwrap();
        assert_eq!(prefix, "windows", "{name}: supportedOn must use a declared prefix");
    }
}

#[test]
fn categories_resolve() {
    let admx = strip_comments(ADMX);
    let names: BTreeSet<String> = Regex::new(r#"<category\s+name="([^"]+)""#)
        .unwrap()
        .captures_iter(&admx)
        .map(|c| c[1].to_string())
        .collect();
    let parents = Regex::new(r#"<parentCategory ref="([^"]+)""#).unwrap();
    for c in parents.captures_iter(&admx) {
        let r = &c[1];
        assert!(r.contains(':') || names.contains(r), "unknown category {r}");
    }
}

fn adml_ids(adml: &str, tag: &str) -> Vec<String> {
    Regex::new(&format!(r#"<{tag}\s+id="([^"]+)""#))
        .unwrap()
        .captures_iter(adml)
        .map(|c| c[1].to_string())
        .collect()
}

#[test]
fn every_admx_string_and_presentation_exists_in_adml() {
    let admx = strip_comments(ADMX);
    let adml = strip_comments(ADML);
    let strings: BTreeSet<String> = adml_ids(&adml, "string").into_iter().collect();
    let presentations: BTreeSet<String> = adml_ids(&adml, "presentation").into_iter().collect();

    let s = Regex::new(r"\$\(string\.([\w.-]+)\)").unwrap();
    for c in s.captures_iter(&admx) {
        assert!(strings.contains(&c[1]), "ADMX uses $(string.{}) missing from ADML", &c[1]);
    }
    let p = Regex::new(r"\$\(presentation\.([\w.-]+)\)").unwrap();
    for c in p.captures_iter(&admx) {
        assert!(presentations.contains(&c[1]), "ADMX uses $(presentation.{}) missing from ADML", &c[1]);
    }
}

#[test]
fn every_policy_has_name_and_explain_strings() {
    let adml = strip_comments(ADML);
    let strings: BTreeSet<String> = adml_ids(&adml, "string").into_iter().collect();
    for (name, _) in policy_blocks(&strip_comments(ADMX)) {
        assert!(strings.contains(&format!("{name}_Name")), "{name}_Name");
        assert!(strings.contains(&format!("{name}_Explain")), "{name}_Explain");
    }
}

#[test]
fn adml_has_no_duplicate_or_unused_ids_and_clean_text() {
    let adml = strip_comments(ADML);
    let ids = adml_ids(&adml, "string");
    let unique: BTreeSet<&String> = ids.iter().collect();
    assert_eq!(ids.len(), unique.len(), "duplicate string ids");

    let admx = strip_comments(ADMX);
    for id in &ids {
        assert!(admx.contains(&format!("$(string.{id})")), "ADML string {id} is never used");
    }
    let body = Regex::new(r#"(?s)<string id="[^"]+">(.*?)</string>"#).unwrap();
    for c in body.captures_iter(&adml) {
        let t = &c[1];
        assert!(!t.starts_with(char::is_whitespace) && !t.ends_with(char::is_whitespace), "string has stray edge whitespace: {t:.40}");
    }
}

#[test]
fn presentations_reference_real_elements() {
    let admx = strip_comments(ADMX);
    let adml = strip_comments(ADML);

    let element_ids: BTreeSet<String> = Regex::new(r#"<(?:text|multiText|list|enum|decimal|boolean)\s+id="([^"]+)""#)
        .unwrap()
        .captures_iter(&admx)
        .map(|c| c[1].to_string())
        .collect();
    let refs = Regex::new(r#"<(?:textBox|multiTextBox|listBox|checkBox|dropdownList|decimalTextBox)\s+refId="([^"]+)""#).unwrap();
    let ref_ids: BTreeSet<String> = refs.captures_iter(&adml).map(|c| c[1].to_string()).collect();
    assert_eq!(element_ids, ref_ids, "every element needs a presentation control and vice versa");

    // A policy with elements needs a presentation attribute, and only those do.
    for (name, block) in policy_blocks(&admx) {
        let has_elements = block.contains("<elements>");
        assert_eq!(attr(&block, "presentation").is_some(), has_elements, "{name}");
        if has_elements {
            assert_eq!(attr(&block, "presentation"), Some(format!("$(presentation.{name})")), "{name}");
        }
    }
}

/// Text of one ADML string.
fn explain_text(adml: &str, id: &str) -> String {
    let re = Regex::new(&format!(r#"(?s)<string id="{id}">(.*?)</string>"#)).unwrap();
    re.captures(adml).unwrap_or_else(|| panic!("string {id}")).get(1).unwrap().as_str().to_string()
}

/// "Disabled" writes 0. A 0 enforces nothing for a flag policy, but Group Policy still SET the name,
/// so Fleet is blocked (INTERFACES.md section 2; `resolve::parse_source` puts it in `defined`).
/// The template must say so, not "the user's own choice" alone and not "0 or absent = not enforced".
#[test]
fn explain_text_says_that_disabled_still_blocks_fleet() {
    let adml = strip_comments(ADML);
    for def in POLICIES.iter().filter(|p| p.fleet_settable) {
        let text = explain_text(&adml, &format!("{}_Explain", def.name));
        assert!(!text.contains("0 or absent"), "{}: Disabled and Not configured are not the same", def.name);
        assert!(!text.contains("When disabled or not configured"), "{}: Disabled and Not configured are not the same", def.name);
        if matches!(def.kind, Kind::Flag) || def.name == "AdminModeIdleMinutes" {
            assert!(text.contains("Fleet"), "{}: the text must say what Disabled / a set value does to Fleet", def.name);
        }
    }
    let header = ADMX.split("-->").next().unwrap();
    assert!(!header.contains("An absent or 0 value means"), "the template header repeats the old claim");
}

