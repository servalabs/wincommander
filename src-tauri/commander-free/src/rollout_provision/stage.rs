// SPDX-License-Identifier: AGPL-3.0-or-later
// Copy a file from the rollout share to a protected local path while hashing the COPY. The copy is
// what gets run, so a swap on the share after this point changes nothing.

use crate::rollout_update::StageError;
use sha2::{Digest, Sha256};
use std::io::{Read, Write};
use std::path::Path;

/// Creates `dest` (it must not exist), writes at most `max_bytes` of `src` into it and keeps it only
/// when the SHA-256 of the written bytes equals `expected_sha256` (lower-case hex).
pub fn copy_and_verify(src: &Path, dest: &Path, expected_sha256: &str, max_bytes: u64) -> Result<(), StageError> {
    if dest.exists() {
        return Err(StageError::Io);
    }
    let result = copy_inner(src, dest, expected_sha256, max_bytes);
    if result.is_err() {
        let _ = std::fs::remove_file(dest);
    }
    result
}

fn copy_inner(src: &Path, dest: &Path, expected_sha256: &str, max_bytes: u64) -> Result<(), StageError> {
    let mut input = std::fs::File::open(src).map_err(|_| StageError::Io)?;
    let mut output = std::fs::OpenOptions::new().write(true).create_new(true).open(dest).map_err(|_| StageError::Io)?;
    let mut hasher = Sha256::new();
    let mut buffer = vec![0u8; 256 * 1024];
    let mut total = 0u64;
    loop {
        let read = input.read(&mut buffer).map_err(|_| StageError::Io)?;
        if read == 0 {
            break;
        }
        total += read as u64;
        if total > max_bytes {
            return Err(StageError::HashMismatch);
        }
        hasher.update(&buffer[..read]);
        output.write_all(&buffer[..read]).map_err(|_| StageError::Io)?;
    }
    output.sync_all().map_err(|_| StageError::Io)?;
    if hex::encode(hasher.finalize()).eq_ignore_ascii_case(expected_sha256) {
        Ok(())
    } else {
        Err(StageError::HashMismatch)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sha(bytes: &[u8]) -> String {
        hex::encode(Sha256::digest(bytes))
    }

    #[test]
    fn a_matching_copy_is_kept() {
        let dir = tempfile::tempdir().unwrap();
        let (src, dest) = (dir.path().join("s.exe"), dir.path().join("d.exe"));
        std::fs::write(&src, b"installer bytes").unwrap();
        assert!(copy_and_verify(&src, &dest, &sha(b"installer bytes"), 1024).is_ok());
        assert_eq!(std::fs::read(&dest).unwrap(), b"installer bytes");
    }

    #[test]
    fn a_tampered_file_is_deleted_and_reported_as_a_hash_mismatch() {
        let dir = tempfile::tempdir().unwrap();
        let (src, dest) = (dir.path().join("s.exe"), dir.path().join("d.exe"));
        std::fs::write(&src, b"tampered").unwrap();
        assert!(matches!(copy_and_verify(&src, &dest, &sha(b"original"), 1024), Err(StageError::HashMismatch)));
        assert!(!dest.exists(), "an unverified copy must not stay on disk");
    }

    #[test]
    fn an_oversized_file_is_refused_and_removed() {
        let dir = tempfile::tempdir().unwrap();
        let (src, dest) = (dir.path().join("s.exe"), dir.path().join("d.exe"));
        std::fs::write(&src, vec![7u8; 100]).unwrap();
        assert!(copy_and_verify(&src, &dest, &sha(&[7u8; 100]), 10).is_err());
        assert!(!dest.exists());
    }

    #[test]
    fn a_missing_share_file_is_an_io_error_not_a_mismatch() {
        let dir = tempfile::tempdir().unwrap();
        let result = copy_and_verify(&dir.path().join("none.exe"), &dir.path().join("d.exe"), &sha(b""), 10);
        assert!(matches!(result, Err(StageError::Io)));
    }

    #[test]
    fn an_existing_destination_is_never_overwritten() {
        let dir = tempfile::tempdir().unwrap();
        let (src, dest) = (dir.path().join("s.exe"), dir.path().join("d.exe"));
        std::fs::write(&src, b"x").unwrap();
        std::fs::write(&dest, b"planted").unwrap();
        assert!(copy_and_verify(&src, &dest, &sha(b"x"), 10).is_err());
        assert_eq!(std::fs::read(&dest).unwrap(), b"planted");
    }
}
