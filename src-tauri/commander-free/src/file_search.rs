// SPDX-License-Identifier: AGPL-3.0-or-later
//! Route ordinary and private content search into separate storage lifetimes.
#[cfg(all(windows, feature = "experimental-encrypted-search"))]
pub(crate) mod runtime_fence;
#[cfg(all(windows, feature = "experimental-encrypted-search"))]
pub(crate) use runtime_fence::install_runtime_fence;
mod budget;
mod defaults;
mod global;
mod locks;
mod privacy;
mod private_index;
mod private_jobs;
mod status;

use crate::settings::{read_settings, AppSettings, FileSearchSettings};
use defaults::ensure_initialized;
use locks::IndexReplacementLock;
use std::path::PathBuf;
use std::sync::{Mutex, OnceLock};
use wincmd_search::types::{Chunk, ContentHit, ContentQuery, IndexConfig, IndexStatus};

pub fn fts_index_dir() -> Result<PathBuf, String> {
    Ok(crate::paths::user_data_dir()?
        .join("file-search")
        .join("fts"))
}

pub(crate) fn decoy_skip_paths() -> Vec<PathBuf> {
    crate::file_monitor::enrolled_decoy_paths()
}

fn prepare(initialize: bool) -> Result<(AppSettings, privacy::SearchPlan), String> {
    static PREPARE: OnceLock<Mutex<()>> = OnceLock::new();
    let _lock = PREPARE
        .get_or_init(|| Mutex::new(()))
        .lock()
        .map_err(|_| "Search policy is unavailable.")?;
    let mut settings = read_settings()?;
    if initialize {
        settings = ensure_initialized(settings)?;
    }
    privacy::enroll(&mut settings)?;
    budget::apply_settings(&settings.app.file_search);
    let plan = privacy::plan(&settings.app.file_search)?;
    global::publish_scope(
        &fts_index_dir()?,
        &plan.ordinary,
        &settings.app.file_search.exclusions,
        &plan.protected,
    )?;
    Ok((settings, plan))
}

fn build_index_config(fs: &FileSearchSettings, roots: Vec<PathBuf>) -> Result<IndexConfig, String> {
    let mut exclusions = fs.exclusions.clone();
    exclusions.push(".wincommander".into());
    Ok(IndexConfig {
        roots: defaults::prioritise_roots(roots),
        exclusions,
        skip_paths: decoy_skip_paths(),
        max_file_bytes: 50 * 1024 * 1024,
        index_dir: fts_index_dir()?,
    })
}

fn build_content_query(
    terms: String,
    roots: Vec<PathBuf>,
    limit: Option<usize>,
    offset: Option<usize>,
    keyword_only: Option<bool>,
) -> ContentQuery {
    ContentQuery {
        terms,
        roots,
        limit: limit.unwrap_or(50).min(12_000),
        offset: offset.unwrap_or(0).min(10_000),
        keyword_only: keyword_only.unwrap_or(true),
    }
}

fn validate_content_scope_path(scope: &str) -> Result<String, String> {
    let trimmed = scope.trim();
    if trimmed.is_empty() {
        return Err("Search folder is empty.".into());
    }
    if trimmed.chars().any(char::is_control) {
        return Err("Search folder contains control characters.".into());
    }
    Ok(trimmed.to_string())
}

fn resolve_content_roots(
    scope: Option<String>,
    roots: Vec<PathBuf>,
) -> Result<Vec<PathBuf>, String> {
    let scope = scope.map(|s| validate_content_scope_path(&s)).transpose()?;
    Ok(privacy::scope_roots(scope.as_deref(), &roots))
}

fn unchanged(generation: &str) -> Result<(), String> {
    let (_, current) = prepare(false)?;
    if current.generation != generation {
        return Err("Search volumes changed; retry the search.".into());
    }
    Ok(())
}

/// Start the ordinary index and private-volume refresh jobs without making a
/// search request. This is shared by startup and the status command so the
/// first crawl and filesystem watchers are ready before either search surface
/// is opened.
fn ensure_indexing_started() -> Result<(AppSettings, privacy::SearchPlan), String> {
    let _replacement_lock = IndexReplacementLock::acquire()?;
    let (settings, plan) = prepare(true)?;
    let fs = &settings.app.file_search;
    global::with_engine(
        build_index_config(fs, plan.ordinary.clone())?,
        &plan.protected,
        |_| Ok(()),
    )?;
    private_jobs::refresh(&plan, &settings.device_id, &fs.exclusions, false);
    Ok((settings, plan))
}

/// Queue indexing after the native application has opened. The worker only
/// starts the existing background crawl/watchers; it never delays setup or the
/// first window paint.
pub(crate) fn start_background_indexing() {
    if let Err(error) = std::thread::Builder::new()
        .name("wc-content-index-start".into())
        .spawn(|| {
            if let Err(error) = ensure_indexing_started() {
                crate::log_message(
                    "warn",
                    &format!("[FileSearch] background index start failed: {error}"),
                );
                #[cfg(all(windows, feature = "experimental-encrypted-search"))]
                notify_search_protection_pending();
            }
        })
    {
        crate::log_message(
            "warn",
            &format!("[FileSearch] could not start background index: {error}"),
        );
        #[cfg(all(windows, feature = "experimental-encrypted-search"))]
        notify_search_protection_pending();
    }
}

#[cfg(all(windows, feature = "experimental-encrypted-search"))]
fn notify_search_protection_pending() {
    static WARNED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
    if WARNED.swap(true, std::sync::atomic::Ordering::AcqRel) { return; }
    // Never wait for a modal while holding search/replacement locks.
    if std::thread::Builder::new().name("wc-search-protection-warning".into()).spawn(|| {
        use windows_sys::Win32::UI::WindowsAndMessaging::{MessageBoxW, MB_ICONWARNING, MB_OK};
        let title: Vec<u16> = "WinCommander search data\0".encode_utf16().collect();
        let message: Vec<u16> = "Search data protection could not finish. Older search data may still be on this PC. Open Search Files for status and try restarting WinCommander.\0".encode_utf16().collect();
        let result = unsafe { MessageBoxW(std::ptr::null_mut(), message.as_ptr(), title.as_ptr(), MB_OK | MB_ICONWARNING) };
        if result == 0 { WARNED.store(false, std::sync::atomic::Ordering::Release); }
    }).is_err() { WARNED.store(false, std::sync::atomic::Ordering::Release); }
}

#[tauri::command]
pub async fn search_content(
    terms: String,
    limit: Option<usize>,
    offset: Option<usize>,
    keyword_only: Option<bool>,
    scope_path: Option<String>,
) -> Result<Vec<ContentHit>, String> {
    tokio::task::spawn_blocking(move || {
        let (settings, plan) = prepare(true)?;
        let fs = &settings.app.file_search;
        let limit = limit.unwrap_or(50).min(2_000);
        let offset = offset.unwrap_or(0).min(10_000);
        let mut hits = Vec::new();
        let roots = resolve_content_roots(scope_path.clone(), plan.ordinary.clone())?;
        if !roots.is_empty() {
            let query = build_content_query(
                terms.clone(),
                roots,
                Some(limit + offset),
                Some(0),
                keyword_only,
            );
            hits = global::with_engine(
                build_index_config(fs, plan.ordinary.clone())?,
                &plan.protected,
                |engine| engine.search_restricted(&query).map_err(|e| e.to_string()),
            )?;
        }
        for shard in &plan.private {
            let roots = resolve_content_roots(scope_path.clone(), shard.roots.clone())?;
            if roots.is_empty() {
                continue;
            }
            let query = build_content_query(
                terms.clone(),
                roots,
                Some(limit + offset),
                Some(0),
                keyword_only,
            );
            hits.extend(private_index::search(
                shard,
                &settings.device_id,
                &fs.exclusions,
                &query,
            )?);
        }
        private_jobs::refresh(&plan, &settings.device_id, &fs.exclusions, false);
        unchanged(&plan.generation)?;
        hits.sort_by(|a, b| b.score.total_cmp(&a.score).then(a.path.cmp(&b.path)));
        let mut seen = std::collections::HashSet::new();
        hits.retain(|h| seen.insert(h.path.to_lowercase()));
        Ok(hits.into_iter().skip(offset).take(limit).collect())
    })
    .await
    .map_err(|_| "Content search worker failed.".to_string())?
}

#[tauri::command]
pub async fn content_index_status() -> Result<IndexStatus, String> {
    let result = tokio::task::spawn_blocking(move || {
        let (settings, plan) = ensure_indexing_started()?;
        let fs = &settings.app.file_search;
        let mut status = global::with_engine(
            build_index_config(fs, plan.ordinary.clone())?,
            &plan.protected,
            |engine| Ok(engine.status()),
        )?;
        #[cfg(all(windows, feature = "experimental-encrypted-search"))]
        if let Some(message) = global::automatic_cleanup_message() {
            status.last_error = Some(combine_cleanup_notice(status.last_error.take(), message));
        }
        let ordinary_bytes = status.index_size_bytes;
        for shard in &plan.private {
            let (state, message, count) = private_jobs::state(shard);
            status.indexed_docs += count;
            status.is_indexing |= state == "indexing";
            status.index_size_bytes += budget::private_size(&shard.volume.identity);
            if state == "unavailable" && status.last_error.is_none() {
                status.last_error = Some(message.into());
            }
        }
        status.max_index_bytes = budget::cap();
        let state = budget::combined_state(ordinary_bytes, status.budget_state);
        if budget::ack_should_clear(state) {
            // Room again: the next time the index fills up the user is asked again.
            budget::forget_ack();
            let _ = crate::settings::patch_settings(serde_json::json!({"app": {"fileSearch": {"indexCapAckBytes": 0}}}));
        }
        status.budget_state = budget::presented_state(state);
        Ok(status)
    })
    .await
    .unwrap_or_else(|_| Err("Index status worker failed.".to_string()));
    #[cfg(all(windows, feature = "experimental-encrypted-search"))]
    return result.map_err(|error| if error == "SEARCH_INTERRUPTED_CANDIDATE" { error } else { "SEARCH_PROTECTION_PENDING".to_string() });
    #[cfg(not(all(windows, feature = "experimental-encrypted-search")))]
    result
}

#[cfg(all(windows, feature = "experimental-encrypted-search"))]
fn combine_cleanup_notice(existing: Option<String>, notice: String) -> String {
    match existing {
        Some(existing) if !existing.starts_with("Extraction error:") => format!("{notice} {existing}"),
        _ => notice,
    }
}

#[cfg(all(test, windows, feature = "experimental-encrypted-search"))]
#[test]
fn cleanup_notice_stays_visible_without_leaking_extraction_error() {
    let message = combine_cleanup_notice(Some("Extraction error: C:\\private\\file.txt".into()), "Old search data remains.".into());
    assert_eq!(message, "Old search data remains.");
    assert_eq!(combine_cleanup_notice(Some("Index unavailable.".into()), "Old search data remains.".into()), "Old search data remains. Index unavailable.");
}

#[tauri::command]
pub async fn content_privacy_status() -> Result<status::PrivacyStatus, String> {
    tokio::task::spawn_blocking(status::snapshot)
        .await
        .map_err(|_| "Search privacy status failed.".to_string())?
}

#[tauri::command]
pub async fn content_index_configure(
    roots: Vec<PathBuf>,
    exclusions: Vec<String>,
) -> Result<(), String> {
    tokio::task::spawn_blocking(move || {
        let _replacement_lock = IndexReplacementLock::acquire()?;
        wincmd_search::crawler::build_globset(&exclusions).map_err(|e| e.to_string())?;
        if roots.len() > 64 || exclusions.len() > 256 {
            return Err("Too many indexed folders or exclusions.".into());
        }
        for root in &roots {
            if !root.is_absolute() {
                return Err("Indexed folders must use absolute paths.".into());
            }
        }
        private_jobs::cancel_all();
        global::stop()?;
        crate::settings::patch_settings(serde_json::json!({"app": {"fileSearch": {
            "roots": roots, "exclusions": exclusions, "initialized": true
        }}}))?;
        let (settings, plan) = prepare(false)?;
        let fs = &settings.app.file_search;
        global::with_engine(
            build_index_config(fs, plan.ordinary.clone())?,
            &plan.protected,
            |_| Ok(()),
        )?;
        private_jobs::refresh(&plan, &settings.device_id, &fs.exclusions, true);
        Ok(())
    })
    .await
    .map_err(|_| "Index configuration worker failed.".to_string())?
}

#[tauri::command]
pub async fn content_rescan() -> Result<(), String> {
    tokio::task::spawn_blocking(move || {
        let _replacement_lock = IndexReplacementLock::acquire()?;
        global::stop()?;
        let (settings, plan) = prepare(true)?;
        let fs = &settings.app.file_search;
        global::with_engine(
            build_index_config(fs, plan.ordinary.clone())?,
            &plan.protected,
            |_| Ok(()),
        )?;
        private_jobs::refresh(&plan, &settings.device_id, &fs.exclusions, true);
        Ok(())
    })
    .await
    .map_err(|_| "Index rescan worker failed.".to_string())?
}

#[tauri::command]
pub async fn content_reindex() -> Result<(), String> {
    tokio::task::spawn_blocking(move || {
        let _replacement_lock = IndexReplacementLock::acquire()?;
        private_jobs::cancel_all();
        global::stop()?;
        let (settings, plan) = prepare(true)?;
        let dir = fts_index_dir()?;
        global::remove(&dir)?;
        for shard in &plan.private {
            private_index::rebuild(shard, &settings.device_id)?;
        }
        let fs = &settings.app.file_search;
        global::with_engine(
            build_index_config(fs, plan.ordinary.clone())?,
            &plan.protected,
            |_| Ok(()),
        )?;
        private_jobs::refresh(&plan, &settings.device_id, &fs.exclusions, true);
        Ok(())
    })
    .await
    .map_err(|_| "Index rebuild worker failed.".to_string())?
}

/// Explicitly preserve an interrupted encrypted-search candidate before retry.
#[tauri::command]
pub async fn content_recover_interrupted_cache() -> Result<String, String> {
    #[cfg(all(windows, feature = "experimental-encrypted-search"))]
    {
        let pro = crate::sidecar::quiesce_idle_pro_for_search().await?;
        let service = crate::svc_client::experimental_search_service_capability().await?;
        tokio::task::spawn_blocking(move || {
            let _pro = pro;
            let _replacement_lock = IndexReplacementLock::acquire()?;
            global::preserve_interrupted_candidate(&service)?;
            Ok("Interrupted search data was preserved. Open search to rebuild its protected index.".to_string())
        }).await.map_err(|_| "Search recovery worker failed.".to_string())?
    }
    #[cfg(not(all(windows, feature = "experimental-encrypted-search")))]
    { Err("Search recovery is not available in this version.".into()) }
}

/// Explicit opt-in, feature-gated maintenance. The result reports retained
/// plaintext backups separately; deletion is not secure erasure on SSDs.
#[tauri::command]
pub async fn content_cleanup_old_cache() -> Result<String, String> {
    #[cfg(all(windows, feature = "experimental-encrypted-search"))]
    {
        let _pro = crate::sidecar::quiesce_idle_pro_for_search().await?;
        tokio::task::spawn_blocking(move || {
            let _pro = _pro; // Hold until cleanup finishes even if the caller is cancelled.
            let _replacement_lock = IndexReplacementLock::acquire()?;
            let (settings, plan) = prepare(false)?;
            let config = build_index_config(&settings.app.file_search, plan.ordinary)?;
            let (removed, backups) = global::cleanup_legacy(&config, &plan.protected)?;
            Ok(format!("Removed {removed} old search-cache files. {backups} retained search backup folders were found in WinCommander search storage. Search will reopen and reconcile on the next request. Deletion does not guarantee secure erasure from SSDs or backups."))
        }).await.map_err(|_| "Search cleanup worker failed.".to_string())?
    }
    #[cfg(not(all(windows, feature = "experimental-encrypted-search")))]
    { Err("Search cleanup is not available in this version.".into()) }
}

#[tauri::command]
pub async fn content_get_doc(doc_id: String) -> Result<Vec<Chunk>, String> {
    tokio::task::spawn_blocking(move || {
        let id: u64 = doc_id.parse().map_err(|_| "Invalid document identity.")?;
        let (settings, plan) = prepare(false)?;
        let fs = &settings.app.file_search;
        let mut chunks = Vec::new();
        if !plan.ordinary.is_empty() {
            chunks = global::with_engine(
                build_index_config(fs, plan.ordinary.clone())?,
                &plan.protected,
                |engine| engine.get_chunks_restricted(id).map_err(|e| e.to_string()),
            )?;
        }
        if chunks.is_empty() {
            for shard in &plan.private {
                chunks = private_index::chunks(shard, &settings.device_id, &fs.exclusions, id)?;
                if !chunks.is_empty() {
                    break;
                }
            }
        }
        unchanged(&plan.generation)?;
        Ok(chunks)
    })
    .await
    .map_err(|_| "Content preview worker failed.".to_string())?
}

pub(crate) fn protected_search_policy() -> Result<(Vec<PathBuf>, String), String> {
    let (_, plan) = prepare(false)?;
    Ok((plan.protected, plan.generation))
}

#[cfg(test)]
include!("file_search/tests.rs");
