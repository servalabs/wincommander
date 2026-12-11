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
    /// Fix All exclusions: policy name -> finding ids Fix All must skip.
    pub fix_all_exclusions: BTreeMap<String, Vec<String>>,
}

pub fn table() -> &'static PageTable {
    static TABLE: OnceLock<PageTable> = OnceLock::new();
    // The text is a compile-time constant checked by the tests below.
    TABLE.get_or_init(|| serde_json::from_str(PAGE_TABLE).expect("policyPages.json is valid"))
}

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
