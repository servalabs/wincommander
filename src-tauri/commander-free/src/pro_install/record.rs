// SPDX-License-Identifier: AGPL-3.0-or-later
//! Give an already-installed Pro image the record the service requires.
//!
//! The service starts Pro as SYSTEM only when the image's fresh SHA-256 is a
//! release pin or the `sha256` in `wincommander-pro.json`, a file only an
//! administrator can write. Installs made before that record existed, or by
//! other means, have none. An elevated process (the installer's post-install
//! step, or the app started as administrator) calls this: it hashes the image
//! through a handle that denies writers and writes the record only for a
//! folder and file a standard user cannot have changed, and only when this
//! build already trusts the hash. The service never writes the record.

use super::{pro_install_metadata_path, ProInstallMetadata};
use crate::paths::machine_security::{handle_is_admin_only, OBJECT_WRITE_MASK};
use sha2::{Digest, Sha256};
use std::{fs::File, io::Read, os::windows::fs::OpenOptionsExt, path::Path};
use windows_sys::Win32::Storage::FileSystem::{FILE_FLAG_OPEN_REPARSE_POINT, FILE_SHARE_READ};

const VERIFY_FLAG: &str = "--verify-pro-install";

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum RecordOutcome {
    NoPro,
    AlreadyRecorded,
    Recorded,
    /// Pro is present but this build has no proof for its hash.
    Unverified(String),
    /// A reinstall or update owns the image right now.
    Busy,
}

#[derive(Debug, PartialEq, Eq)]
enum Decision {
    Keep,
    Write,
    Refuse,
}

/// A record naming this exact hash stays; otherwise only a hash this build
/// already pins is recorded.
fn decide(recorded: Option<&str>, actual: &str, release_pinned: bool) -> Decision {
    if recorded.is_some_and(|hash| hash.eq_ignore_ascii_case(actual)) {
        Decision::Keep
    } else if release_pinned {
        Decision::Write
    } else {
        Decision::Refuse
    }
}

fn pin_admin_only(path: &Path) -> Result<Option<File>, String> {
    let file = match std::fs::OpenOptions::new()
        .read(true)
        .share_mode(FILE_SHARE_READ)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
        .open(path)
    {
        Ok(file) => file,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(format!("cannot open {}: {error}", path.display())),
    };
    let metadata = file.metadata().map_err(|error| error.to_string())?;
    let linked = std::os::windows::fs::MetadataExt::file_attributes(&metadata) & 0x400 != 0;
    if !metadata.is_file() || linked || !handle_is_admin_only(&file, OBJECT_WRITE_MASK)? {
        return Err(format!("{} is not an administrator-only file", path.display()));
    }
    Ok(Some(file))
}

fn sha256_hex(mut file: &File) -> Result<String, String> {
    let mut digest = Sha256::new();
    let mut buffer = vec![0u8; 64 * 1024];
    loop {
        let read = file.read(&mut buffer).map_err(|error| error.to_string())?;
        if read == 0 {
            break;
        }
        digest.update(&buffer[..read]);
    }
    Ok(digest.finalize().iter().map(|byte| format!("{byte:02x}")).collect())
}

fn recorded_hash(record: &Path) -> Option<String> {
    let mut file = pin_admin_only(record).ok()??;
    let mut bytes = Vec::new();
    (&mut file).take(256 * 1024).read_to_end(&mut bytes).ok()?;
    Some(serde_json::from_slice::<ProInstallMetadata>(&bytes).ok()?.sha256)
}

pub(crate) fn ensure_install_record() -> Result<RecordOutcome, String> {
    if !crate::startup_elevation::is_current_process_elevated() {
        return Err("administrator rights are required to record the Pro install".into());
    }
    // Resolving the path repairs a non-administrator `bin` first.
    let image_path = super::pro_install_path()?;
    let Some(image) = pin_admin_only(&image_path)? else {
        return Ok(RecordOutcome::NoPro);
    };
    let Ok(_reservation) = super::update_guard::reserve_install(&image_path) else {
        return Ok(RecordOutcome::Busy);
    };
    let actual = sha256_hex(&image)?;
    let record_path = pro_install_metadata_path()?;
    let pinned = crate::sidecar::pro_hash_is_accepted(&actual);
    match decide(recorded_hash(&record_path).as_deref(), &actual, pinned) {
        Decision::Keep => Ok(RecordOutcome::AlreadyRecorded),
        Decision::Refuse => Ok(RecordOutcome::Unverified(actual)),
        Decision::Write => {
            super::write_pro_install_metadata(
                super::read_pro_file_version(&image_path),
                &actual,
                super::ProReleaseProof::default(),
            )?;
            Ok(RecordOutcome::Recorded)
        }
    }
}

/// `--verify-pro-install`, run by the installer after the files are laid down.
/// Exit codes: 0 done or nothing to do, 3 Pro present but not verifiable,
/// 5 not administrator, 6 error.
pub fn run_verify_pro_install_if_requested(args: &[String]) -> Option<i32> {
    if args.first().map(String::as_str) != Some(VERIFY_FLAG) {
        return None;
    }
    if args.len() != 1 {
        eprintln!("{VERIFY_FLAG} takes no arguments");
        return Some(2);
    }
    if !crate::startup_elevation::is_current_process_elevated() {
        eprintln!("{VERIFY_FLAG} requires administrator rights");
        return Some(5);
    }
    let code = match ensure_install_record() {
        Ok(outcome) => report(&outcome),
        Err(error) => {
            eprintln!("Pro install record: {error}");
            6
        }
    };
    for failure in crate::paths::machine_security::repair_failures() {
        eprintln!("machine folder repair: {failure}");
    }
    Some(code)
}

fn report(outcome: &RecordOutcome) -> i32 {
    match outcome {
        RecordOutcome::Unverified(hash) => {
            eprintln!(
                "Pro ({}) is installed but is not a release this build trusts; reinstall Pro from Settings to repair vault access",
                &hash[..hash.len().min(12)]
            );
            3
        }
        _ => 0,
    }
}

/// Elevated app start: do the same off the UI thread. An install made
/// outside WinCommander otherwise leaves the vault service refusing Pro.
pub(crate) fn verify_in_background() {
    if !crate::startup_elevation::is_current_process_elevated() {
        return;
    }
    std::thread::spawn(|| match ensure_install_record() {
        Ok(RecordOutcome::Unverified(hash)) => crate::log_message(
            "warn",
            &format!(
                "[ProInstall] installed Pro ({}) is not a release this build trusts, so the vault service will not start it; reinstall Pro from Settings",
                &hash[..hash.len().min(12)]
            ),
        ),
        Ok(RecordOutcome::Recorded) => crate::log_message("info", "[ProInstall] recorded the installed Pro image for the vault service"),
        Ok(_) => {}
        Err(error) => crate::log_message("warn", &format!("[ProInstall] could not verify the installed Pro image: {error}")),
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_matching_record_is_kept_whatever_the_pin() {
        let hash = "ab".repeat(32);
        assert_eq!(decide(Some(&hash.to_uppercase()), &hash, false), Decision::Keep);
    }

    #[test]
    fn an_unrecorded_image_is_written_only_when_this_build_pins_it() {
        let hash = "ab".repeat(32);
        assert_eq!(decide(None, &hash, true), Decision::Write);
        assert_eq!(decide(None, &hash, false), Decision::Refuse);
        // A record for another image never vouches for this one.
        assert_eq!(decide(Some(&"cd".repeat(32)), &hash, false), Decision::Refuse);
        assert_eq!(decide(Some(&"cd".repeat(32)), &hash, true), Decision::Write);
    }

    #[test]
    fn only_the_bare_flag_runs_the_helper() {
        assert_eq!(run_verify_pro_install_if_requested(&[]), None);
        assert_eq!(run_verify_pro_install_if_requested(&["--focus".into()]), None);
        assert_eq!(run_verify_pro_install_if_requested(&[VERIFY_FLAG.into(), "extra".into()]), Some(2));
    }

    #[test]
    fn a_user_planted_image_in_a_user_owned_folder_is_never_recorded() {
        let dir = tempfile::tempdir().unwrap();
        let image = dir.path().join("wincommander-pro.exe");
        std::fs::write(&image, b"planted").unwrap();
        assert!(pin_admin_only(&image).is_err(), "a standard user's file must not pass");
        assert!(recorded_hash(&dir.path().join("wincommander-pro.json")).is_none());
        std::fs::write(dir.path().join("wincommander-pro.json"), br#"{"version":null,"sha256":"00"}"#).unwrap();
        assert!(recorded_hash(&dir.path().join("wincommander-pro.json")).is_none(), "an editable record is ignored");
    }

    #[test]
    fn an_absent_image_means_no_pro() {
        let dir = tempfile::tempdir().unwrap();
        assert!(pin_admin_only(&dir.path().join("absent.exe")).unwrap().is_none());
    }

    #[test]
    fn unverified_pro_is_reported_with_a_distinct_exit_code() {
        assert_eq!(report(&RecordOutcome::Unverified("a".repeat(64))), 3);
        assert_eq!(report(&RecordOutcome::Recorded), 0);
    }
}
