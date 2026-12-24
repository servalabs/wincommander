// SPDX-License-Identifier: AGPL-3.0-or-later
// The rollout folder and its secrets. A standard user can pre-create a ProgramData folder and then
// owns it (WRITE_DAC, links, hard links), so allow-rules alone prove nothing: a folder is used only
// when its OWNER is SYSTEM or Administrators and no other account holds a right in it, and an
// elevated process takes over one that fails. A file is trusted only when plain, single-link, owned
// by SYSTEM/Administrators with no foreign write right (a secret: no foreign right at all). CREATOR
// OWNER is never trusted. Everything runs over `ProtectedFs`, so tests use a fake disk.

use super::ports::FileRead;
use crate::paths::machine_security::FolderTrust;
use std::path::Path;
#[cfg(windows)]
use std::path::PathBuf;

/// What the secret writer and the trusted reader need from the disk. `private` = SYSTEM and
/// Administrators only, with no right for anyone else (secrets); otherwise foreign accounts may
/// read but not write.
pub(crate) trait ProtectedFs {
    /// Owner, rights and type of a folder, read through one handle that does not follow links.
    /// `Untrusted` also covers a link or a file squatting on the name.
    fn dir_trust(&mut self, path: &Path, private: bool) -> Result<FolderTrust, String>;
    /// Elevated or SYSTEM: allowed to take a folder over.
    fn may_repair(&self) -> bool;
    fn create_dir(&mut self, path: &Path) -> Result<(), String>;
    /// Reset owner and rights through a handle, delete links and every child that was not already
    /// administrator-only. Never follows a link.
    fn repair_dir(&mut self, path: &Path, private: bool) -> Result<(), String>;
    /// Opens without following a final link, checks the same handle (plain file, one link, trusted
    /// owner and rights), then reads at most `max` bytes.
    fn read_protected(&mut self, path: &Path, private: bool, max: usize) -> FileRead;
    /// `CREATE_NEW`: fails when anything, a link included, is already there.
    fn create_new(&mut self, path: &Path, bytes: &[u8]) -> Result<(), String>;
    /// Administrator owner and administrator-only rights on a file this process just wrote.
    fn adopt_file(&mut self, path: &Path, private: bool) -> Result<(), String>;
    /// Whether the entry at `path` is something other than a plain file (a link, a folder).
    fn is_plain_file_or_missing(&mut self, path: &Path) -> bool;
    fn rename(&mut self, from: &Path, to: &Path) -> Result<(), String>;
    /// Removes the entry itself; a link is removed, never its target.
    fn remove(&mut self, path: &Path) -> Result<(), String>;
}

/// Verify a folder, create it when missing, and take it over when it fails the check. A folder
/// this process cannot take over is refused, never used.
pub(crate) fn ensure_dir(fs: &mut dyn ProtectedFs, path: &Path, private: bool) -> Result<(), String> {
    match fs.dir_trust(path, private)? {
        FolderTrust::AdminOnly => return Ok(()),
        FolderTrust::Missing => {
            fs.create_dir(path).map_err(|e| format!("cannot create {}: {e}", path.display()))?;
        }
        FolderTrust::Untrusted => {}
    }
    // A new folder inherits its parent's rights (Users may read), so it is locked before use too.
    match fs.dir_trust(path, private)? {
        FolderTrust::AdminOnly => Ok(()),
        _ if !fs.may_repair() => Err(format!(
            "{} is not owned by an administrator or is open to other accounts; run once as administrator to repair it",
            path.display()
        )),
        _ => {
            fs.repair_dir(path, private)?;
            match fs.dir_trust(path, private)? {
                FolderTrust::AdminOnly => Ok(()),
                _ => Err(format!("{} is still not administrator-only after repair", path.display())),
            }
        }
    }
}

pub(crate) const PRIVATE_SUBDIR: &str = "private";

/// Writes a secret file at `dir\name` so it is never readable by another account, not even
/// between the write and the permission change, and never written through a link.
///
/// The temp file is created with `CREATE_NEW` inside `dir\private` (itself verified owner and all),
/// given the administrator owner, verified, and renamed into place. A rename keeps the file's own
/// permissions. Anything already at `dir\name` that is a link is removed first (the link, never its
/// target); a plain file is replaced.
pub(crate) fn write_secret(fs: &mut dyn ProtectedFs, dir: &Path, name: &str, bytes: &[u8], unique: &str) -> Result<(), String> {
    ensure_dir(fs, dir, true)?;
    let private_dir = dir.join(PRIVATE_SUBDIR);
    ensure_dir(fs, &private_dir, true)?;
    let temp = private_dir.join(format!("{unique}.tmp"));
    let dest = dir.join(name);
    let outcome = place(fs, &temp, &dest, bytes);
    if outcome.is_err() {
        let _ = fs.remove(&temp);
    }
    outcome
}

fn place(fs: &mut dyn ProtectedFs, temp: &Path, dest: &Path, bytes: &[u8]) -> Result<(), String> {
    fs.create_new(temp, bytes)?;
    fs.adopt_file(temp, true)?;
    if !matches!(fs.read_protected(temp, true, bytes.len() + 1), FileRead::Data(_)) {
        return Err("the temporary secret file is not trusted".into());
    }
    if !fs.is_plain_file_or_missing(dest) {
        fs.remove(dest)?;
    }
    fs.rename(temp, dest)?;
    if matches!(fs.read_protected(dest, true, bytes.len() + 1), FileRead::Data(_)) {
        Ok(())
    } else {
        let _ = fs.remove(dest);
        Err("the secret file is not trusted after it was stored".into())
    }
}

/// Writes a non-secret rollout file (marker, state, result) with the administrator owner so the
/// trusted reader accepts it. The folder is verified first.
pub(crate) fn write_plain(
    fs: &mut dyn ProtectedFs,
    dir: &Path,
    name: &str,
    bytes: &[u8],
    store: impl FnOnce(&Path, &[u8]) -> Result<(), String>,
) -> Result<(), String> {
    ensure_dir(fs, dir, true)?;
    let dest = dir.join(name);
    if !fs.is_plain_file_or_missing(&dest) {
        fs.remove(&dest)?;
    }
    store(&dest, bytes)?;
    fs.adopt_file(&dest, true)
}

/// A rollout file's content when, and only when, it is trustworthy. Anything else (a link, a hard
/// link, the wrong owner, rights for other accounts, too large) is `Untrusted`: the caller must
/// ignore it and say so, never act on it.
pub(crate) fn read_trusted(fs: &mut dyn ProtectedFs, dir: &Path, name: &str, private: bool, max: usize) -> FileRead {
    fs.read_protected(&dir.join(name), private, max)
}

#[cfg(windows)]
pub(crate) use real::RealFs;

#[cfg(windows)]
mod real {
    use super::*;
    use crate::paths::machine_security as ms;
    use std::io::{Read, Write};
    use std::os::windows::fs::OpenOptionsExt;

    const OPEN_REPARSE_POINT: u32 = 0x0020_0000;
    const SHARE_READ_WRITE: u32 = 0x3;

    pub(crate) struct RealFs;

    fn open_read(path: &Path) -> std::io::Result<std::fs::File> {
        // Read and write sharing only: nobody can delete or swap the file while it is checked.
        std::fs::OpenOptions::new().read(true).share_mode(SHARE_READ_WRITE).custom_flags(OPEN_REPARSE_POINT).open(path)
    }

    impl ProtectedFs for RealFs {
        fn dir_trust(&mut self, path: &Path, private: bool) -> Result<FolderTrust, String> {
            ms::inspect_dir(path, !private)
        }

        fn may_repair(&self) -> bool {
            ms::can_repair()
        }

        fn create_dir(&mut self, path: &Path) -> Result<(), String> {
            std::fs::create_dir(path).map_err(|e| e.to_string())
        }

        fn repair_dir(&mut self, path: &Path, private: bool) -> Result<(), String> {
            ms::repair_dir(path, !private)
        }

        fn read_protected(&mut self, path: &Path, private: bool, max: usize) -> FileRead {
            let file = match open_read(path) {
                Ok(file) => file,
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => return FileRead::Missing,
                Err(_) => return FileRead::Untrusted,
            };
            if !ms::file_is_trusted(&file, private) {
                return FileRead::Untrusted;
            }
            let mut bytes = Vec::new();
            match file.take(max as u64 + 1).read_to_end(&mut bytes) {
                Ok(_) if bytes.len() <= max => FileRead::Data(bytes),
                _ => FileRead::Untrusted,
            }
        }

        fn create_new(&mut self, path: &Path, bytes: &[u8]) -> Result<(), String> {
            let mut file = std::fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .share_mode(0)
                .custom_flags(OPEN_REPARSE_POINT)
                .open(path)
                .map_err(|e| e.to_string())?;
            file.write_all(bytes).and_then(|()| file.sync_all()).map_err(|e| e.to_string())
        }

        fn adopt_file(&mut self, path: &Path, private: bool) -> Result<(), String> {
            ms::adopt_admin_file(path, !private)
        }

        fn is_plain_file_or_missing(&mut self, path: &Path) -> bool {
            use std::os::windows::fs::MetadataExt;
            const REPARSE_POINT: u32 = 0x400;
            match std::fs::symlink_metadata(path) {
                Ok(meta) => meta.is_file() && meta.file_attributes() & REPARSE_POINT == 0,
                Err(e) => e.kind() == std::io::ErrorKind::NotFound,
            }
        }

        fn rename(&mut self, from: &Path, to: &Path) -> Result<(), String> {
            std::fs::rename(from, to).map_err(|e| e.to_string())
        }

        fn remove(&mut self, path: &Path) -> Result<(), String> {
            let meta = match std::fs::symlink_metadata(path) {
                Ok(meta) => meta,
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
                Err(e) => return Err(e.to_string()),
            };
            // `remove_dir` on a directory link removes the link; it never recurses into the target.
            let result = if meta.is_dir() { std::fs::remove_dir(path) } else { std::fs::remove_file(path) };
            result.map_err(|e| e.to_string())
        }
    }
}

/// The rollout folder, verified from the machine root down (created and taken over when elevated).
#[cfg(windows)]
pub(crate) fn ensure_rollout_dir() -> Result<PathBuf, String> {
    use crate::paths::machine_security as ms;
    // The machine root goes first: while a standard user owns it, they can swap the folder below it.
    let root = crate::paths::machine_data_dir()?;
    ms::require_admin_only_dir(&root)?;
    let dir = super::markers::rollout_dir()?;
    if dir.parent() != Some(root.as_path()) {
        return Err("the rollout folder is not directly below the machine data folder".into());
    }
    ensure_dir(&mut RealFs, &dir, true)?;
    Ok(dir)
}
