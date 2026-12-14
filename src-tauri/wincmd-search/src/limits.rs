// SPDX-License-Identifier: AGPL-3.0-or-later
//! Size limits for the content index: the on-disk budget and the per-file caps.
//!
//! One place, keyed by file extension, so the crawler, the watcher, reconciliation
//! and the extractors can never disagree about whether a file is indexable (a
//! disagreement makes the watcher and the crawl churn against each other).

/// Default hard budget for all content indexes on a machine.
pub const DEFAULT_MAX_INDEX_BYTES: u64 = 2 * 1024 * 1024 * 1024;
/// Smallest budget a user (or policy) can configure.
pub const MIN_MAX_INDEX_BYTES: u64 = 512 * 1024 * 1024;
/// There is no upper bound on the budget: the user decides at every step, and the only
/// hard stop is free disk space (`free_space_reserve`).
pub fn clamp_max_index_bytes(configured: u64) -> u64 {
    if configured == 0 {
        DEFAULT_MAX_INDEX_BYTES
    } else {
        configured.max(MIN_MAX_INDEX_BYTES)
    }
}

/// Free space that must remain on the index volume: the larger of 5 GiB and 5% of the
/// volume. Indexing pauses when the index could only grow by eating into it.
pub fn free_space_reserve(volume_total_bytes: u64) -> u64 {
    (5 * 1024 * 1024 * 1024).max(volume_total_bytes / 20)
}

/// Space kept below the cap for segments flushed between two size checks and for the
/// manifest, so the on-disk total stays at or under the cap while new files are added.
pub(crate) fn flush_reserve(cap: u64) -> u64 {
    (cap / 50).clamp(256 << 10, 64 << 20)
}

/// Content-index document ceilings. They keep a machine with tens of millions of files
/// from growing the writer's bookkeeping and the reconcile working set without bound.
pub const MAX_DOCS_TOTAL: u64 = 500_000;
pub const MAX_DOCS_PER_ROOT: u64 = 250_000;
/// New-file candidates held in memory by one crawl; the rest are found by the next pass.
pub const CANDIDATE_QUEUE_MAX: usize = 100_000;

/// Stored text kept per document for snippets and previews. The full text is
/// indexed but NOT stored; anything beyond this prefix is re-read from the file.
pub const PREVIEW_MAX_BYTES: usize = 64 * 1024;

/// The warning ("near") starts at this share of the cap; compaction starts with it.
pub(crate) const NEAR_PERCENT: u64 = 90;

const KIB: u64 = 1024;
const MIB: u64 = 1024 * 1024;

/// How a file's text is treated by the indexer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TextKind {
    /// Prose, source code and office/PDF documents.
    Document,
    /// Tabular or structured dumps (csv, tsv, sql, json, xml): bulky, low value per byte.
    Data,
    /// Append-only logs and event streams (log, jsonl, ndjson): the usual cause of index bloat.
    Log,
    /// Unknown extension that sniffed as text.
    Sniffed,
}

/// Extensions read as plain text.
pub(crate) fn is_plain_text_ext(ext: &str) -> bool {
    matches!(
        ext,
        "txt" | "text" | "md" | "markdown" | "rst" | "adoc" | "asciidoc" | "org" | "tex"
            | "html" | "htm" | "xhtml" | "log" | "csv" | "tsv" | "json" | "jsonl" | "ndjson"
            | "xml" | "yaml" | "yml" | "toml" | "ini" | "cfg" | "conf" | "config" | "properties"
            | "env" | "rs" | "py" | "pyw" | "js" | "mjs" | "cjs" | "jsx" | "ts" | "tsx" | "css"
            | "scss" | "less" | "sh" | "bash" | "zsh" | "fish" | "ps1" | "psm1" | "psd1" | "bat"
            | "cmd" | "c" | "h" | "cc" | "cpp" | "cxx" | "hpp" | "hxx" | "java" | "kt" | "kts"
            | "go" | "rb" | "php" | "swift" | "scala" | "sql" | "r" | "lua" | "pl" | "pm" | "dart"
            | "vue" | "svelte" | "gradle" | "groovy" | "srt" | "vtt"
    )
}

/// Extensions with a dedicated document extractor.
pub(crate) fn is_document_ext(ext: &str) -> bool {
    matches!(
        ext,
        "docx" | "pptx" | "xlsx" | "doc" | "xls" | "ppt" | "pdf" | "odt" | "ods" | "odp"
            | "epub" | "rtf"
    )
}

/// Well-known binary, media and archive extensions that are never worth a content sniff.
/// Applied by the crawl before candidates are queued; the extractor still rejects them.
pub(crate) fn is_binary_ext(ext: &str) -> bool {
    matches!(
        ext,
        "exe" | "dll" | "sys" | "msi" | "iso" | "img" | "vhd" | "vhdx" | "vmdk" | "bin" | "dat"
            | "png" | "jpg" | "jpeg" | "gif" | "bmp" | "webp" | "ico" | "tif" | "tiff" | "heic"
            | "raw" | "psd" | "mp3" | "wav" | "flac" | "aac" | "ogg" | "m4a" | "mp4" | "mkv"
            | "avi" | "mov" | "wmv" | "webm" | "zip" | "rar" | "7z" | "gz" | "bz2" | "xz" | "tar"
            | "cab" | "jar" | "apk" | "pyc" | "class" | "obj" | "o" | "lib" | "pdb" | "ttf"
            | "otf" | "woff" | "woff2" | "db" | "sqlite" | "mdb" | "pst" | "ost" | "nupkg"
    )
}

/// Classify an extension (lower-case, no dot).
pub fn text_kind(ext: &str) -> TextKind {
    match ext {
        "log" | "jsonl" | "ndjson" => TextKind::Log,
        "csv" | "tsv" | "sql" | "json" | "xml" => TextKind::Data,
        e if is_plain_text_ext(e) || is_document_ext(e) => TextKind::Document,
        _ => TextKind::Sniffed,
    }
}

/// Largest amount of extracted text that is indexed for one file.
pub fn body_cap(ext: &str) -> usize {
    (match text_kind(ext) {
        TextKind::Document => 4 * MIB,
        TextKind::Data => MIB,
        TextKind::Log => 512 * KIB,
        TextKind::Sniffed => 256 * KIB,
    }) as usize
}

/// Largest file that is considered at all. Bigger files are skipped (and an
/// already-indexed copy is dropped) rather than partially indexed: a multi-MB
/// log is rarely what a content search is for and is the usual source of bloat.
/// `global` is the engine's own `max_file_bytes`; the stricter of the two wins.
pub fn file_size_limit(ext: &str, global: u64) -> u64 {
    let by_kind = match text_kind(ext) {
        TextKind::Document => u64::MAX,
        TextKind::Data => 5 * MIB,
        TextKind::Log => MIB,
        TextKind::Sniffed => 2 * MIB,
    };
    global.min(by_kind)
}

/// Is a file of `len` bytes at `path` small enough to consider for indexing?
pub(crate) fn size_allowed(path: &std::path::Path, len: u64, global: u64) -> bool {
    let ext = path.extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default();
    len <= file_size_limit(&ext, global)
}

/// Prefix of `text` that fits in `max` bytes, cut on a character boundary.
pub(crate) fn char_prefix(text: &str, max: usize) -> &str {
    if text.len() <= max {
        return text;
    }
    let mut end = max;
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    &text[..end]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn budget_has_a_floor_but_no_ceiling() {
        let gib = 1024 * 1024 * 1024;
        assert_eq!(clamp_max_index_bytes(0), DEFAULT_MAX_INDEX_BYTES);
        assert_eq!(clamp_max_index_bytes(1), MIN_MAX_INDEX_BYTES);
        assert_eq!(clamp_max_index_bytes(MIN_MAX_INDEX_BYTES - 1), MIN_MAX_INDEX_BYTES);
        assert_eq!(clamp_max_index_bytes(DEFAULT_MAX_INDEX_BYTES), DEFAULT_MAX_INDEX_BYTES);
        for size in [3 * gib + 1, 13 * gib, 16 * gib, 10_000 * gib, u64::MAX] {
            assert_eq!(clamp_max_index_bytes(size), size, "no upper clamp");
        }
    }

    #[test]
    fn free_space_reserve_is_five_gib_or_five_percent_of_the_volume() {
        let gib = 1024 * 1024 * 1024;
        assert_eq!(free_space_reserve(0), 5 * gib);
        assert_eq!(free_space_reserve(100 * gib), 5 * gib);
        assert_eq!(free_space_reserve(1000 * gib), 50 * gib);
    }

    #[test]
    fn logs_data_and_sniffed_files_get_tighter_limits_than_documents() {
        assert!(body_cap("log") < body_cap("csv"));
        assert!(body_cap("csv") < body_cap("txt"));
        assert!(body_cap("wcsunknown") < body_cap("txt"));
        assert_eq!(file_size_limit("log", 50 * MIB), MIB);
        assert_eq!(file_size_limit("jsonl", 50 * MIB), MIB);
        assert_eq!(file_size_limit("csv", 50 * MIB), 5 * MIB);
        assert_eq!(file_size_limit("sql", 50 * MIB), 5 * MIB);
        assert_eq!(file_size_limit("wcsunknown", 50 * MIB), 2 * MIB);
        assert_eq!(file_size_limit("pdf", 50 * MIB), 50 * MIB);
        // The engine's own limit still wins when it is stricter.
        assert_eq!(file_size_limit("log", 100), 100);
    }

    #[test]
    fn char_prefix_never_splits_a_character() {
        let text = "aé€😀";
        for max in 0..=text.len() + 2 {
            let cut = char_prefix(text, max);
            assert!(cut.len() <= max.max(0));
            assert!(text.starts_with(cut));
        }
    }
}
