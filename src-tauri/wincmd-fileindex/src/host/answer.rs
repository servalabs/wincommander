// SPDX-License-Identifier: AGPL-3.0-or-later
//! Turn a `HostQuery` into per-volume searches and one merged page.
use std::sync::Arc;

use super::state::Volume;
use super::{HostAnswer, HostKind, HostOrder, HostQuery};
use crate::query::{self, Clock, Kind, Order, Query};
use crate::FileHit;

/// Typed filters replace the same limit typed in the text, so a caller's own controls
/// always win over what a person happened to type.
fn query_for(request: &HostQuery) -> Result<Query, String> {
    let clock = Clock {
        now: request.now_unix.min(i64::MAX as u64) as i64,
        utc_offset: request.utc_offset_seconds,
    };
    let mut query = query::parse(&request.text, clock)?;
    if let Some(kind) = request.kind {
        query.kind = match kind {
            HostKind::Files => Kind::Files,
            HostKind::Folders => Kind::Folders,
        };
    }
    if !request.extensions.is_empty() {
        query.extensions = request
            .extensions
            .iter()
            .map(|e| e.to_lowercase())
            .collect();
    }
    // Size and date are each one limit with two ends: typing both ends of one and giving
    // one end as data must not mix.
    if request.min_size.is_some() || request.max_size.is_some() {
        (query.min_size, query.max_size) = (request.min_size, request.max_size);
    }
    if request.modified_from.is_some() || request.modified_before.is_some() {
        let clamp = |seconds: u64| seconds.min(u32::MAX as u64) as u32;
        query.modified_from = request.modified_from.map(clamp);
        query.modified_before = request.modified_before.map(clamp);
    }
    if request.scope_path.is_some() {
        query.scope.clone_from(&request.scope_path);
    }
    query.order = match request.order {
        HostOrder::Relevance => Order::Relevance,
        HostOrder::ModifiedDesc => Order::ModifiedDesc,
        HostOrder::SizeDesc => Order::SizeDesc,
    };
    query.excluded_folders = request.excluded_folders.clone();
    Ok(query)
}

pub(super) fn answer(volumes: &[Arc<Volume>], request: &HostQuery) -> HostAnswer {
    let covered: Vec<String> = volumes
        .iter()
        .map(|volume| format!("{}:", volume.live.drive()))
        .collect();
    let Ok(query) = query_for(request) else {
        return HostAnswer::Ready {
            hits: Vec::new(),
            has_more: false,
            volumes: covered,
        };
    };
    let (offset, limit) = (request.offset as usize, request.limit as usize);
    let wanted = offset.saturating_add(limit).saturating_add(1);
    let now = request.now_unix.min(u32::MAX as u64) as u32;

    // Rows are read through these guards after the merge, so each volume's table stays
    // fixed for the whole answer.
    let tables: Vec<_> = volumes.iter().map(|volume| volume.live.read()).collect();
    let mut merged: Vec<(usize, query::Hit)> = Vec::new();
    for (number, table) in tables.iter().enumerate() {
        let found = query::search(&table.index, &query, wanted, now);
        merged.extend(found.hits.into_iter().map(|hit| (number, hit)));
    }
    merged.sort_unstable_by_key(|(number, hit)| {
        let (key, row) = hit.sort_key(query.order);
        (key, *number, row)
    });
    let has_more = merged.len() > offset.saturating_add(limit);
    let hits = merged
        .into_iter()
        .skip(offset)
        .take(limit)
        .map(|(number, hit)| {
            let index = &tables[number].index;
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
    HostAnswer::Ready {
        hits,
        has_more,
        volumes: covered,
    }
}
