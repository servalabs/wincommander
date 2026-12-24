// SPDX-License-Identifier: AGPL-3.0-or-later
use crate::settings::{AppSettings, FileSearchSettings};
use std::path::PathBuf;
/// Returns the user's personal folders that actually exist on disk.
/// Only `%USERPROFILE%\Desktop`, `\Downloads`, `\Documents` are seeded —
/// AppData is intentionally excluded (it's not under these roots anyway).
pub(crate) fn default_roots() -> Vec<PathBuf> {
    default_roots_from(std::env::var("USERPROFILE").ok())
}

/// Testable core of `default_roots`: accepts the USERPROFILE value directly
/// so unit tests can supply an arbitrary path without mutating the environment.
pub(super) fn default_roots_from(profile: Option<String>) -> Vec<PathBuf> {
    let profile = match profile {
        Some(p) => p,
        None => return Vec::new(),
    };
    ["Desktop", "Downloads", "Documents"]
        .iter()
        .map(|name| PathBuf::from(&profile).join(name))
        .filter(|p| p.exists())
        .collect()
}

/// Indexing order: the personal folders first, then roots the user added. When the index
/// budget cannot hold everything, earlier roots are indexed first.
pub(super) fn prioritise_roots(roots: Vec<PathBuf>) -> Vec<PathBuf> {
    prioritise_roots_by(roots, &default_roots())
}

pub(super) fn prioritise_roots_by(mut roots: Vec<PathBuf>, defaults: &[PathBuf]) -> Vec<PathBuf> {
    roots.sort_by_key(|root| {
        defaults.iter().position(|d| d.as_os_str().eq_ignore_ascii_case(root.as_os_str())).unwrap_or(defaults.len())
    });
    roots
}

/// Default exclusion globs — keep the index clean without burdening the user.
/// Applied only when the caller has an empty exclusions list.
const DEFAULT_EXCLUSIONS: &[&str] = &["node_modules", ".git", "*.tmp", "*.temp", "~$*"];

/// Exclusions added after the first release, by the version that introduced them.
/// Dependency and build-output folders: large, regenerable, rarely searched by content.
/// (Logs and data dumps are limited by size inside the engine, not by name.)
const EXCLUSION_DEFAULTS_BY_VERSION: &[(u32, &[&str])] =
    &[(1, &[".venv", "venv", "__pycache__", "site-packages", "target", "dist", "build"])];

pub(super) const EXCLUSION_DEFAULTS_VERSION: u32 = 1;

/// Add the built-in exclusions newer than the version already merged, then record the
/// new version. Entries are added once; anything the user removes later stays removed.
/// Returns true when the settings changed.
pub(super) fn merge_exclusion_defaults(fs: &mut FileSearchSettings) -> bool {
    if fs.exclusion_defaults_version >= EXCLUSION_DEFAULTS_VERSION {
        return false;
    }
    for (version, entries) in EXCLUSION_DEFAULTS_BY_VERSION {
        if *version <= fs.exclusion_defaults_version {
            continue;
        }
        for entry in *entries {
            if !fs.exclusions.iter().any(|existing| existing.eq_ignore_ascii_case(entry)) {
                fs.exclusions.push((*entry).to_string());
            }
        }
    }
    fs.exclusion_defaults_version = EXCLUSION_DEFAULTS_VERSION;
    true
}

/// On the very first use (settings.app.file_search.initialized == false),
/// seeds roots from the user's personal folders and writes back to settings.
/// Existing installs get newer built-in exclusions merged once.
/// Returns the (potentially updated) settings so the caller can use them immediately.
pub(super) fn ensure_initialized(mut settings: AppSettings) -> Result<AppSettings, String> {
    let first_run = !settings.app.file_search.initialized;
    let before = settings.clone();
    if first_run {
        settings.app.file_search.roots = default_roots();
        settings.app.file_search.initialized = true;
        if settings.app.file_search.exclusions.is_empty() {
            settings.app.file_search.exclusions =
                DEFAULT_EXCLUSIONS.iter().map(|s| s.to_string()).collect();
        }
    }
    let merged = merge_exclusion_defaults(&mut settings.app.file_search);
    if !first_run && !merged {
        return Ok(settings);
    }
    let fs = &settings.app.file_search;
    let patch = serde_json::json!({
        "app": {"fileSearch": {
            "roots": fs.roots,
            "exclusions": fs.exclusions,
            "initialized": true,
            "exclusionDefaultsVersion": fs.exclusion_defaults_version
        }}
    });
    match crate::settings::patch_settings(patch) {
        Ok(saved) => Ok(saved),
        Err(error) if first_run => Err(error),
        // A locked or unwritable setting must not break search; retry next time.
        Err(_) => Ok(before),
    }
}
