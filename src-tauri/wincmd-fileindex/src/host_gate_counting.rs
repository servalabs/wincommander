// SPDX-License-Identifier: AGPL-3.0-or-later
//! A folder gate that answers from a deny list and records every folder it was asked about.
use super::*;
use crate::gate::{FolderGate, Verdict};

/// Answers from a deny list and records every folder it was asked about.
pub(super) struct Counting<'a> {
    pub(super) denied: Vec<String>,
    pub(super) asked: Vec<String>,
    pub(super) stop_after: Option<usize>,
    /// When set, only this folder is allowed (whatever `denied` says).
    pub(super) only_allowed: Option<String>,
    /// For each check: were the tables free for a writer while the gate ran?
    pub(super) tables_free: Option<&'a FileIndexHost>,
    pub(super) free_during: Vec<bool>,
    /// What `has_budget` answers.
    pub(super) budget_left: bool,
}

impl Counting<'_> {
    pub(super) fn denying(denied: &[&str]) -> Self {
        Self {
            denied: denied.iter().map(|d| (*d).to_owned()).collect(),
            asked: Vec::new(),
            stop_after: None,
            only_allowed: None,
            tables_free: None,
            free_during: Vec::new(),
            budget_left: true,
        }
    }

    pub(super) fn allowing_only(folder: &str) -> Self {
        let mut gate = Self::denying(&[]);
        gate.only_allowed = Some(folder.to_owned());
        gate
    }
}

impl FolderGate for Counting<'_> {
    fn check(&mut self, folder: &str) -> Verdict {
        if self.stop_after.is_some_and(|n| self.asked.len() >= n) {
            return Verdict::Stop;
        }
        self.asked.push(folder.to_owned());
        if let Some(host) = self.tables_free {
            self.free_during.push(host.tables_are_free());
        }
        if let Some(only) = &self.only_allowed {
            return if only.eq_ignore_ascii_case(folder) {
                Verdict::Allow
            } else {
                Verdict::Deny
            };
        }
        if self.denied.iter().any(|d| d.eq_ignore_ascii_case(folder)) {
            Verdict::Deny
        } else {
            Verdict::Allow
        }
    }

    fn has_budget(&mut self) -> bool {
        self.budget_left
    }
}
