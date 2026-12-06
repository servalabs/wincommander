// SPDX-License-Identifier: AGPL-3.0-or-later
//! Turns service rows into the exact row shape the Everything path produces,
//! so the UI cannot tell which engine answered.
use chrono::{DateTime, Local, TimeZone, Utc};
use wincmd_shared::file_index::FileIndexHit;

use super::EsResult;

/// Everything's es.exe prints a folder's size column empty and the UI's
/// `isDirectoryResult` treats "" and "0" as a folder; a file is plain decimal bytes.
pub(super) fn es_result_from_hit(hit: &FileIndexHit) -> EsResult {
    EsResult {
        name: hit.name.clone(),
        directory: parent_directory(&hit.path),
        full_path: hit.path.clone(),
        size: if hit.is_directory { String::new() } else { hit.size.to_string() },
        modified: format_modified(hit.modified_unix),
        // The UI fetches icons lazily per visible row, as for Everything rows.
        icon_data: None,
    }
}

/// es.exe's Path column: the parent folder without a trailing backslash,
/// except a drive root, which keeps it ("C:\").
fn parent_directory(path: &str) -> String {
    let Some((parent, _)) = path.rsplit_once('\\') else {
        return String::new();
    };
    if parent.len() == 2 && parent.ends_with(':') {
        return format!("{parent}\\");
    }
    parent.to_string()
}

/// `es.exe -date-format 1` as observed from a real run: local time as
/// `YYYY-MM-DDTHH:MM:SS`; empty when unknown.
pub(super) fn format_modified(unix: u64) -> String {
    format_modified_in(unix, &Local)
}

pub(super) fn format_modified_in<Tz: TimeZone>(unix: u64, zone: &Tz) -> String
where
    Tz::Offset: std::fmt::Display,
{
    let Some(utc) = i64::try_from(unix)
        .ok()
        .filter(|seconds| *seconds > 0)
        .and_then(|seconds| DateTime::<Utc>::from_timestamp(seconds, 0))
    else {
        return String::new();
    };
    utc.with_timezone(zone).format("%Y-%m-%dT%H:%M:%S").to_string()
}

/// The machine's local time minus UTC right now, for "today" and "this week".
pub(super) fn local_utc_offset_seconds() -> i32 {
    use chrono::Offset;
    Local::now().offset().fix().local_minus_utc()
}
