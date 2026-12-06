// SPDX-License-Identifier: AGPL-3.0-or-later
//! Bounded, synchronous reconciliation for indexes opened only during a mount operation.

use std::{
    collections::{HashMap, HashSet},
    path::{Path, PathBuf},
    sync::atomic::{AtomicBool, Ordering},
};
use tantivy::{schema::Value, DocAddress, TantivyDocument};

use crate::{
    crawler::doc_id_for,
    error::{Result, SearchError},
    extract::extract_text,
    restricted::safe_path,
    types::{DocId, DocProps, FileMeta},
    SearchEngine,
};

#[derive(Debug, Default, Clone)]
pub struct ReconcileReport {
    pub visited: u64,
    pub updated: u64,
    pub removed: u64,
    pub indexed_docs: u64,
    /// False on cancellation or when the changed-document budget was consumed.
    pub complete: bool,
}

pub(crate) fn revision_ns(path: &Path) -> std::io::Result<u64> {
    Ok(std::fs::metadata(path)?
        .modified()?
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos()
        .min(u64::MAX as u128) as u64)
}

// An unobservable existing path is not evidence that it was deleted.
#[cfg(any(test, all(windows, feature = "experimental-encrypted-search")))]
fn confirmed_missing(path: &Path) -> bool {
    matches!(std::fs::symlink_metadata(path), Err(error) if error.kind() == std::io::ErrorKind::NotFound)
}
// These configuration rules are independent of filesystem accessibility.
#[cfg(any(test, all(windows, feature = "experimental-encrypted-search")))]
fn explicitly_out_of_scope(path: &Path, config: &crate::types::IndexConfig, exclusions: &globset::GlobSet) -> bool {
    config.roots.is_empty()
        || !crate::index::path_in_roots(&path.to_string_lossy(), &config.roots)
        || crate::crawler::path_is_skipped(path, &config.skip_paths)
        || crate::index::path_in_roots(&path.to_string_lossy(), std::slice::from_ref(&config.index_dir))
        || path.components().any(|part| exclusions.is_match(part.as_os_str()))
}
struct StoredFile {
    id: DocId,
    path: PathBuf,
    size: u64,
    revision_ns: u64,
}

/// What a reconciliation pass is for. The mount-time (strict) pass indexes
/// unsupported files by name and works in short slices; the ordinary pass
/// matches the old crawl (unsupported or oversized files are not indexed), runs
/// to completion and commits on a timer so a long first build keeps its progress.
#[derive(Clone, Copy)]
pub(crate) struct ReconcileMode {
    ordinary: bool,
}
impl ReconcileMode {
    pub(crate) const STRICT: Self = Self { ordinary: false };
    pub(crate) const ORDINARY: Self = Self { ordinary: true };
}
const ORDINARY_COMMIT_INTERVAL: std::time::Duration = std::time::Duration::from_secs(30);

impl SearchEngine {
    /// Ordinary-index start: skip unchanged files, extract the rest, sweep
    /// deletions. Blocks until done or `stop`; waits while another instance owns the writer.
    pub(crate) fn run_ordinary_reconcile(&self, stop: &AtomicBool, status: &std::sync::Mutex<crate::types::IndexStatus>) {
        while !stop.load(Ordering::Relaxed) {
            match self.reconcile_with(stop, usize::MAX, ReconcileMode::ORDINARY) {
                Ok(report) => {
                    let mut state = status.lock().unwrap();
                    state.indexed_docs = report.indexed_docs;
                    if state.last_error.as_deref() == Some(crate::WRITER_WAIT_MESSAGE) {
                        state.last_error = None;
                    }
                    return;
                }
                Err(SearchError::Index(tantivy::TantivyError::LockFailure(
                    tantivy::directory::error::LockError::LockBusy, _,
                ))) => {
                    status.lock().unwrap().last_error = Some(crate::WRITER_WAIT_MESSAGE.into());
                    std::thread::sleep(std::time::Duration::from_millis(200));
                }
                Err(error) => {
                    status.lock().unwrap().last_error = Some(error.to_string());
                    return;
                }
            }
        }
    }

    fn stored_files(&self) -> Result<Vec<StoredFile>> {
        let reader = self.ci.index_reader()?;
        let searcher = reader.searcher();
        let mut files = Vec::new();
        for (segment_ord, segment) in searcher.segment_readers().iter().enumerate() {
            for doc_id in segment.doc_ids_alive() {
                let doc: TantivyDocument =
                    searcher.doc(DocAddress::new(segment_ord as u32, doc_id))?;
                let number = |field| doc.get_first(field).and_then(|v| v.as_u64()).unwrap_or(0);
                files.push(StoredFile {
                    id: number(self.ci.f_doc_id),
                    path: PathBuf::from(
                        doc.get_first(self.ci.f_path)
                            .and_then(|v| v.as_str())
                            .unwrap_or(""),
                    ),
                    size: number(self.ci.f_size),
                    revision_ns: number(self.ci.f_revision_ns),
                });
            }
        }
        Ok(files)
    }

    /// Total committed document count, including unsupported files indexed by name.
    pub fn indexed_document_count(&self) -> Result<u64> {
        Ok(self.ci.index_reader()?.searcher().num_docs())
    }

    /// Reconcile up to `max_files` changed files; unchanged files don't consume the budget.
    /// Repeated calls therefore make progress without an off-volume checkpoint. Cancellation
    /// is checked between filesystem entries and extractions, not within a document parser.
    /// After progress, yield between entries once the batch exceeds 500 ms. Scanning
    /// unchanged entries and a single parser call may exceed that soft time budget.
    /// Deletions apply only after every root was fully scanned and remains accessible.
    pub fn reconcile_sync(&self, cancel: &AtomicBool, max_files: usize) -> Result<ReconcileReport> {
        self.reconcile_with(cancel, max_files, ReconcileMode::STRICT)
    }

    pub(crate) fn reconcile_with(&self, cancel: &AtomicBool, max_files: usize, mode: ReconcileMode) -> Result<ReconcileReport> {
        let ordinary = mode.ordinary;
        #[cfg(all(windows, feature = "experimental-encrypted-search"))]
        if self.experimental_fresh {
            return Err(crate::error::SearchError::Config("strict candidate rebuild required".into()));
        }
        #[cfg(all(windows, feature = "experimental-encrypted-search"))]
        self.experimental_verified.store(false, Ordering::Release);
        let mut report = ReconcileReport::default();
        if max_files == 0 || cancel.load(Ordering::Relaxed) {
            report.indexed_docs = self.indexed_document_count()?;
            return Ok(report);
        }
        for root in &self.config.roots {
            if !safe_path(root) || !root.is_dir() || !(self.path_policy)(root) {
                return Err(SearchError::Config(
                    "index root is unavailable or disallowed".into(),
                ));
            }
        }
        let existing = self.stored_files()?;
        let by_id: HashMap<_, _> = existing.iter().map(|f| (f.id, f)).collect();
        let mut seen = HashSet::new();
        let mut directories = self.config.roots.clone();
        let mut writer = self.ci.writer()?;
        let mut complete = true;
        // `aborted`: the scan stopped early. `vetoed`: the walk could not be trusted.
        // Either forbids deletions; a single unreadable folder only protects its own files.
        let mut aborted = false;
        let mut vetoed = false;
        let mut unscanned: Vec<PathBuf> = Vec::new();
        let started = std::time::Instant::now();
        let mut last_commit = started;
        #[cfg(all(windows, feature = "experimental-encrypted-search"))]
        let unbounded_initial_scan = self.experimental_id.is_some() && max_files == usize::MAX;
        #[cfg(not(all(windows, feature = "experimental-encrypted-search")))]
        let unbounded_initial_scan = false;
        'scan: while let Some(directory) = directories.pop() {
            if cancel.load(Ordering::Relaxed) {
                complete = false;
                aborted = true;
                break;
            }
            let entries = match std::fs::read_dir(&directory) {
                Ok(entries) => entries,
                Err(error) if self.config.roots.contains(&directory) => return Err(error.into()),
                Err(_) => {
                    complete = false;
                    unscanned.push(directory);
                    continue;
                }
            };
            for entry in entries {
                if cancel.load(Ordering::Relaxed)
                    || (!ordinary && !unbounded_initial_scan && report.updated > 0
                        && started.elapsed() >= std::time::Duration::from_millis(500))
                {
                    complete = false;
                    aborted = true;
                    break 'scan;
                }
                if ordinary && report.updated > 0 && last_commit.elapsed() >= ORDINARY_COMMIT_INTERVAL {
                    self.ci.commit(&mut writer)?;
                    last_commit = std::time::Instant::now();
                }
                let path = match entry {
                    Ok(entry) => entry.path(),
                    Err(_) => {
                        complete = false;
                        vetoed = true;
                        continue;
                    }
                };
                if !self.permits_path(&path) {
                    continue;
                }
                let metadata = match std::fs::symlink_metadata(&path) {
                    Ok(metadata) => metadata,
                    Err(error) => {
                        complete = false;
                        // Gone between listing and stat: a later pass sees the deletion.
                        vetoed |= error.kind() != std::io::ErrorKind::NotFound;
                        continue;
                    }
                };
                if metadata.is_dir() {
                    directories.push(path);
                    continue;
                }
                if !metadata.is_file() {
                    continue;
                }
                let id = doc_id_for(&path);
                if !seen.insert(id) {
                    continue;
                }
                report.visited += 1;
                let stamp = match revision_ns(&path) {
                    Ok(stamp) => stamp,
                    Err(_) => {
                        complete = false;
                        continue;
                    }
                };
                if by_id
                    .get(&id)
                    .is_some_and(|f| f.size == metadata.len() && f.revision_ns == stamp)
                {
                    continue;
                }
                if report.updated >= max_files as u64 {
                    complete = false;
                    aborted = true;
                    break 'scan;
                }
                let meta = FileMeta {
                    doc_id: id,
                    name: path
                        .file_name()
                        .unwrap_or_default()
                        .to_string_lossy()
                        .into_owned(),
                    ext: path
                        .extension()
                        .unwrap_or_default()
                        .to_string_lossy()
                        .to_lowercase(),
                    mtime: metadata
                        .modified()?
                        .duration_since(std::time::UNIX_EPOCH)
                        .unwrap_or_default()
                        .as_secs(),
                    size: metadata.len(),
                    path,
                };
                let extracted = if meta.size > self.config.max_file_bytes {
                    Err(SearchError::Unsupported(
                        "file exceeds extraction size limit".into(),
                    ))
                } else {
                    self.extractions.fetch_add(1, Ordering::Relaxed);
                    extract_text(meta.clone())
                };
                let (title, body, props) = match extracted {
                    Ok(doc) => (doc.title, doc.body, doc.props),
                    Err(error) if error.is_per_file_skip() && ordinary => continue,
                    Err(error) if error.is_per_file_skip() => {
                        (String::new(), String::new(), DocProps::default())
                    }
                    Err(SearchError::Io(_)) => {
                        // Sync tools can replace or briefly lock a file during extraction.
                        complete = false;
                        continue;
                    }
                    Err(error) => return Err(error),
                };
                if !self.permits_path(&meta.path) || revision_ns(&meta.path).ok() != Some(stamp) {
                    complete = false;
                    continue;
                }
                self.ci
                    .upsert_at_revision(&mut writer, &meta, &title, &body, &props, stamp)?;
                report.updated += 1;
            }
        }
        if cancel.load(Ordering::Relaxed) {
            complete = false;
            aborted = true;
        }
        for root in &self.config.roots {
            if !safe_path(root) || !root.is_dir() || !(self.path_policy)(root) {
                return Err(SearchError::Config("index root became unavailable".into()));
            }
        }
        // With no configured roots nothing is in scope, which must not read as "everything was deleted".
        if if ordinary { !aborted && !vetoed && !self.config.roots.is_empty() } else { complete } {
            #[cfg(all(windows, feature = "experimental-encrypted-search"))]
            let exclusions = crate::crawler::build_globset(&self.config.exclusions)?;
            for file in &existing {
                if unscanned.iter().any(|dir| file.path.starts_with(dir)) {
                    continue;
                }
                if !seen.contains(&file.id) || !self.permits_path(&file.path) {
                    // For encrypted-cache recovery, inability to observe or
                    // authorize an existing path is not proof of deletion.
                    #[cfg(all(windows, feature = "experimental-encrypted-search"))]
                    if self.experimental_id.is_some() && !confirmed_missing(&file.path)
                        && !explicitly_out_of_scope(&file.path, &self.config, &exclusions) {
                        complete = false;
                        continue;
                    }
                    self.ci.delete(&mut writer, file.id);
                    report.removed += 1;
                }
            }
        }
        self.ci.commit(&mut writer)?;
        self.ci.finish_writer(writer)?;
        report.complete = complete;
        report.indexed_docs = self.indexed_document_count()?;
        Ok(report)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::types::{ContentQuery, IndexConfig};

    #[test]
    fn configured_removed_root_and_exclusions_are_out_of_scope() {
        let base = tempfile::tempdir().unwrap();
        let allowed = base.path().join("included");
        let removed = base.path().join("removed").join("a.txt");
        let excluded = allowed.join("private").join("b.txt");
        let config = IndexConfig { roots: vec![allowed.clone()], exclusions: vec!["private".into()], skip_paths: vec![], max_file_bytes: 100, index_dir: base.path().join("index") };
        let glob = crate::crawler::build_globset(&config.exclusions).unwrap();
        assert!(explicitly_out_of_scope(&removed, &config, &glob));
        assert!(explicitly_out_of_scope(&excluded, &config, &glob));
        assert!(!explicitly_out_of_scope(&allowed.join("normal.txt"), &config, &glob));
    }
    #[test]
    fn missing_path_check_does_not_treat_existing_file_as_deleted() {
        let root = tempfile::tempdir().unwrap();
        let file = root.path().join("file.txt");
        std::fs::write(&file, b"data").unwrap();
        assert!(!confirmed_missing(&file));
        std::fs::remove_file(&file).unwrap();
        assert!(confirmed_missing(&file));
    }
    #[test]
    fn file_edit_after_extraction_cannot_hide_behind_a_newer_revision_stamp() {
        let volume = tempfile::TempDir::new().unwrap();
        let path = volume.path().join("edited.txt");
        std::fs::write(&path, "oldtoken").unwrap();
        let stamp = revision_ns(&path).unwrap();
        let meta = FileMeta {
            doc_id: doc_id_for(&path),
            path: path.clone(),
            name: "edited.txt".into(),
            ext: "txt".into(),
            mtime: 0,
            size: 8,
        };
        let config = IndexConfig {
            roots: vec![volume.path().into()],
            exclusions: vec![],
            skip_paths: vec![],
            max_file_bytes: 1024,
            index_dir: volume.path().join("index"),
        };
        let engine = SearchEngine::open(config).unwrap();
        let mut writer = engine.ci.writer().unwrap();
        std::fs::write(&path, "newtoken").unwrap();
        engine
            .ci
            .upsert_at_revision(
                &mut writer,
                &meta,
                "edited",
                "oldtoken",
                &DocProps::default(),
                stamp,
            )
            .unwrap();
        engine.ci.commit(&mut writer).unwrap();
        writer.wait_merging_threads().unwrap();
        assert_eq!(
            engine
                .reconcile_sync(&AtomicBool::new(false), 10)
                .unwrap()
                .updated,
            1
        );
        let query = ContentQuery {
            terms: "newtoken".into(),
            roots: vec![],
            limit: 10,
            offset: 0,
            keyword_only: true,
        };
        assert_eq!(engine.search_restricted(&query).unwrap().len(), 1);
    }
}
