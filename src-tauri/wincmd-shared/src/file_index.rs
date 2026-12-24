// SPDX-License-Identifier: AGPL-3.0-or-later
//! Wire contract for file name search served by the WinCommander service.
//!
//! The reply carries no total match count on purpose: a count taken before
//! the caller's own privacy filters would reveal whether a hidden file exists.
use serde::{Deserialize, Serialize};

pub const FILE_INDEX_SEARCH_VERB: &str = "svc.file_index.search";
pub const MAX_QUERY_CHARS: usize = 512;
pub const MAX_SCOPE_CHARS: usize = 1024;
pub const MAX_LIMIT: u32 = 2_000;
pub const MAX_OFFSET: u32 = 20_000;
pub const MAX_EXTENSIONS: usize = 64;
pub const MAX_EXTENSION_CHARS: usize = 16;
/// Farthest a local clock is ever from UTC, in seconds.
const MAX_UTC_OFFSET_SECONDS: i32 = 18 * 3600;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FileIndexKind {
    Files,
    Folders,
}

/// Which matches are kept when there are more than `limit`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FileIndexOrder {
    #[default]
    Relevance,
    ModifiedDesc,
    SizeDesc,
}

/// Limits a caller holds as data rather than as query text.
/// A limit given here replaces the same limit typed in the query.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FileIndexFilters {
    #[serde(default)]
    pub kind: Option<FileIndexKind>,
    /// Lower-case, without the dot.
    #[serde(default)]
    pub extensions: Vec<String>,
    #[serde(default)]
    pub min_size: Option<u64>,
    #[serde(default)]
    pub max_size: Option<u64>,
    /// Seconds since 1970 UTC, inclusive.
    #[serde(default)]
    pub modified_from: Option<u64>,
    /// Seconds since 1970 UTC, exclusive.
    #[serde(default)]
    pub modified_before: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FileIndexSearchRequest {
    pub query: String,
    pub limit: u32,
    #[serde(default)]
    pub offset: u32,
    /// The caller's local time minus UTC, for "today" and "this week".
    pub utc_offset_seconds: i32,
    /// Folder the results must be inside.
    #[serde(default)]
    pub scope_path: Option<String>,
    #[serde(default)]
    pub filters: FileIndexFilters,
    #[serde(default)]
    pub order: FileIndexOrder,
}

impl FileIndexSearchRequest {
    /// Bounds every field so a peer cannot make the service allocate or scan without limit.
    pub fn validate(&self) -> Result<(), &'static str> {
        if self.query.chars().count() > MAX_QUERY_CHARS || self.query.chars().any(char::is_control) {
            return Err("Search text is too long or contains control characters.");
        }
        if !(1..=MAX_LIMIT).contains(&self.limit) || self.offset > MAX_OFFSET {
            return Err("Search page is out of range.");
        }
        if self.utc_offset_seconds.abs() > MAX_UTC_OFFSET_SECONDS {
            return Err("Time zone offset is out of range.");
        }
        if let Some(scope) = &self.scope_path {
            if scope.is_empty()
                || scope.chars().count() > MAX_SCOPE_CHARS
                || scope.chars().any(char::is_control)
            {
                return Err("Search folder is not valid.");
            }
        }
        let extensions = &self.filters.extensions;
        if extensions.len() > MAX_EXTENSIONS
            || extensions.iter().any(|extension| {
                extension.is_empty()
                    || extension.chars().count() > MAX_EXTENSION_CHARS
                    || extension.chars().any(|c| c.is_control() || c == '.' || c.is_whitespace())
            })
        {
            return Err("File type list is not valid.");
        }
        Ok(())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FileIndexStatus {
    /// `hits` is the answer.
    Ready,
    /// The index is being built; ask again shortly.
    Building,
    /// No volume on this PC can be indexed; use another engine.
    Unavailable,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FileIndexHit {
    pub path: String,
    pub name: String,
    pub size: u64,
    /// Seconds since 1970 UTC; zero when unknown.
    pub modified_unix: u64,
    pub is_directory: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FileIndexSearchResponse {
    pub status: FileIndexStatus,
    #[serde(default)]
    pub hits: Vec<FileIndexHit>,
    /// More matches exist after this page.
    #[serde(default)]
    pub has_more: bool,
    /// Volume roots the answer covers, e.g. `["C:", "D:"]`.
    #[serde(default)]
    pub volumes: Vec<String>,
}

impl FileIndexSearchResponse {
    pub fn without_hits(status: FileIndexStatus) -> Self {
        Self { status, hits: Vec::new(), has_more: false, volumes: Vec::new() }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn request(query: &str) -> FileIndexSearchRequest {
        FileIndexSearchRequest {
            query: query.into(),
            limit: 50,
            offset: 0,
            utc_offset_seconds: 19_800,
            scope_path: None,
            filters: FileIndexFilters::default(),
            order: FileIndexOrder::default(),
        }
    }

    #[test]
    fn ordinary_request_is_accepted_and_round_trips() {
        let mut wanted = request("tax report");
        wanted.filters.extensions = vec!["pdf".into()];
        wanted.filters.kind = Some(FileIndexKind::Files);
        wanted.order = FileIndexOrder::ModifiedDesc;
        assert_eq!(wanted.validate(), Ok(()));
        let json = serde_json::to_string(&wanted).unwrap();
        assert!(json.contains(r#""kind":"files""#) && json.contains(r#""order":"modified_desc""#));
        assert_eq!(serde_json::from_str::<FileIndexSearchRequest>(&json).unwrap(), wanted);
    }

    #[test]
    fn minimal_request_from_an_older_caller_still_parses() {
        let parsed: FileIndexSearchRequest =
            serde_json::from_str(r#"{"query":"a","limit":10,"utc_offset_seconds":0}"#).unwrap();
        assert_eq!(parsed.order, FileIndexOrder::Relevance);
        assert_eq!(parsed.filters, FileIndexFilters::default());
    }

    #[test]
    fn unknown_field_is_refused_rather_than_ignored() {
        let text = r#"{"query":"a","limit":10,"utc_offset_seconds":0,"include_private":true}"#;
        assert!(serde_json::from_str::<FileIndexSearchRequest>(text).is_err());
    }

    #[test]
    fn oversized_and_malformed_fields_are_refused() {
        assert!(request(&"x".repeat(MAX_QUERY_CHARS + 1)).validate().is_err());
        assert!(request("line\nbreak").validate().is_err());
        let mut page = request("a");
        page.limit = 0;
        assert!(page.validate().is_err());
        page.limit = MAX_LIMIT + 1;
        assert!(page.validate().is_err());
        page.limit = 1;
        page.offset = MAX_OFFSET + 1;
        assert!(page.validate().is_err());
        let mut zone = request("a");
        zone.utc_offset_seconds = 19 * 3600;
        assert!(zone.validate().is_err());
        let mut scope = request("a");
        scope.scope_path = Some(String::new());
        assert!(scope.validate().is_err());
        let mut types = request("a");
        types.filters.extensions = vec![".pdf".into()];
        assert!(types.validate().is_err());
        types.filters.extensions = vec!["x".into(); MAX_EXTENSIONS + 1];
        assert!(types.validate().is_err());
    }

    #[test]
    fn reply_has_no_match_count_field() {
        let reply = FileIndexSearchResponse::without_hits(FileIndexStatus::Building);
        let json = serde_json::to_string(&reply).unwrap();
        assert!(json.contains(r#""status":"building""#));
        assert!(!json.contains("total"));
    }
}
