// SPDX-License-Identifier: AGPL-3.0-or-later
//! `search_files`: file-name search answered by the built-in index in the
//! service. It returns the `search_everything` response shape and keeps every
//! privacy guarantee of `everything_results.rs`: each row is checked against the
//! public-search policy, dropped rows are refilled from the next offset, and no
//! provider total is ever exposed.
use std::{future::Future, path::Path, time::Instant};

use serde_json::Value;
use wincmd_shared::file_index::{
    FileIndexFilters, FileIndexOrder, FileIndexSearchRequest, FileIndexSearchResponse,
    FileIndexStatus, FILE_INDEX_SEARCH_VERB,
};

use super::everything_results::{privacy_task, VisiblePages, FINAL_POLICY_BUDGET};
use super::{
    observe_search_volume, public_search_policy, search_policy_unchanged, validate_es_scope_path,
    EsResponse, EsResult, ObservedVolume, PublicSearchPolicy, ES_SEARCH_TIMEOUT,
};

#[path = "file_index_search_map.rs"]
mod map;

/// Exact strings: the UI matches them with `includes`.
const BUILDING: &str = "FILE_INDEX_BUILDING";
const UNAVAILABLE: &str = "FILE_INDEX_UNAVAILABLE";

type Inspect = fn(&Path) -> Option<ObservedVolume>;
type PolicyUnchanged = fn(&PublicSearchPolicy) -> bool;

#[tauri::command]
pub async fn search_files(
    query: String,
    max_results: Option<u32>,
    scope_path: Option<String>,
) -> Result<EsResponse, String> {
    // Same clamp as search_everything so a direct IPC call cannot ask for more.
    let limit = max_results.unwrap_or(200).clamp(50, 2_000);
    let scope = match scope_path {
        Some(raw) => Some(validate_es_scope_path(&raw)?),
        None => None,
    };
    let request = FileIndexSearchRequest {
        query: query.clone(),
        limit,
        offset: 0,
        utc_offset_seconds: map::local_utc_offset_seconds(),
        scope_path: scope.clone(),
        filters: FileIndexFilters::default(),
        order: FileIndexOrder::default(),
    };
    request.validate().map_err(str::to_string)?;

    let policy = tokio::task::spawn_blocking(move || {
        let mut policy = public_search_policy()?;
        if scope.as_deref().is_some_and(|path| {
            !policy.allows(Path::new(path), observe_search_volume)
        }) {
            return Err("Filename search is unavailable for this location. Use inside-file search for private volumes.".to_string());
        }
        Ok(policy)
    })
    .await
    .map_err(|_| "Search privacy check failed.".to_string())??;

    run_search(
        request,
        query,
        limit as usize,
        policy,
        observe_search_volume,
        search_policy_unchanged,
        |args| crate::svc_client::call(FILE_INDEX_SEARCH_VERB, args),
    )
    .await
}

/// `call` carries one request's JSON to the service and returns its raw reply;
/// tests replace it, so no pipe is needed.
async fn run_search<F, Fut>(
    base: FileIndexSearchRequest,
    query: String,
    limit: usize,
    mut policy: PublicSearchPolicy,
    inspect: Inspect,
    policy_unchanged: PolicyUnchanged,
    mut call: F,
) -> Result<EsResponse, String>
where
    F: FnMut(Value) -> Fut,
    Fut: Future<Output = Result<Value, String>>,
{
    base.validate().map_err(str::to_string)?;
    let mut pages = VisiblePages::new(limit);
    let first = fetch(&mut call, &base, 0, pages.page_size)
        .await
        .map_err(str::to_string)?;
    let deadline = Instant::now() + ES_SEARCH_TIMEOUT;
    let traversal_deadline = deadline - FINAL_POLICY_BUDGET;
    (pages, policy) = accept_page(traversal_deadline, pages, policy, first, inspect).await?;
    while pages.needs_page() {
        let Some(remaining) = traversal_deadline.checked_duration_since(Instant::now()) else {
            pages.provider_timed_out()?;
            break;
        };
        let next = tokio::time::timeout(
            remaining,
            fetch(&mut call, &base, pages.offset, pages.page_size),
        )
        .await;
        // After the first page any failure leaves a partial answer, not an error.
        let Ok(Ok(page)) = next else {
            pages.provider_timed_out()?;
            break;
        };
        (pages, policy) = accept_page(traversal_deadline, pages, policy, page, inspect).await?;
    }
    privacy_task(deadline, move || {
        pages.finish(query, policy_unchanged(&policy))
    })
    .await
}

async fn fetch<F, Fut>(
    call: &mut F,
    base: &FileIndexSearchRequest,
    offset: usize,
    page_size: usize,
) -> Result<FileIndexSearchResponse, &'static str>
where
    F: FnMut(Value) -> Fut,
    Fut: Future<Output = Result<Value, String>>,
{
    let mut request = base.clone();
    request.offset = u32::try_from(offset).map_err(|_| UNAVAILABLE)?;
    request.limit = u32::try_from(page_size).map_err(|_| UNAVAILABLE)?;
    let args = serde_json::to_value(&request).map_err(|_| UNAVAILABLE)?;
    // Transport detail may name a path or pipe; the UI only needs "unavailable".
    let reply = call(args).await.map_err(|_| UNAVAILABLE)?;
    let response: FileIndexSearchResponse =
        serde_json::from_value(reply).map_err(|_| UNAVAILABLE)?;
    match response.status {
        FileIndexStatus::Ready => Ok(response),
        FileIndexStatus::Building => Err(BUILDING),
        FileIndexStatus::Unavailable => Err(UNAVAILABLE),
    }
}

async fn accept_page(
    deadline: Instant,
    mut pages: VisiblePages,
    mut policy: PublicSearchPolicy,
    response: FileIndexSearchResponse,
    inspect: Inspect,
) -> Result<(VisiblePages, PublicSearchPolicy), String> {
    privacy_task(deadline, move || -> Result<_, String> {
        let has_more = response.has_more;
        // A misbehaving service cannot make one page larger than was asked for.
        let rows: Vec<EsResult> = response
            .hits
            .iter()
            .take(pages.page_size)
            .map(map::es_result_from_hit)
            .collect();
        pages.add_page(
            rows,
            |row| policy.allows(Path::new(&row.full_path), inspect),
            || Instant::now() < deadline,
        );
        // The service says when nothing follows; a full page alone proves nothing.
        if !has_more {
            pages.exhausted = true;
        }
        Ok((pages, policy))
    })
    .await
}

#[cfg(test)]
#[path = "file_index_search_tests.rs"]
mod tests;
