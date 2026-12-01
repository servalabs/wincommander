// SPDX-License-Identifier: AGPL-3.0-or-later
//! Pin the fixed Pro image before the service starts it.
//!
//! A standard user can create folders under ProgramData. If one pre-created
//! `WinCommander\bin` (or kept write access to it), the image the service runs
//! as SYSTEM would be theirs. Before every launch the image is therefore
//! opened without write/delete sharing, the file and each parent up to
//! ProgramData must be administrator-owned with no non-administrator write
//! access, and its fresh SHA-256 must equal a release pin or the hash the
//! elevated installer recorded after verifying the signed release manifest.
//! The open handle is held until the started process has been verified, so
//! the checked bytes are the bytes that run.

use std::{
    fs::File,
    io::Read,
    os::windows::fs::{MetadataExt, OpenOptionsExt},
    path::Path,
};
use windows_sys::Win32::Storage::FileSystem::{
    FILE_ATTRIBUTE_REPARSE_POINT, FILE_FLAG_OPEN_REPARSE_POINT, FILE_SHARE_READ,
};

const ACCEPTED_PRO_SHA256_CURRENT: Option<&str> = option_env!("WINCMD_PRO_SHA256_CURRENT");
const ACCEPTED_PRO_SHA256_PREVIOUS: Option<&str> = option_env!("WINCMD_PRO_SHA256_PREVIOUS");
/// Written by `commander-free::pro_install` next to the image, only after the
/// signed release manifest bound this hash.
const INSTALL_RECORD_NAME: &str = "wincommander-pro.json";
const MAX_INSTALL_RECORD_BYTES: u64 = 256 * 1024;

pub(crate) struct PinnedProImage {
    _file: File,
    sha256: String,
}

impl PinnedProImage {
    pub(crate) fn matches(&self, connected_sha256: &str) -> bool {
        self.sha256.eq_ignore_ascii_case(connected_sha256)
    }
}

/// Errors use the broker's existing transport reason strings.
pub(crate) fn pin(path: &Path) -> Result<PinnedProImage, &'static str> {
    let program_data = crate::system_paths::program_data_dir().map_err(|_| "broker_unavailable")?;
    verify_parents(path, &program_data)?;
    let file = open_locked(path)?;
    crate::peer_auth_deployment_acl::verify_file_handle(&file).map_err(|_| "broker_rejected")?;
    let sha256 = hash(&file).ok_or("broker_unavailable")?;
    // Debug services run a locally built `.dev` payload that has no release
    // pin or install record; ownership and ACL checks above still apply.
    if !cfg!(debug_assertions) && !hash_is_accepted(&sha256, &install_record_sha256(path)) {
        // The service never writes the record; an administrator-run WinCommander does.
        eprintln!(
            "[wincommander-svc] Pro image is not a pinned release and has no administrator-written install record for its hash; start WinCommander as administrator once, or reinstall Pro from Settings"
        );
        return Err("broker_rejected");
    }
    Ok(PinnedProImage { _file: file, sha256 })
}

fn verify_parents(path: &Path, program_data: &Path) -> Result<(), &'static str> {
    let mut reached_root = false;
    for parent in path.ancestors().skip(1) {
        if same_path(parent, program_data) {
            reached_root = true;
            break;
        }
        crate::peer_auth_deployment_acl::verify_component(parent).map_err(|_| "broker_rejected")?;
    }
    reached_root.then_some(()).ok_or("broker_rejected")
}

fn same_path(left: &Path, right: &Path) -> bool {
    let normalize = |path: &Path| path.to_string_lossy().trim_end_matches('\\').to_ascii_lowercase();
    normalize(left) == normalize(right)
}

fn open_locked(path: &Path) -> Result<File, &'static str> {
    let file = std::fs::OpenOptions::new()
        .read(true)
        // Read sharing only: nobody can write, rename or delete the image
        // while it is pinned (rename needs DELETE access).
        .share_mode(FILE_SHARE_READ)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
        .open(path)
        .map_err(|error| match error.kind() {
            std::io::ErrorKind::NotFound => "pro_not_installed",
            _ => "broker_unavailable",
        })?;
    let metadata = file.metadata().map_err(|_| "broker_unavailable")?;
    if !metadata.is_file() || metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
        return Err("broker_rejected");
    }
    Ok(file)
}

fn hash(mut file: &File) -> Option<String> {
    use sha2::{Digest, Sha256};
    let mut digest = Sha256::new();
    let mut buffer = vec![0u8; 64 * 1024];
    loop {
        let read = file.read(&mut buffer).ok()?;
        if read == 0 {
            break;
        }
        digest.update(&buffer[..read]);
    }
    Some(digest.finalize().iter().map(|byte| format!("{byte:02x}")).collect())
}

/// The record is trusted only because it sits in the same verified,
/// administrator-only directory and is itself administrator-only.
fn install_record_sha256(image: &Path) -> Option<String> {
    let record = image.with_file_name(INSTALL_RECORD_NAME);
    let file = open_locked(&record).ok()?;
    crate::peer_auth_deployment_acl::verify_file_handle(&file).ok()?;
    let mut bytes = Vec::new();
    (&file).take(MAX_INSTALL_RECORD_BYTES + 1).read_to_end(&mut bytes).ok()?;
    if bytes.len() as u64 > MAX_INSTALL_RECORD_BYTES {
        return None;
    }
    recorded_sha256(&bytes)
}

fn recorded_sha256(bytes: &[u8]) -> Option<String> {
    let value: serde_json::Value = serde_json::from_slice(bytes).ok()?;
    let hash = value.get("sha256")?.as_str()?;
    (hash.len() == 64 && hash.bytes().all(|byte| byte.is_ascii_hexdigit())).then(|| hash.to_ascii_lowercase())
}

fn hash_is_accepted(actual: &str, recorded: &Option<String>) -> bool {
    let pinned = |expected: Option<&str>| {
        expected.is_some_and(|expected| !expected.trim().is_empty() && expected.trim().eq_ignore_ascii_case(actual))
    };
    pinned(ACCEPTED_PRO_SHA256_CURRENT)
        || pinned(ACCEPTED_PRO_SHA256_PREVIOUS)
        || recorded.as_deref().is_some_and(|recorded| recorded.eq_ignore_ascii_case(actual))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn image_must_match_the_recorded_install_hash() {
        let actual = "a".repeat(64);
        assert!(hash_is_accepted(&actual, &Some(actual.to_uppercase())));
        assert!(!hash_is_accepted(&actual, &Some("b".repeat(64))));
        assert!(!hash_is_accepted(&actual, &None));
    }

    #[test]
    fn install_record_hash_must_be_well_formed() {
        let good = format!(r#"{{"version":"3.6.9","sha256":"{}"}}"#, "AB".repeat(32));
        assert_eq!(recorded_sha256(good.as_bytes()), Some("ab".repeat(32)));
        assert_eq!(recorded_sha256(br#"{"sha256":"abc"}"#), None);
        assert_eq!(recorded_sha256(format!(r#"{{"sha256":"{}"}}"#, "zz".repeat(32)).as_bytes()), None);
        assert_eq!(recorded_sha256(b"not json"), None);
    }

    #[test]
    fn parents_outside_program_data_are_refused() {
        let root = Path::new(r"C:\ProgramData");
        assert_eq!(
            verify_parents(Path::new(r"C:\Users\Public\bin\wincommander-pro.exe"), root),
            Err("broker_rejected")
        );
    }

    #[test]
    fn user_created_parent_is_refused() {
        // A folder created by this (non-SYSTEM) test process under a temp
        // root is owned by the test user, exactly like a pre-created bin.
        let temp = tempfile_dir();
        let bin = temp.join("bin");
        std::fs::create_dir_all(&bin).unwrap();
        let image = bin.join("wincommander-pro.exe");
        std::fs::write(&image, b"planted").unwrap();
        assert_eq!(verify_parents(&image, &temp), Err("broker_rejected"));
        let _ = std::fs::remove_dir_all(&temp);
    }

    #[test]
    fn pinned_image_cannot_be_replaced_or_deleted() {
        let temp = tempfile_dir();
        let image = temp.join("image.exe");
        std::fs::write(&image, b"original").unwrap();
        let pinned = open_locked(&image).unwrap();
        assert!(std::fs::OpenOptions::new().write(true).open(&image).is_err());
        assert!(std::fs::remove_file(&image).is_err());
        assert!(std::fs::rename(&image, temp.join("moved.exe")).is_err());
        assert_eq!(hash(&pinned).unwrap().len(), 64);
        drop(pinned);
        let _ = std::fs::remove_dir_all(&temp);
    }

    #[test]
    fn an_editable_install_record_is_ignored() {
        // Created by this process under a temp root: user-owned, so it is
        // exactly a record a standard user could have written.
        let temp = tempfile_dir();
        let image = temp.join("wincommander-pro.exe");
        std::fs::write(&image, b"planted").unwrap();
        std::fs::write(
            temp.join(INSTALL_RECORD_NAME),
            format!(r#"{{"sha256":"{}"}}"#, "ab".repeat(32)),
        )
        .unwrap();
        assert_eq!(install_record_sha256(&image), None);
        let _ = std::fs::remove_dir_all(&temp);
    }

    #[test]
    fn a_record_for_another_image_does_not_accept_this_one() {
        let recorded = Some("cd".repeat(32));
        assert!(!hash_is_accepted(&"ab".repeat(32), &recorded));
    }

    #[test]
    fn a_missing_image_is_reported_as_not_installed() {
        let temp = tempfile_dir();
        assert_eq!(open_locked(&temp.join("absent.exe")).err(), Some("pro_not_installed"));
        let _ = std::fs::remove_dir_all(&temp);
    }

    fn tempfile_dir() -> std::path::PathBuf {
        let path = std::env::temp_dir().join(format!("wc-pro-pin-{}", uuid::Uuid::new_v4().simple()));
        std::fs::create_dir_all(&path).unwrap();
        path
    }
}
