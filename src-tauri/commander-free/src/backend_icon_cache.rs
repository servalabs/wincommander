//! Per-extension icon cache for plain data files whose Windows icon does not
//! depend on the individual file. A cached icon stays until restart even if
//! the user changes a file association.

use std::collections::HashMap;
use std::path::Path;
use std::sync::{Mutex, OnceLock};

const MAX_ENTRIES: usize = 128;
const MAX_ICON_BYTES: usize = 64 * 1024;

const CACHEABLE_EXTENSIONS: &[&str] = &[
    "txt", "log", "md", "csv", "json", "xml", "yaml", "yml", "ini", "cfg", "pdf", "doc", "docx",
    "xls", "xlsx", "ppt", "pptx", "rtf", "odt", "ods", "odp", "jpg", "jpeg", "png", "gif", "bmp",
    "webp", "tif", "tiff", "heic", "mp3", "wav", "flac", "ogg", "m4a", "mp4", "mkv", "mov", "avi",
    "wmv", "webm", "zip", "7z", "rar", "tar", "gz", "iso", "html", "htm", "css", "js", "ts", "py",
    "rs", "c", "cpp", "h", "cs", "java", "go", "sql", "ps1", "bat", "cmd",
];

/// The cache key for a path, or `None` when the path must not use the cache.
/// Directories never qualify, whatever their name ends with.
pub(super) fn cache_key(path: &Path, is_dir: bool) -> Option<String> {
    if is_dir {
        return None;
    }
    let ext = path.extension()?.to_str()?.to_ascii_lowercase();
    CACHEABLE_EXTENSIONS
        .contains(&ext.as_str())
        .then_some(ext)
}

/// Cache key for a path on disk; `None` if it is not a readable regular file.
pub(super) fn cache_key_for_file(path: &Path) -> Option<String> {
    let meta = std::fs::metadata(path).ok()?;
    cache_key(path, !meta.is_file())
}

#[derive(Default)]
pub(super) struct IconCache {
    entries: HashMap<String, String>,
}

impl IconCache {
    pub(super) fn get(&self, key: &str) -> Option<String> {
        self.entries.get(key).cloned()
    }

    /// Stores a non-empty icon within the size and count caps; returns whether it was stored.
    pub(super) fn insert(&mut self, key: String, icon: String) -> bool {
        if icon.is_empty() || icon.len() > MAX_ICON_BYTES {
            return false;
        }
        if self.entries.len() >= MAX_ENTRIES && !self.entries.contains_key(&key) {
            return false;
        }
        self.entries.insert(key, icon);
        true
    }
}

fn shared() -> &'static Mutex<IconCache> {
    static CACHE: OnceLock<Mutex<IconCache>> = OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(IconCache::default()))
}

pub(super) fn lookup(key: &str) -> Option<String> {
    shared().lock().ok()?.get(key)
}

pub(super) fn store(key: String, icon: String) {
    if let Ok(mut cache) = shared().lock() {
        cache.insert(key, icon);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn allowlisted_extension_is_case_insensitive() {
        assert_eq!(cache_key(Path::new(r"C:\a\Report.PDF"), false), Some("pdf".into()));
        assert_eq!(cache_key(Path::new("x.Txt"), false), Some("txt".into()));
    }

    #[test]
    fn non_allowlisted_and_extensionless_names_have_no_key() {
        for name in ["a.exe", "a.dll", "a.lnk", "a.ico", "a.unknown", "README", "a."] {
            assert_eq!(cache_key(Path::new(name), false), None, "{name}");
        }
    }

    #[test]
    fn dotted_folder_name_is_rejected_for_directories() {
        assert_eq!(cache_key(Path::new(r"C:\a\notes.txt"), true), None);
    }

    #[test]
    fn unreadable_path_does_not_use_the_cache() {
        assert_eq!(cache_key_for_file(Path::new(r"Z:\no\such\file.txt")), None);
    }

    #[test]
    fn cache_holds_at_most_the_cap() {
        let mut cache = IconCache::default();
        for i in 0..MAX_ENTRIES {
            assert!(cache.insert(format!("k{i}"), "x".into()));
        }
        assert!(!cache.insert("extra".into(), "x".into()));
        assert_eq!(cache.get("extra"), None);
        assert!(cache.insert("k0".into(), "y".into()));
        assert_eq!(cache.entries.len(), MAX_ENTRIES);
    }

    #[test]
    fn oversized_or_empty_icon_is_not_stored() {
        let mut cache = IconCache::default();
        assert!(!cache.insert("big".into(), "a".repeat(MAX_ICON_BYTES + 1)));
        assert!(!cache.insert("empty".into(), String::new()));
        assert_eq!(cache.get("big"), None);
        assert!(cache.insert("ok".into(), "a".repeat(MAX_ICON_BYTES)));
    }
}
