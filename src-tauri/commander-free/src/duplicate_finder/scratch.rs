// SPDX-License-Identifier: AGPL-3.0-or-later
use std::fs::{File, OpenOptions};
use std::path::Path;
use std::time::Duration;

/// A workspace younger than this may belong to a scan that has not locked it yet.
const STALE_SCAN_MIN_AGE: Duration = Duration::from_secs(60);
const SWEEP_LIMIT: usize = 1024;
const SCAN_FILES: [&str; 4] = [
    "scan.sqlite",
    "scan.sqlite-journal",
    "scan.sqlite-wal",
    "scan.sqlite-shm",
];

/// Remove workspaces left behind by interrupted scans. Never recursive and never
/// through a link: only the scan database files are deleted, then the directory
/// if that left it empty. A live scan holds its database without delete sharing,
/// so it survives.
fn sweep_stale(parent: &Path, min_age: Duration) {
    let Ok(entries) = std::fs::read_dir(parent) else {
        return;
    };
    let stale = entries.flatten().filter(|entry| {
        entry.file_name().to_string_lossy().starts_with("duplicates-")
            && std::fs::symlink_metadata(entry.path())
                .and_then(|metadata| metadata.created())
                .ok()
                .and_then(|created| created.elapsed().ok())
                .is_some_and(|age| age >= min_age)
    });
    for entry in stale.take(SWEEP_LIMIT) {
        let path = entry.path();
        let Ok(pin) = pin_directory(&path) else {
            continue;
        };
        for name in SCAN_FILES {
            let _ = std::fs::remove_file(path.join(name));
        }
        drop(pin);
        let _ = std::fs::remove_dir(&path);
    }
}

/// Like [`open_directory`], but with list access, so Windows enforces the missing
/// delete share and the directory cannot be swapped while files are removed.
fn pin_directory(path: &Path) -> Result<File, String> {
    let mut options = OpenOptions::new();
    options.read(true);
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        use windows_sys::Win32::Storage::FileSystem::{
            FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT, FILE_SHARE_READ,
            FILE_SHARE_WRITE,
        };
        options
            .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE)
            .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT);
    }
    let directory = options.open(path).map_err(|error| error.to_string())?;
    let opened = directory.metadata().map_err(|error| error.to_string())?;
    if !opened.is_dir() || super::super::safety::is_link_or_reparse(&opened) {
        return Err("Linked or non-directory scan workspace refused".into());
    }
    Ok(directory)
}

pub(super) fn create() -> Result<tempfile::TempDir, String> {
    #[cfg(windows)]
    {
        let user = std::env::var_os("LOCALAPPDATA")
            .ok_or("Current-user temporary storage is unavailable")?;
        let mut parent = std::path::PathBuf::from(user);
        if !parent.is_absolute() {
            return Err("Current-user temporary storage must be absolute".into());
        }
        let mut guards = directories(&parent)?;
        for name in ["WinCommander", "scan-temp"] {
            parent.push(name);
            match std::fs::create_dir(&parent) {
                Ok(()) => {}
                Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {}
                Err(error) => return Err(format!("Cannot create scan workspace: {error}")),
            }
            guards.push(open_directory(&parent)?);
        }
        sweep_stale(&parent, STALE_SCAN_MIN_AGE);
        tempfile::Builder::new()
            .prefix("duplicates-")
            .tempdir_in(parent)
            .map_err(|error| error.to_string())
    }
    #[cfg(not(windows))]
    {
        tempfile::Builder::new()
            .prefix("duplicates-")
            .tempdir()
            .map_err(|error| error.to_string())
    }
}

pub(super) fn directories(path: &Path) -> Result<Vec<File>, String> {
    let mut ancestors = path.ancestors().collect::<Vec<_>>();
    ancestors.reverse();
    ancestors.into_iter().map(open_directory).collect()
}
fn open_directory(path: &Path) -> Result<File, String> {
    let metadata = std::fs::symlink_metadata(path).map_err(|error| error.to_string())?;
    if !metadata.is_dir() || super::super::safety::is_link_or_reparse(&metadata) {
        return Err("Linked or non-directory scan workspace refused".into());
    }
    let mut options = OpenOptions::new();
    options.read(true);
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        use windows_sys::Win32::Storage::FileSystem::{
            FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT, FILE_READ_ATTRIBUTES,
            FILE_SHARE_READ, FILE_SHARE_WRITE,
        };
        options
            .access_mode(FILE_READ_ATTRIBUTES)
            .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE)
            .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT);
    }
    let directory = options.open(path).map_err(|error| error.to_string())?;
    let opened = directory.metadata().map_err(|error| error.to_string())?;
    if !opened.is_dir() || super::super::safety::is_link_or_reparse(&opened) {
        return Err("Scan workspace directory changed or is linked".into());
    }
    Ok(directory)
}
pub(super) fn reserve_database(path: &Path) -> Result<File, String> {
    let mut options = OpenOptions::new();
    options.read(true).write(true).create_new(true);
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        use windows_sys::Win32::Storage::FileSystem::{
            FILE_FLAG_OPEN_REPARSE_POINT, FILE_SHARE_READ, FILE_SHARE_WRITE,
        };
        options
            .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE)
            .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT);
    }
    let file = options
        .open(path)
        .map_err(|error| format!("Cannot reserve private scan database: {error}"))?;
    #[cfg(windows)]
    {
        use std::os::windows::io::AsRawHandle;
        use windows_sys::Win32::Storage::FileSystem::{
            GetFileInformationByHandle, BY_HANDLE_FILE_INFORMATION,
        };
        let mut information = BY_HANDLE_FILE_INFORMATION::default();
        // The reserved handle stays open while SQLite uses the same file; writes are allowed, replacement is denied.
        if unsafe { GetFileInformationByHandle(file.as_raw_handle(), &mut information) } == 0
            || information.nNumberOfLinks != 1
        {
            return Err("Scan database identity is unavailable or hard-linked".into());
        }
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if file.metadata().map_err(|error| error.to_string())?.nlink() != 1 {
            return Err("Hard-linked scan database refused".into());
        }
    }
    Ok(file)
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn workspace(parent: &Path, name: &str) -> PathBuf {
        let directory = parent.join(name);
        std::fs::create_dir(&directory).unwrap();
        std::fs::write(directory.join("scan.sqlite"), b"synthetic").unwrap();
        directory
    }

    #[test]
    fn interrupted_workspaces_are_removed_and_nothing_else() {
        let parent = tempfile::tempdir().unwrap();
        let stale = workspace(parent.path(), "duplicates-stale");
        std::fs::write(stale.join("scan.sqlite-journal"), b"synthetic").unwrap();
        let unrelated = workspace(parent.path(), "other-stale");
        let foreign = workspace(parent.path(), "duplicates-foreign");
        std::fs::write(foreign.join("keep.txt"), b"not ours").unwrap();

        sweep_stale(parent.path(), Duration::from_secs(3600));
        assert!(stale.join("scan.sqlite").exists(), "a young workspace is kept");

        sweep_stale(parent.path(), Duration::ZERO);
        assert!(!stale.exists());
        assert!(unrelated.join("scan.sqlite").exists());
        assert!(foreign.join("keep.txt").exists());
        assert!(!foreign.join("scan.sqlite").exists());
    }

    #[test]
    fn a_live_scan_keeps_its_workspace() {
        let parent = tempfile::tempdir().unwrap();
        let live = parent.path().join("duplicates-live");
        std::fs::create_dir(&live).unwrap();
        let _directories = directories(&live).unwrap();
        let _database = reserve_database(&live.join("scan.sqlite")).unwrap();
        sweep_stale(parent.path(), Duration::ZERO);
        assert!(live.join("scan.sqlite").exists());
    }

    #[test]
    fn a_junction_named_like_a_workspace_is_not_followed() {
        let parent = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        let sentinel = workspace(outside.path(), "target").join("scan.sqlite");
        let junction = parent.path().join("duplicates-junction");
        let status = std::process::Command::new("cmd")
            .args(["/d", "/c", "mklink", "/J"])
            .arg(&junction)
            .arg(sentinel.parent().unwrap())
            .output()
            .unwrap();
        assert!(status.status.success());
        sweep_stale(parent.path(), Duration::ZERO);
        assert!(sentinel.exists());
        assert!(std::fs::symlink_metadata(&junction).is_ok());
        std::fs::remove_dir(junction).unwrap();
    }
}
