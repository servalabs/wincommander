// SPDX-License-Identifier: AGPL-3.0-or-later
//! F6 Phase-1, Piece 2 — Token + pubkey write helper.
//!
//! Writes the two files the USB wipe environment needs onto the USB control
//! area at provisioning / distress-trigger time:
//!
//! ```text
//! <usb_root>/wipe/token.txt   — signed wipe-auth wire token (UTF-8 text)
//! <usb_root>/wipe/pubkey.bin  — 32 raw bytes of the Ed25519 verifying key
//! ```
//!
//! # What this does
//!
//! * Creates `<usb_root>/wipe/` if it does not exist.
//! * Writes `token.txt` (the wire string from `wipe_auth::issue_wipe_token`).
//! * Writes `pubkey.bin` (the 32 raw bytes from `wipe_auth::verifying_key_to_bytes`).
//!
//! # What this does NOT do
//!
//! * It does NOT call any crypto-erase.
//! * It does NOT set `BootNext`.
//! * It does NOT trigger a reboot.
//! * It does NOT issue the token itself — the caller provides the pre-issued
//!   token string so the signing key never has to cross the module boundary.
//!
//! The write is a plain filesystem operation — it is REVERSIBLE (delete the
//! files to undo), safe (no system-level side effects), and idempotent
//! (writing the same token twice leaves the same file on disk).
//!
//! # File layout rationale
//!
//! The `wipe/` subdirectory groups both files so the USB-side initramfs can
//! mount the control partition and check for `wipe/token.txt` in one stat.
//! The verifying key is written at provisioning time so the initramfs never
//! needs to network-fetch it.

use std::path::{Path, PathBuf};

use ed25519_dalek::VerifyingKey;

use crate::wipe_auth::{verify_wipe_token_scoped, verifying_key_to_bytes};
use crate::wipe_host_id::HostDeviceId;

/// The control subdirectory inside the USB root.
const WIPE_DIR: &str = "wipe";
/// Token file name.
const TOKEN_FILE: &str = "token.txt";
/// Verifying-key file name.
const PUBKEY_FILE: &str = "pubkey.bin";

/// Write the wipe token and verifying key to the USB control area.
///
/// # Parameters
/// - `usb_root`      — path to the USB volume root (e.g. `D:\` on Windows or
///   `/mnt/wipe-usb` on Linux).
/// - `token`         — wire token string from `wipe_auth::issue_wipe_token`.
/// - `verifying_key` — the device's provisioning Ed25519 verifying key.
///
/// # Returns
///
/// `Ok(WipeUsbPaths)` with the two absolute paths that were written.
/// `Err(String)` if directory creation or either write fails.
///
/// # Safety
///
/// Callers must validate that `usb_root` is a removable/USB volume before
/// calling.  This function does not validate the mount path.
pub fn write_wipe_token_to_usb(
    usb_root: &Path,
    token: &str,
    verifying_key: &VerifyingKey,
) -> Result<WipeUsbPaths, String> {
    let wipe_dir: PathBuf = usb_root.join(WIPE_DIR);

    // Create the control directory (idempotent).
    std::fs::create_dir_all(&wipe_dir)
        .map_err(|e| format!("create wipe dir '{}': {e}", wipe_dir.display()))?;

    // Write token.txt.
    let token_path = wipe_dir.join(TOKEN_FILE);
    std::fs::write(&token_path, token.as_bytes())
        .map_err(|e| format!("write token to '{}': {e}", token_path.display()))?;

    // Write pubkey.bin (32 raw bytes, no encoding).
    let pubkey_bytes: [u8; 32] = verifying_key_to_bytes(verifying_key);
    let pubkey_path = wipe_dir.join(PUBKEY_FILE);
    std::fs::write(&pubkey_path, pubkey_bytes)
        .map_err(|e| format!("write pubkey to '{}': {e}", pubkey_path.display()))?;

    Ok(WipeUsbPaths {
        token_path,
        pubkey_path,
    })
}

/// Scope manifest file name (beside the token; signed separately).
const SCOPE_FILE: &str = "scope.json";

/// Paths written by [`write_scoped_wipe_token_to_usb`].
#[derive(Debug, Clone)]
pub struct ScopedWipeUsbPaths {
    /// `<usb_root>/wipe/token.txt`
    pub token_path: PathBuf,
    /// `<usb_root>/wipe/pubkey.bin`
    pub pubkey_path: PathBuf,
    /// `<usb_root>/wipe/scope.json`, when a manifest was supplied.
    pub scope_path: Option<PathBuf>,
}

/// Write a scoped wipe token, the verifying key and (optionally) the scope
/// manifest to the USB control area, after checking them against each other.
///
/// Before anything is written the token must verify under `verifying_key`, name
/// `host` (the identifier derived from this machine's firmware), and be
/// current at `now_unix`; and `scope_json` must be acceptable for the scope the
/// token carries (a bound token needs exactly its manifest; a plain token needs
/// some manifest; a full token needs none). If any check fails the volume is
/// left untouched.
///
/// The manifest bytes are written as given; its signature file is produced by
/// the party that signs manifests and is not handled here. A manifest already
/// on the volume is not removed when `scope_json` is `None`.
///
/// Each file is written to a temporary name and renamed, and the token is
/// placed last, so a failure part-way never leaves a token without its key.
///
/// Callers must validate that `usb_root` is the intended removable volume
/// before calling; this function does not.
pub fn write_scoped_wipe_token_to_usb(
    usb_root: &Path,
    token: &str,
    verifying_key: &VerifyingKey,
    host: &HostDeviceId,
    now_unix: i64,
    scope_json: Option<&[u8]>,
) -> Result<ScopedWipeUsbPaths, String> {
    let verified = verify_wipe_token_scoped(token, verifying_key, host, now_unix)
        .map_err(|e| format!("refusing to write wipe token: {e}"))?;
    if !verified.scope.permits_scope_json(scope_json) {
        return Err(
            "refusing to write wipe token: scope manifest does not match the token".to_string(),
        );
    }

    let wipe_dir: PathBuf = usb_root.join(WIPE_DIR);
    std::fs::create_dir_all(&wipe_dir)
        .map_err(|e| format!("create wipe dir '{}': {e}", wipe_dir.display()))?;

    let scope_path = match scope_json {
        Some(bytes) => {
            let path = wipe_dir.join(SCOPE_FILE);
            write_replacing(&path, bytes)?;
            Some(path)
        }
        None => None,
    };
    let pubkey_path = wipe_dir.join(PUBKEY_FILE);
    write_replacing(&pubkey_path, &verifying_key_to_bytes(verifying_key))?;
    let token_path = wipe_dir.join(TOKEN_FILE);
    write_replacing(&token_path, token.as_bytes())?;

    Ok(ScopedWipeUsbPaths {
        token_path,
        pubkey_path,
        scope_path,
    })
}

/// Write to `<path>.tmp`, flush it to the device, then rename over `path`.
/// The caller may restart the machine soon after, so the data is flushed
/// before the rename.
fn write_replacing(path: &Path, bytes: &[u8]) -> Result<(), String> {
    use std::io::Write as _;

    let mut tmp_name = path.as_os_str().to_owned();
    tmp_name.push(".tmp");
    let tmp = PathBuf::from(tmp_name);
    let result = std::fs::File::create(&tmp)
        .and_then(|mut file| {
            file.write_all(bytes)?;
            file.sync_all()
        })
        .and_then(|()| std::fs::rename(&tmp, path))
        .map_err(|e| format!("write '{}': {e}", path.display()));
    if result.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    result
}

/// Absolute paths of the two files written to the USB.
#[derive(Debug, Clone)]
pub struct WipeUsbPaths {
    /// `<usb_root>/wipe/token.txt`
    pub token_path: PathBuf,
    /// `<usb_root>/wipe/pubkey.bin`
    pub pubkey_path: PathBuf,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::wipe_auth::{
        generate_provisioning_keypair, issue_wipe_token, verify_wipe_token,
        verifying_key_from_bytes,
    };
    use tempfile::TempDir;

    const DEVICE: &str = "test-device-f6-p1p2";
    const NOW: i64 = 1_751_000_000;
    const TTL: i64 = 300;

    /// Helper: generate a keypair, issue a token, write to a temp dir.
    fn setup() -> (TempDir, String, VerifyingKey, WipeUsbPaths) {
        let dir = TempDir::new().expect("tempdir");
        let (sk, vk) = generate_provisioning_keypair();
        let token = issue_wipe_token(DEVICE, TTL, NOW, &sk);
        let paths = write_wipe_token_to_usb(dir.path(), &token, &vk)
            .expect("write_wipe_token_to_usb must succeed");
        (dir, token, vk, paths)
    }

    #[test]
    fn creates_wipe_subdirectory() {
        let dir = TempDir::new().expect("tempdir");
        let (sk, vk) = generate_provisioning_keypair();
        let token = issue_wipe_token(DEVICE, TTL, NOW, &sk);

        // The `wipe/` subdir does NOT exist yet.
        let wipe_dir = dir.path().join("wipe");
        assert!(!wipe_dir.exists(), "wipe/ must not exist before write");

        write_wipe_token_to_usb(dir.path(), &token, &vk).expect("write must succeed");

        assert!(wipe_dir.is_dir(), "wipe/ must be created by the write");
    }

    #[test]
    fn pubkey_round_trips_to_verifying_key() {
        let (_dir, _token, vk, paths) = setup();

        // Read raw bytes back from disk.
        let raw: Vec<u8> = std::fs::read(&paths.pubkey_path).expect("read pubkey.bin");
        let raw_arr: [u8; 32] = raw.as_slice().try_into().expect("must be 32 bytes");

        // Reconstruct the verifying key from the raw bytes.
        let reconstructed = verifying_key_from_bytes(&raw_arr)
            .expect("raw bytes from disk must yield a valid VerifyingKey");

        // The reconstructed key must verify the token written to disk.
        let token_on_disk = std::fs::read_to_string(&paths.token_path).expect("read token.txt");
        verify_wipe_token(&token_on_disk, &reconstructed, DEVICE, NOW)
            .expect("token from disk must verify with pubkey from disk");

        // And both keys must match (same public point).
        assert_eq!(vk.to_bytes(), reconstructed.to_bytes());
    }

    #[test]
    fn idempotent_write_overwrites_on_second_call() {
        let dir = TempDir::new().expect("tempdir");
        let (sk, vk) = generate_provisioning_keypair();

        // First write.
        let token1 = issue_wipe_token(DEVICE, TTL, NOW, &sk);
        let paths1 = write_wipe_token_to_usb(dir.path(), &token1, &vk).expect("first write");

        // Second write with a different token (new nonce).
        let token2 = issue_wipe_token(DEVICE, TTL, NOW + 1, &sk);
        write_wipe_token_to_usb(dir.path(), &token2, &vk).expect("second write must not error");

        // The file must contain the SECOND token now.
        let on_disk = std::fs::read_to_string(&paths1.token_path).expect("read");
        assert_eq!(on_disk, token2, "second write must overwrite first");
        assert_ne!(on_disk, token1);
    }

    #[test]
    fn token_path_and_pubkey_path_are_expected_names() {
        let (dir, _token, _vk, paths) = setup();
        let expected_token = dir.path().join("wipe").join("token.txt");
        let expected_pubkey = dir.path().join("wipe").join("pubkey.bin");
        assert_eq!(paths.token_path, expected_token);
        assert_eq!(paths.pubkey_path, expected_pubkey);
    }

    // ── Scoped writer ────────────────────────────────────────────────────
    //
    // The scoped writer checks the token it is about to place on the USB: it
    // must verify under the key it ships with, name this host, and match the
    // scope manifest that goes with it. Nothing is written otherwise.

    use crate::wipe_auth::{issue_wipe_token_scoped, WipeScope};
    use crate::wipe_host_id::HostDeviceId;

    fn host() -> HostDeviceId {
        HostDeviceId::from_smbios_uuid_text("33221100-5544-7766-8899-aabbccddeeff").unwrap()
    }

    const MANIFEST: &[u8] = b"{\"mode\":\"full\"}";

    #[test]
    fn scoped_write_places_token_key_and_manifest() {
        let dir = TempDir::new().unwrap();
        let (sk, vk) = generate_provisioning_keypair();
        let scope = WipeScope::for_scope_json(MANIFEST);
        let token = issue_wipe_token_scoped(&host(), &scope, TTL, NOW, &sk).unwrap();
        let paths =
            write_scoped_wipe_token_to_usb(dir.path(), &token, &vk, &host(), NOW, Some(MANIFEST))
                .expect("scoped write");
        assert_eq!(std::fs::read_to_string(&paths.token_path).unwrap(), token);
        assert_eq!(std::fs::read(&paths.pubkey_path).unwrap(), vk.to_bytes());
        let manifest_path = paths.scope_path.expect("manifest path");
        assert_eq!(std::fs::read(manifest_path).unwrap(), MANIFEST);
    }

    #[test]
    fn scoped_write_full_scope_needs_no_manifest() {
        let dir = TempDir::new().unwrap();
        let (sk, vk) = generate_provisioning_keypair();
        let token = issue_wipe_token_scoped(&host(), &WipeScope::Full, TTL, NOW, &sk).unwrap();
        let paths =
            write_scoped_wipe_token_to_usb(dir.path(), &token, &vk, &host(), NOW, None).unwrap();
        assert!(paths.scope_path.is_none());
        assert!(!dir.path().join("wipe").join("scope.json").exists());
    }

    fn assert_nothing_written(dir: &TempDir) {
        assert!(
            !dir.path().join("wipe").exists(),
            "a refused write must leave the volume untouched"
        );
    }

    #[test]
    fn scoped_write_refuses_a_token_that_does_not_verify() {
        let (sk, vk) = generate_provisioning_keypair();
        let (_other_sk, other_vk) = generate_provisioning_keypair();
        let token = issue_wipe_token_scoped(&host(), &WipeScope::Full, TTL, NOW, &sk).unwrap();

        // wrong key
        let dir = TempDir::new().unwrap();
        assert!(
            write_scoped_wipe_token_to_usb(dir.path(), &token, &other_vk, &host(), NOW, None)
                .is_err()
        );
        assert_nothing_written(&dir);

        // expired
        let dir = TempDir::new().unwrap();
        assert!(write_scoped_wipe_token_to_usb(
            dir.path(),
            &token,
            &vk,
            &host(),
            NOW + TTL + 1,
            None
        )
        .is_err());
        assert_nothing_written(&dir);

        // another host
        let other_host =
            HostDeviceId::from_smbios_uuid_text("aaaaaaaa-bbbb-cccc-dddd-eeeeeeeeeeee").unwrap();
        let dir = TempDir::new().unwrap();
        assert!(
            write_scoped_wipe_token_to_usb(dir.path(), &token, &vk, &other_host, NOW, None)
                .is_err()
        );
        assert_nothing_written(&dir);

        // a token carrying a stored device identifier
        let legacy = issue_wipe_token(DEVICE, TTL, NOW, &sk);
        let dir = TempDir::new().unwrap();
        assert!(
            write_scoped_wipe_token_to_usb(dir.path(), &legacy, &vk, &host(), NOW, None).is_err()
        );
        assert_nothing_written(&dir);
    }

    #[test]
    fn scoped_write_refuses_a_manifest_the_token_does_not_bind() {
        let (sk, vk) = generate_provisioning_keypair();
        let scope = WipeScope::for_scope_json(MANIFEST);
        let token = issue_wipe_token_scoped(&host(), &scope, TTL, NOW, &sk).unwrap();
        for manifest in [None, Some(&b"{\"mode\":\"selective\"}"[..]), Some(&b""[..])] {
            let dir = TempDir::new().unwrap();
            assert!(write_scoped_wipe_token_to_usb(
                dir.path(),
                &token,
                &vk,
                &host(),
                NOW,
                manifest
            )
            .is_err());
            assert_nothing_written(&dir);
        }
    }

    #[test]
    fn scoped_write_refuses_a_plain_token_without_a_manifest() {
        let (sk, vk) = generate_provisioning_keypair();
        let token = issue_wipe_token(host().as_str(), TTL, NOW, &sk);
        let dir = TempDir::new().unwrap();
        assert!(
            write_scoped_wipe_token_to_usb(dir.path(), &token, &vk, &host(), NOW, None).is_err()
        );
        assert_nothing_written(&dir);
        // With a manifest the plain token is still a valid pairing.
        assert!(write_scoped_wipe_token_to_usb(
            dir.path(),
            &token,
            &vk,
            &host(),
            NOW,
            Some(MANIFEST)
        )
        .is_ok());
    }

    #[test]
    fn scoped_write_replaces_earlier_files_and_a_refusal_keeps_them() {
        let dir = TempDir::new().unwrap();
        let (sk, vk) = generate_provisioning_keypair();
        let first =
            issue_wipe_token_scoped(&host(), &WipeScope::for_scope_json(MANIFEST), TTL, NOW, &sk)
                .unwrap();
        write_scoped_wipe_token_to_usb(dir.path(), &first, &vk, &host(), NOW, Some(MANIFEST))
            .unwrap();

        // A second, valid write replaces all three files.
        let other_manifest: &[u8] = b"{\"mode\":\"selective\"}";
        let second = issue_wipe_token_scoped(
            &host(),
            &WipeScope::for_scope_json(other_manifest),
            TTL,
            NOW,
            &sk,
        )
        .unwrap();
        let paths = write_scoped_wipe_token_to_usb(
            dir.path(),
            &second,
            &vk,
            &host(),
            NOW,
            Some(other_manifest),
        )
        .unwrap();
        assert_eq!(std::fs::read_to_string(&paths.token_path).unwrap(), second);
        let scope_path = paths.scope_path.clone().unwrap();
        assert_eq!(std::fs::read(&scope_path).unwrap(), other_manifest);

        // A refused write changes none of them.
        assert!(write_scoped_wipe_token_to_usb(
            dir.path(),
            &first,
            &vk,
            &host(),
            NOW,
            Some(other_manifest)
        )
        .is_err());
        assert_eq!(std::fs::read_to_string(&paths.token_path).unwrap(), second);
        assert_eq!(std::fs::read(&scope_path).unwrap(), other_manifest);
        assert_eq!(std::fs::read(&paths.pubkey_path).unwrap(), vk.to_bytes());
    }

    #[test]
    fn scoped_write_leaves_no_temporary_files() {
        let dir = TempDir::new().unwrap();
        let (sk, vk) = generate_provisioning_keypair();
        let token = issue_wipe_token_scoped(&host(), &WipeScope::Full, TTL, NOW, &sk).unwrap();
        write_scoped_wipe_token_to_usb(dir.path(), &token, &vk, &host(), NOW, Some(MANIFEST))
            .unwrap();
        let mut names: Vec<String> = std::fs::read_dir(dir.path().join("wipe"))
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        names.sort();
        assert_eq!(names, ["pubkey.bin", "scope.json", "token.txt"]);
    }
}
