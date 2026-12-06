// SPDX-License-Identifier: AGPL-3.0-or-later
//! Collapses repeated watcher events for one path so each file is extracted once per batch.

use std::collections::HashMap;

use crate::types::DocId;
use crate::watch::FsEventAction;

#[derive(Default)]
pub(crate) struct Coalescer {
    by_path: HashMap<String, FsEventAction>,
    by_id: Vec<DocId>,
}

impl Coalescer {
    pub(crate) fn push(&mut self, action: FsEventAction) {
        let key = match &action {
            FsEventAction::Upsert(meta) => &meta.path,
            FsEventAction::DeletePath(path) => path,
            FsEventAction::Delete(id) => {
                self.by_id.push(*id);
                return;
            }
        };
        // Windows paths compare case-insensitively; the last event for a path decides its fate.
        let key = key.to_string_lossy().to_lowercase();
        self.by_path.insert(key, action);
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.by_path.is_empty() && self.by_id.is_empty()
    }

    pub(crate) fn take(&mut self) -> Vec<FsEventAction> {
        let ids = std::mem::take(&mut self.by_id).into_iter().map(FsEventAction::Delete);
        std::mem::take(&mut self.by_path).into_values().chain(ids).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn upsert(path: &str) -> FsEventAction {
        FsEventAction::Upsert(crate::types::FileMeta {
            doc_id: 1,
            path: PathBuf::from(path),
            name: "n".into(),
            ext: "txt".into(),
            mtime: 0,
            size: 0,
        })
    }

    #[test]
    fn repeated_events_for_one_path_collapse_to_the_last() {
        let mut batch = Coalescer::default();
        for _ in 0..50 {
            batch.push(upsert(r"C:\Data\A.txt"));
        }
        batch.push(upsert(r"c:\data\a.TXT"));
        batch.push(upsert(r"C:\Data\b.txt"));
        assert_eq!(batch.take().len(), 2);
        assert!(batch.is_empty());

        batch.push(upsert(r"C:\Data\a.txt"));
        batch.push(FsEventAction::DeletePath(PathBuf::from(r"C:\Data\a.txt")));
        assert!(matches!(batch.take().as_slice(), [FsEventAction::DeletePath(_)]));

        batch.push(FsEventAction::DeletePath(PathBuf::from(r"C:\Data\a.txt")));
        batch.push(upsert(r"C:\Data\a.txt"));
        assert!(matches!(batch.take().as_slice(), [FsEventAction::Upsert(_)]));
    }
}
