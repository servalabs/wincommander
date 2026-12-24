// SPDX-License-Identifier: AGPL-3.0-or-later
//! Wire <-> engine mapping. Pure, so every field is covered by tests.
use wincmd_fileindex::{FileHit, HostAnswer, HostKind, HostOrder, HostQuery};
use wincmd_shared::file_index::{
    FileIndexHit, FileIndexKind, FileIndexOrder, FileIndexSearchRequest, FileIndexSearchResponse,
    FileIndexStatus,
};

pub(super) fn host_query(
    request: &FileIndexSearchRequest,
    excluded_folders: Vec<String>,
    now_unix: u64,
) -> HostQuery {
    let filters = &request.filters;
    HostQuery {
        text: request.query.clone(),
        limit: request.limit,
        offset: request.offset,
        utc_offset_seconds: request.utc_offset_seconds,
        scope_path: request.scope_path.clone(),
        kind: filters.kind.map(|kind| match kind {
            FileIndexKind::Files => HostKind::Files,
            FileIndexKind::Folders => HostKind::Folders,
        }),
        extensions: filters.extensions.clone(),
        min_size: filters.min_size,
        max_size: filters.max_size,
        modified_from: filters.modified_from,
        modified_before: filters.modified_before,
        order: match request.order {
            FileIndexOrder::Relevance => HostOrder::Relevance,
            FileIndexOrder::ModifiedDesc => HostOrder::ModifiedDesc,
            FileIndexOrder::SizeDesc => HostOrder::SizeDesc,
        },
        excluded_folders,
        now_unix,
    }
}

fn wire_hit(hit: FileHit) -> FileIndexHit {
    FileIndexHit {
        path: hit.path,
        name: hit.name,
        size: hit.size,
        modified_unix: u64::from(hit.modified),
        is_directory: hit.is_directory,
    }
}

/// The score is an engine detail and no count of matches is ever added: a count taken
/// before the caller's own privacy filters would reveal what they hide.
pub(super) fn wire_response(answer: HostAnswer) -> FileIndexSearchResponse {
    match answer {
        HostAnswer::Ready { hits, has_more, volumes } => FileIndexSearchResponse {
            status: FileIndexStatus::Ready,
            hits: hits.into_iter().map(wire_hit).collect(),
            has_more,
            volumes,
        },
        HostAnswer::Building => FileIndexSearchResponse::without_hits(FileIndexStatus::Building),
        HostAnswer::Unavailable => {
            FileIndexSearchResponse::without_hits(FileIndexStatus::Unavailable)
        }
    }
}
