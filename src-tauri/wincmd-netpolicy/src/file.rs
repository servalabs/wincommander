// SPDX-License-Identifier: AGPL-3.0-or-later
//! Writing the policy block into a hosts file safely. Any failure leaves the file as it was.

use crate::block::{merge, MergeError};
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};

const MAX_BYTES: u64 = 16 * 1024 * 1024;

#[derive(Debug, PartialEq, Eq)]
pub enum Applied {
    Unchanged,
    Changed { backup_written: bool },
}

#[derive(Debug, PartialEq, Eq)]
pub enum FileError {
    /// The folder that should hold the file is missing.
    NoFolder,
    /// The file or a parent is a link or reparse point.
    Redirected,
    TooLarge,
    /// Not valid UTF-8; rewriting could corrupt it.
    NotUtf8,
    /// The read-only attribute is set and a change is needed; an administrator set it on purpose.
    ReadOnly,
    DamagedBlock,
    Io(String),
    /// The file did not read back as written; the original was put back.
    VerifyFailed,
}

impl FileError {
    pub fn code(&self) -> &'static str {
        match self {
            FileError::NoFolder => "hosts_folder_missing",
            FileError::Redirected => "hosts_redirected",
            FileError::TooLarge => "hosts_too_large",
            FileError::NotUtf8 => "hosts_not_utf8",
            FileError::ReadOnly => "hosts_read_only",
            FileError::DamagedBlock => "hosts_policy_block_damaged",
            FileError::Io(_) => "hosts_io_failed",
            FileError::VerifyFailed => "hosts_verify_failed",
        }
    }
}

fn is_redirect(path: &Path) -> Result<bool, std::io::Error> {
    let meta = fs::symlink_metadata(path)?;
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        const REPARSE_POINT: u32 = 0x400;
        if meta.file_attributes() & REPARSE_POINT != 0 {
            return Ok(true);
        }
    }
    Ok(meta.file_type().is_symlink())
}

fn sibling(path: &Path, suffix: &str) -> PathBuf {
    let mut name = path.file_name().map(|n| n.to_os_string()).unwrap_or_default();
    name.push(suffix);
    path.with_file_name(name)
}

/// Make the file's policy block equal `block` (removed when `None`). A missing file counts as empty
/// and is only created when there is a block to put in it.
pub fn apply(path: &Path, block: Option<&str>) -> Result<Applied, FileError> {
    let folder = path.parent().filter(|p| !p.as_os_str().is_empty()).ok_or(FileError::NoFolder)?;
    if !folder.is_dir() {
        return Err(FileError::NoFolder);
    }
    if is_redirect(folder).unwrap_or(false) {
        return Err(FileError::Redirected);
    }
    let existing = match fs::symlink_metadata(path) {
        Ok(_) => {
            if is_redirect(path).map_err(|e| FileError::Io(e.to_string()))? {
                return Err(FileError::Redirected);
            }
            let meta = fs::metadata(path).map_err(|e| FileError::Io(e.to_string()))?;
            if meta.len() > MAX_BYTES {
                return Err(FileError::TooLarge);
            }
            let bytes = fs::read(path).map_err(|e| FileError::Io(e.to_string()))?;
            Some((String::from_utf8(bytes).map_err(|_| FileError::NotUtf8)?, meta.permissions().readonly()))
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
        Err(e) => return Err(FileError::Io(e.to_string())),
    };
    let before = existing.as_ref().map_or("", |(text, _)| text.as_str());
    let after = merge(before, block).map_err(|MergeError::DamagedBlock| FileError::DamagedBlock)?;
    if after == before {
        return Ok(Applied::Unchanged);
    }
    if existing.as_ref().is_some_and(|(_, readonly)| *readonly) {
        return Err(FileError::ReadOnly);
    }
    let backup_written = existing.is_some() && fs::write(sibling(path, ".wincommander-policy.bak"), before).is_ok();
    write_atomic(path, &after)?;
    match fs::read_to_string(path) {
        Ok(now) if now == after => Ok(Applied::Changed { backup_written }),
        _ => {
            let _ = write_atomic(path, before);
            Err(FileError::VerifyFailed)
        }
    }
}

fn write_atomic(path: &Path, content: &str) -> Result<(), FileError> {
    let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_nanos());
    let temp = sibling(path, &format!(".wcpol-{}-{nanos}.tmp", std::process::id()));
    let result = (|| {
        let mut file = fs::OpenOptions::new().write(true).create_new(true).open(&temp)?;
        file.write_all(content.as_bytes())?;
        file.sync_all()?;
        drop(file);
        fs::rename(&temp, path)
    })();
    if let Err(e) = result {
        let _ = fs::remove_file(&temp);
        return Err(FileError::Io(e.to_string()));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    const BLOCK: &str = "# WINCOMMANDER_POLICY_BLOCKLIST_START\r\n0.0.0.0 a.example.com\r\n# WINCOMMANDER_POLICY_BLOCKLIST_END";

    fn dir(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("wcnp-{name}-{}-{}", std::process::id(), std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()));
        fs::create_dir_all(&d).unwrap();
        d
    }

    fn leftovers(d: &Path) -> Vec<String> {
        fs::read_dir(d).unwrap().map(|e| e.unwrap().file_name().to_string_lossy().into_owned()).filter(|n| n.ends_with(".tmp")).collect()
    }

    #[test]
    fn a_change_writes_the_block_keeps_user_lines_and_leaves_a_backup() {
        let d = dir("change");
        let hosts = d.join("hosts");
        fs::write(&hosts, "127.0.0.1 localhost\r\n").unwrap();
        assert_eq!(apply(&hosts, Some(BLOCK)), Ok(Applied::Changed { backup_written: true }));
        assert_eq!(fs::read_to_string(&hosts).unwrap(), format!("127.0.0.1 localhost\r\n{BLOCK}\r\n"));
        assert_eq!(fs::read_to_string(d.join("hosts.wincommander-policy.bak")).unwrap(), "127.0.0.1 localhost\r\n");
        assert!(leftovers(&d).is_empty());
    }

    #[test]
    fn applying_twice_is_a_no_op_and_removal_restores_the_original() {
        let d = dir("idem");
        let hosts = d.join("hosts");
        fs::write(&hosts, "1.1.1.1 keep.me\r\n").unwrap();
        apply(&hosts, Some(BLOCK)).unwrap();
        assert_eq!(apply(&hosts, Some(BLOCK)), Ok(Applied::Unchanged));
        apply(&hosts, None).unwrap();
        assert_eq!(fs::read_to_string(&hosts).unwrap(), "1.1.1.1 keep.me\r\n");
        assert_eq!(apply(&hosts, None), Ok(Applied::Unchanged));
    }

    #[test]
    fn a_missing_file_is_created_only_when_there_is_a_block() {
        let d = dir("missing");
        let hosts = d.join("hosts");
        assert_eq!(apply(&hosts, None), Ok(Applied::Unchanged));
        assert!(!hosts.exists());
        assert_eq!(apply(&hosts, Some(BLOCK)), Ok(Applied::Changed { backup_written: false }));
        assert!(hosts.exists());
    }

    #[test]
    fn a_missing_folder_is_reported_and_nothing_is_created() {
        let d = dir("nofolder");
        assert_eq!(apply(&d.join("etc").join("hosts"), Some(BLOCK)), Err(FileError::NoFolder));
        assert!(!d.join("etc").exists());
    }

    #[test]
    fn a_read_only_file_is_left_alone_and_reported_but_no_change_is_still_fine() {
        let d = dir("readonly");
        let hosts = d.join("hosts");
        fs::write(&hosts, "a b\r\n").unwrap();
        let mut perms = fs::metadata(&hosts).unwrap().permissions();
        perms.set_readonly(true);
        fs::set_permissions(&hosts, perms.clone()).unwrap();
        assert_eq!(apply(&hosts, Some(BLOCK)), Err(FileError::ReadOnly));
        assert_eq!(apply(&hosts, None), Ok(Applied::Unchanged));
        assert_eq!(fs::read_to_string(&hosts).unwrap(), "a b\r\n");
        assert!(leftovers(&d).is_empty());
        #[allow(clippy::permissions_set_readonly_false)]
        perms.set_readonly(false);
        fs::set_permissions(&hosts, perms).unwrap();
    }

    #[test]
    fn a_partial_block_or_a_non_utf8_file_is_refused_untouched() {
        let d = dir("bad");
        let hosts = d.join("hosts");
        let partial = "x y\r\n# WINCOMMANDER_POLICY_BLOCKLIST_START\r\n0.0.0.0 half.example.com\r\n";
        fs::write(&hosts, partial).unwrap();
        assert_eq!(apply(&hosts, Some(BLOCK)), Err(FileError::DamagedBlock));
        assert_eq!(apply(&hosts, None), Err(FileError::DamagedBlock));
        assert_eq!(fs::read_to_string(&hosts).unwrap(), partial);
        fs::write(&hosts, [b'a', b' ', 0xE9, b'\n']).unwrap();
        assert_eq!(apply(&hosts, Some(BLOCK)), Err(FileError::NotUtf8));
        assert_eq!(fs::read(&hosts).unwrap(), [b'a', b' ', 0xE9, b'\n']);
    }

    #[test]
    fn an_oversized_file_is_refused() {
        let d = dir("big");
        let hosts = d.join("hosts");
        fs::write(&hosts, vec![b'#'; (MAX_BYTES + 1) as usize]).unwrap();
        assert_eq!(apply(&hosts, Some(BLOCK)), Err(FileError::TooLarge));
    }

    #[test]
    fn a_hosts_path_that_is_a_directory_is_an_error_not_a_panic() {
        let d = dir("isdir");
        fs::create_dir(d.join("hosts")).unwrap();
        assert!(matches!(apply(&d.join("hosts"), Some(BLOCK)), Err(FileError::Io(_))));
    }
}
