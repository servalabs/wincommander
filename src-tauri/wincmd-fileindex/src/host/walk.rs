// SPDX-License-Identifier: AGPL-3.0-or-later
//! The ranked hits a caller may see: the engine's order, minus every hit whose parent folder
//! the caller's gate does not confirm.
//!
//! The gate runs here, after the merge and before any page or "more" decision, so a hidden
//! name cannot show through a page boundary or the more-results flag. It is asked about a
//! parent folder only when a candidate in rank order needs it, and about each folder at
//! most once, so its work follows the page and not the number of matches.
//!
//! No table lock is held while the gate runs: a gate may wait on the disk, and a reader that
//! waits there would stall the journal writer and every other search on the volume. Each
//! round copies what it needs (the candidates' rows and their parent folders' paths) out
//! of the tables, releases them, and only then asks the gate. A table may be refreshed or
//! even rebuilt in between, which is why decisions are remembered by folder path, never by
//! row number.
use std::collections::HashMap;
use std::sync::Arc;

use super::state::Volume;
use crate::gate::{FolderGate, Verdict};
use crate::index::VolumeIndex;
use crate::query::{self, Hit, Query};
use crate::FileHit;

/// The most candidates looked at in one search (a deep page may need more: it needs
/// `offset + limit + 1`). A caller who can list almost nothing of a very broad query gets a
/// short (possibly empty) page, never an unbounded scan.
pub(super) const MAX_CANDIDATES: usize = 8192;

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

/// One ranked pass, copied out of the tables.
struct Round {
    /// Ranked hits with a live parent folder, and the index into `folders` of that parent.
    candidates: Vec<(FileHit, usize)>,
    /// Distinct parent folders as (volume number, full path).
    folders: Vec<(usize, String)>,
    /// A volume held more than it gave: deeper candidates may outrank the unseen ones.
    is_cut: bool,
}

fn join(folder: &str, name: &str) -> String {
    if folder.ends_with('\\') {
        format!("{folder}{name}")
    } else {
        format!("{folder}\\{name}")
    }
}

type FolderIds = HashMap<(usize, usize), Option<usize>>;

/// The id (index into `folders`) of the folder holding `row`, adding it on first sight.
/// `None` when the folder chain is broken: a deleted ancestor leaves no path to check.
fn folder_id(
    index: &VolumeIndex,
    number: usize,
    row: usize,
    ids: &mut FolderIds,
    folders: &mut Vec<(usize, String)>,
) -> Option<usize> {
    let parent = index.live_parent(row)?;
    *ids.entry((number, parent)).or_insert_with(|| {
        index.path_checked(parent).map(|path| {
            folders.push((number, path));
            folders.len() - 1
        })
    })
}

/// Holds every table's read lock for the duration of this call and no longer. A hit whose
/// folder chain is broken has no folder to check, so it is dropped here: it is hidden.
fn snapshot(volumes: &[Arc<Volume>], query: &Query, depth: usize, now: u32) -> Round {
    let tables: Vec<_> = volumes.iter().map(|volume| volume.live.read()).collect();
    let indexes: Vec<&VolumeIndex> = tables.iter().map(|table| &table.index).collect();
    let (merged, is_cut) = ranked(&indexes, query, depth, now);
    // Beyond `depth` entries a cut-off volume may hold hits that outrank the rest.
    let reach = if is_cut {
        merged.len().min(depth)
    } else {
        merged.len()
    };
    let mut ids = FolderIds::new();
    let mut folders: Vec<(usize, String)> = Vec::new();
    let mut candidates = Vec::new();
    for &(number, hit) in &merged[..reach] {
        let index = indexes[number];
        let row = hit.row as usize;
        let Some(id) = folder_id(index, number, row, &mut ids, &mut folders) else {
            continue;
        };
        candidates.push((
            FileHit {
                path: join(&folders[id].1, index.name(row)),
                name: index.name(row).to_owned(),
                size: index.size(row),
                modified: index.modified(row),
                is_directory: index.is_directory(row),
                score: hit.score,
            },
            id,
        ));
    }
    Round { candidates, folders, is_cut }
}

/// Up to `wanted` visible hits in rank order. Fewer come back only when everything that
/// matched was examined, when the candidate ceiling was reached, or when the gate stopped;
/// in the last two cases hits not yet decided are hidden, never shown unchecked.
///
/// A shortfall re-runs the query once, at the ceiling, and only while the gate still has
/// budget, so the number of full scans is at most two.
pub(super) fn visible_hits(
    volumes: &[Arc<Volume>],
    query: &Query,
    wanted: usize,
    now: u32,
    gate: &mut dyn FolderGate,
) -> Vec<FileHit> {
    let ceiling = MAX_CANDIDATES.max(wanted);
    // Decisions so far, per volume, by folder path.
    let mut memo: Vec<HashMap<String, bool>> = vec![HashMap::new(); volumes.len()];
    let mut depth = wanted;
    loop {
        let round = snapshot(volumes, query, depth, now);
        let mut visible = Vec::new();
        let mut is_stopped = false;
        for (shown, id) in round.candidates {
            let (number, folder) = &round.folders[id];
            let allowed = match memo[*number].get(folder) {
                Some(known) => *known,
                None => {
                    let allowed = match gate.check(folder) {
                        Verdict::Allow => true,
                        Verdict::Deny => false,
                        Verdict::Stop => {
                            is_stopped = true;
                            break;
                        }
                    };
                    memo[*number].insert(folder.clone(), allowed);
                    allowed
                }
            };
            if allowed {
                visible.push(shown);
                if visible.len() >= wanted {
                    break;
                }
            }
        }
        if visible.len() >= wanted
            || is_stopped
            || !round.is_cut
            || depth >= ceiling
            || !gate.has_budget()
        {
            return visible;
        }
        depth = ceiling;
    }
}

#[cfg(test)]
#[path = "walk_tests.rs"]
mod tests;
