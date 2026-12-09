// SPDX-License-Identifier: AGPL-3.0-or-later
//! The ranked hits a caller may see: the engine's order, minus every hit whose parent folder
//! the caller's gate does not confirm.
//!
//! The gate runs here, after the merge and before any page or "more" decision, so a hidden
//! name cannot show through a page boundary or the more-results flag. It is asked about a
//! parent folder only when a candidate in rank order needs it, and about each folder at
//! most once, so its work follows the page and not the number of matches.
use std::collections::HashMap;

use crate::gate::{FolderGate, Verdict};
use crate::index::VolumeIndex;
use crate::query::{self, Hit, Query};

/// The most candidates looked at in one search. A caller who can list almost nothing of a
/// very broad query gets a short (possibly empty) page, never an unbounded scan.
pub(super) const MAX_CANDIDATES: usize = 8192;
/// A shortfall re-runs the query this many times deeper.
const GROWTH: usize = 4;

/// The best merged hits, and whether any volume held more than it gave: past `depth`
/// entries the list may be missing hits that rank inside it.
fn ranked(
    indexes: &[&VolumeIndex],
    query: &Query,
    depth: usize,
    now: u32,
) -> (Vec<(usize, Hit)>, bool) {
    let mut merged: Vec<(usize, Hit)> = Vec::new();
    let mut is_cut = false;
    for (number, index) in indexes.iter().enumerate() {
        let found = query::search(index, query, depth, now);
        is_cut |= found.hits.len() >= depth;
        merged.extend(found.hits.into_iter().map(|hit| (number, hit)));
    }
    merged.sort_unstable_by_key(|(number, hit)| {
        let (key, row) = hit.sort_key(query.order);
        (key, *number, row)
    });
    (merged, is_cut)
}

/// `None` means stop: the gate has no budget left.
fn decide(
    indexes: &[&VolumeIndex],
    memo: &mut HashMap<(usize, usize), bool>,
    gate: &mut dyn FolderGate,
    number: usize,
    row: usize,
) -> Option<bool> {
    let index = indexes[number];
    // An entry whose folder chain is broken has no folder to check, so it is hidden.
    let Some(parent) = index.live_parent(row) else {
        return Some(false);
    };
    if let Some(known) = memo.get(&(number, parent)) {
        return Some(*known);
    }
    let allowed = match index.path_checked(parent) {
        None => false,
        Some(folder) => match gate.check(&folder) {
            Verdict::Allow => true,
            Verdict::Deny => false,
            Verdict::Stop => return None,
        },
    };
    memo.insert((number, parent), allowed);
    Some(allowed)
}

/// Up to `wanted` visible hits in rank order. Fewer come back only when everything that
/// matched was examined, when the candidate ceiling was reached, or when the gate stopped;
/// in the last two cases hits not yet decided are hidden, never shown unchecked.
pub(super) fn visible_hits(
    indexes: &[&VolumeIndex],
    query: &Query,
    wanted: usize,
    now: u32,
    gate: &mut dyn FolderGate,
) -> Vec<(usize, Hit)> {
    let ceiling = MAX_CANDIDATES.max(wanted);
    let mut memo = HashMap::new();
    let mut depth = wanted;
    loop {
        let (merged, is_cut) = ranked(indexes, query, depth, now);
        // Beyond `depth` entries a cut-off volume may hold hits that outrank the rest.
        let reach = if is_cut {
            merged.len().min(depth)
        } else {
            merged.len()
        };
        let mut visible = Vec::new();
        let mut is_stopped = false;
        for &(number, hit) in &merged[..reach] {
            match decide(indexes, &mut memo, gate, number, hit.row as usize) {
                Some(true) => visible.push((number, hit)),
                Some(false) => {}
                None => {
                    is_stopped = true;
                    break;
                }
            }
            if visible.len() >= wanted {
                break;
            }
        }
        if visible.len() >= wanted || is_stopped || !is_cut || depth >= ceiling {
            return visible;
        }
        depth = depth.saturating_mul(GROWTH).min(ceiling);
    }
}
