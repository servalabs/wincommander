// SPDX-License-Identifier: AGPL-3.0-or-later
// src-tauri/commander-free/src/gpo_policy/pages.rs
//
// The page table the screens and the backend share: which pages exist, which one-page flags hide
// which page, which pages the staff profile hides. One JSON file (src/lib/policyPages.json) feeds
// both this module and src/lib/rolloutPolicy.ts; a test on each side keeps it equal to
// `PanelId` in src/types/panels.ts.

use crate::rollout_admin::policy_flag;
use serde::Deserialize;
use wincmd_rollout::EffectivePolicy;
use std::collections::BTreeMap;
use std::sync::OnceLock;

const PAGE_TABLE: &str = include_str!("../../../../src/lib/policyPages.json");

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PageTable {
    /// Every navigable page id (`PanelId`).
    pub pages: Vec<String>,
    /// Pages that can never be hidden by policy.
    pub protected: Vec<String>,
    /// Pages the staff profile hides.
    pub staff_hidden: Vec<String>,
    /// One-page flags: policy name -> page id.
    pub narrow_flags: BTreeMap<String, String>,
    /// Fix All exclusions: policy name -> finding ids Fix All must skip. The screens read it; this side
    /// keeps it so the drift test can hold it equal to the catalogue.
    #[cfg_attr(not(test), allow(dead_code))]
    pub fix_all_exclusions: BTreeMap<String, Vec<String>>,
}

pub fn table() -> &'static PageTable {
    static TABLE: OnceLock<PageTable> = OnceLock::new();
    // The text is a compile-time constant checked by the tests below.
    TABLE.get_or_init(|| serde_json::from_str(PAGE_TABLE).expect("policyPages.json is valid"))
}

/// What a HiddenPages text names.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct HiddenPagesParse {
    pub hidden: Vec<String>,
    pub unknown: Vec<String>,
    pub protected: Vec<String>,
}

/// Twin of `parseHiddenPages` in src/lib/rolloutPolicy.ts: comma-separated page ids, case and spaces ignored.
pub fn parse_hidden_pages(raw: &str) -> HiddenPagesParse {
    let t = table();
    let mut out = HiddenPagesParse::default();
    for part in raw.split(',') {
        let id = part.trim().to_lowercase();
        if id.is_empty() {
            continue;
        }
        let list = if t.protected.contains(&id) {
            &mut out.protected
        } else if t.pages.contains(&id) {
            &mut out.hidden
        } else {
            &mut out.unknown
        };
        if !list.contains(&id) {
            list.push(id);
        }
    }
    out
}

/// The HiddenPages text in the effective policy, parsed. Empty when the name is not set.
pub fn hidden_pages_setting(policy: &EffectivePolicy) -> HiddenPagesParse {
    match policy.values.get(HIDDEN_PAGES).map(|entry| &entry.value) {
        Some(serde_json::Value::String(text)) => parse_hidden_pages(text),
        _ => HiddenPagesParse::default(),
    }
}

pub const HIDDEN_PAGES: &str = "HiddenPages";

/// Pages policy hides from this person. Mirrors `policyHiddenPanels` in src/lib/rolloutPolicy.ts:
/// the staff profile's pages while `restricted`, plus the one-page flags unless an administrator
/// session is active.
pub fn hidden_panels(policy: &EffectivePolicy, restricted: bool, admin_active: bool) -> Vec<String> {
    let t = table();
    let mut hidden: Vec<String> = Vec::new();
    let mut add = |id: &str| {
        if !hidden.iter().any(|h| h == id) {
            hidden.push(id.to_string());
        }
    };
    if restricted {
        t.staff_hidden.iter().for_each(|id| add(id));
    }
    if !admin_active {
        for (name, page) in &t.narrow_flags {
            if policy_flag(policy, name) == Some(true) {
                add(page);
            }
        }
        hidden_pages_setting(policy).hidden.iter().for_each(|id| add(id));
    }
    hidden
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_page_table_parses_and_is_self_consistent() {
        let t = table();
        for id in t.protected.iter().chain(&t.staff_hidden).chain(t.narrow_flags.values()) {
            assert!(t.pages.contains(id), "{id} is not a page");
        }
        assert!(t.protected.contains(&"dashboard".to_string()));
        assert!(t.protected.contains(&"system-identity".to_string()));
    }

    #[test]
    fn hidden_pages_text_is_trimmed_case_blind_and_sorted_into_hidden_unknown_and_protected() {
        let p = parse_hidden_pages(" Network , PRIVACY,tweaks,,network,dashboard, system-identity,nonsense ");
        assert_eq!(p.hidden, ["network", "privacy", "tweaks"]);
        assert_eq!(p.protected, ["dashboard", "system-identity"]);
        assert_eq!(p.unknown, ["nonsense"]);
        assert_eq!(parse_hidden_pages(""), HiddenPagesParse::default());
    }

    #[test]
    fn the_page_list_equals_the_panel_id_union_in_the_frontend() {
        let source = include_str!("../../../../src/types/panels.ts");
        let start = source.find("export type PanelId =").expect("PanelId union");
        let union = &source[start..start + source[start..].find(';').expect("end of union")];
        let mut ids: Vec<String> = union.split('"').skip(1).step_by(2).map(str::to_string).collect();
        ids.sort();
        let mut pages = table().pages.clone();
        pages.sort();
        assert_eq!(pages, ids);
    }

    #[test]
    fn the_fix_all_exclusions_match_the_catalogue_effects() {
        use crate::gpo_policy::model::{find_policy, Effect, FIX_ALL_EXCLUSIONS_PATH};
        assert_eq!(table().fix_all_exclusions.len(), 3);
        for (name, ids) in &table().fix_all_exclusions {
            let def = find_policy(name).unwrap_or_else(|| panic!("{name} is not a policy"));
            let required: Vec<&str> = def
                .effects
                .iter()
                .filter_map(|e| match e {
                    Effect::Require { path, items } if *path == FIX_ALL_EXCLUSIONS_PATH => Some(items.iter().copied()),
                    _ => None,
                })
                .flatten()
                .collect();
            let listed: Vec<&str> = ids.iter().map(String::as_str).collect();
            assert_eq!(required, listed, "{name}");
        }
    }

    #[test]
    fn the_narrow_flags_match_the_catalogue_effects() {
        // model.rs forces these names into app.permanentlyHiddenPanels; this table must agree.
        use crate::gpo_policy::model::{find_policy, Effect, HIDDEN_PANELS_PATH};
        for (name, page) in &table().narrow_flags {
            let def = find_policy(name).unwrap_or_else(|| panic!("{name} is not a policy"));
            assert!(
                def.effects.iter().any(|e| matches!(e, Effect::Require { path, items } if *path == HIDDEN_PANELS_PATH && items.contains(&page.as_str()))),
                "{name} does not require {page} in {HIDDEN_PANELS_PATH}"
            );
        }
    }
}
