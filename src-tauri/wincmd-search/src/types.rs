use serde::{Deserialize, Serialize};

/// Stable 64-bit identity for a file: FNV-1a hash of canonicalized path.
pub type DocId = u64;

/// Serde helpers: serialize/deserialize a u64 as a JSON string so JS never
/// loses precision on 64-bit IDs (JS numbers are f64 — safe only up to 2^53).
pub(crate) mod u64_str {
    use serde::{Deserialize, Deserializer, Serializer};
    pub fn serialize<S: Serializer>(v: &u64, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_str(&v.to_string())
    }
    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<u64, D::Error> {
        let s = String::deserialize(d)?;
        s.parse::<u64>().map_err(serde::de::Error::custom)
    }
}

/// Which field a chunk came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum ChunkField {
    Title,
    Body,
}

/// A single indexable text chunk.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Chunk {
    #[serde(with = "u64_str")]
    pub doc_id: DocId,
    pub field: ChunkField,
    pub ordinal: u32,
    pub text: String,
}

/// Lightweight file metadata collected during crawl / watch.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FileMeta {
    pub doc_id: DocId,
    pub path: std::path::PathBuf,
    pub name: String,
    pub ext: String,
    pub mtime: u64, // UNIX seconds
    pub size: u64,  // bytes
}

/// Document-internal properties (author/title/keywords) extracted alongside body text.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct DocProps {
    pub author: String,
    pub doc_title: String,
    /// Keywords + subject, space-joined.
    pub tags: String,
}

/// Text extracted from a file before chunking.
#[derive(Debug, Clone)]
pub struct ExtractedDoc {
    pub meta: FileMeta,
    pub title: String,
    pub body: String,
    pub props: DocProps,
}

/// Parameters for a content search.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ContentQuery {
    pub terms: String,
    /// Folder scope: results are limited to files under one of these roots.
    /// Empty means unscoped (the whole index).
    pub roots: Vec<std::path::PathBuf>,
    pub limit: usize,
    pub offset: usize,
    /// BM25-only (no semantic blend) when true.
    pub keyword_only: bool,
}

/// How a document matched the query.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum MatchKind {
    Keyword,
    Semantic,
    Hybrid,
    /// Query is a substring of the file name (no token boundary exposed it).
    NameSubstring,
}

/// One result row returned to the frontend.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ContentHit {
    #[serde(with = "u64_str")]
    pub doc_id: DocId,
    pub path: String,
    pub name: String,
    pub ext: String,
    pub mtime: u64,
    pub size: u64,
    pub score: f32,
    pub match_kind: MatchKind,
    /// HTML-escaped snippet with `<mark>` highlights.
    pub snippet: String,
    pub author: String,
    pub doc_title: String,
    pub tags: String,
}

/// How full the on-disk budget is.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum BudgetState {
    /// Plenty of room (or no budget configured).
    #[default]
    Ok,
    /// Compacting to reclaim space; still adding documents.
    Near,
    /// No new documents are added; removals and updates of indexed files still apply.
    Full,
    /// Set by the host, never by the engine: full, and the user has not yet decided what to do.
    Paused,
    /// Not enough free disk space on the index volume to let the index grow.
    #[serde(rename = "low_disk")]
    LowDisk,
}

/// Snapshot of indexer state, polled by the frontend.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct IndexStatus {
    pub indexed_docs: u64,
    pub pending_docs: u64,
    pub is_indexing: bool,
    pub last_error: Option<String>,
    pub index_size_bytes: u64,
    /// Hard on-disk budget for all content indexes; 0 when none is configured.
    #[serde(default)]
    pub max_index_bytes: u64,
    #[serde(default)]
    pub budget_state: BudgetState,
    /// Files not added in the last crawl (and since) because the budget or a document ceiling stopped new documents.
    #[serde(default)]
    pub skipped_for_budget: u64,
    /// Files the last crawl found that content indexing could take (indexed + waiting).
    /// With `skipped_for_budget` this gives the share of files that are searchable by content.
    #[serde(default)]
    pub eligible_files: u64,
    /// Bytes the index volume can still give before its free-space reserve is touched;
    /// `None` when unknown or not limited.
    #[serde(default)]
    pub disk_headroom_bytes: Option<u64>,
}

/// Persisted configuration for the search engine.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct IndexConfig {
    pub roots: Vec<std::path::PathBuf>,
    pub exclusions: Vec<String>, // glob patterns
    pub skip_paths: Vec<std::path::PathBuf>,
    pub max_file_bytes: u64,
    pub index_dir: std::path::PathBuf,
}

/// A forensic finding attached to a hit (P2+).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Finding {
    pub doc_id: DocId,
    pub kind: String,
    pub description: String,
    pub severity: u8,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn content_hit_roundtrips() {
        let hit = ContentHit {
            doc_id: 42,
            path: "C:\\Users\\test\\doc.txt".into(),
            name: "doc.txt".into(),
            ext: "txt".into(),
            mtime: 1_700_000_000,
            size: 1024,
            score: 0.95,
            match_kind: MatchKind::Keyword,
            snippet: "hello <mark>world</mark>".into(),
            author: String::new(),
            doc_title: String::new(),
            tags: String::new(),
        };
        let json = serde_json::to_string(&hit).unwrap();
        // doc_id must cross the wire as a JSON string, not a number.
        assert!(
            json.contains("\"doc_id\":\"42\""),
            "doc_id must serialize as a quoted string; got: {json}"
        );
        let parsed: ContentHit = serde_json::from_str(&json).unwrap();
        assert_eq!(parsed.doc_id, hit.doc_id);
        assert_eq!(parsed.match_kind, MatchKind::Keyword);
        assert_eq!(parsed.snippet, hit.snippet);
    }

    #[test]
    fn chunk_doc_id_serializes_as_string() {
        let c = Chunk {
            doc_id: 99,
            field: ChunkField::Body,
            ordinal: 0,
            text: "hello".into(),
        };
        let json = serde_json::to_string(&c).unwrap();
        // doc_id must be a quoted string, not a bare number.
        assert!(
            json.contains("\"doc_id\":\"99\""),
            "Chunk doc_id must serialize as a quoted string; got: {json}"
        );
        let parsed: Chunk = serde_json::from_str(&json).unwrap();
        assert_eq!(parsed.doc_id, 99);
    }

}
