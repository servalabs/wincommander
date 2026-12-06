// SPDX-License-Identifier: AGPL-3.0-or-later
//! File name search over whole volumes.
//!
//! A volume's file table is read once into a compact in-memory table
//! ([`VolumeIndex`]); a query is a parallel scan of that table, ranked.
mod build;
mod index;
pub mod ntfs;
mod prior;
pub mod query;

pub use build::build;
pub use index::VolumeIndex;

/// One result, ready to show.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileHit {
    pub path: String,
    pub name: String,
    pub size: u64,
    /// Seconds since 1970, UTC.
    pub modified: u32,
    pub is_directory: bool,
    pub score: i32,
}

#[derive(Debug, Default)]
pub struct SearchResult {
    /// Every match across all volumes, not just the ones returned.
    pub total: u64,
    pub hits: Vec<FileHit>,
}

/// Search every volume and merge the best `limit` results.
pub fn search_volumes(
    volumes: &[VolumeIndex],
    query: &query::Query,
    limit: usize,
    now: u32,
) -> SearchResult {
    let mut total = 0;
    let mut merged: Vec<(usize, query::Hit)> = Vec::new();
    for (volume, index) in volumes.iter().enumerate() {
        let found = query::search(index, query, limit, now);
        total += found.total;
        merged.extend(found.hits.into_iter().map(|hit| (volume, hit)));
    }
    merged.sort_by_key(|(volume, hit)| {
        (
            std::cmp::Reverse(hit.score),
            std::cmp::Reverse(hit.tie),
            *volume,
            hit.row,
        )
    });
    merged.truncate(limit);
    let hits = merged
        .into_iter()
        .map(|(volume, hit)| {
            let index = &volumes[volume];
            let row = hit.row as usize;
            FileHit {
                path: index.path(row),
                name: index.name(row).to_owned(),
                size: index.size(row),
                modified: index.modified(row),
                is_directory: index.is_directory(row),
                score: hit.score,
            }
        })
        .collect();
    SearchResult { total, hits }
}
