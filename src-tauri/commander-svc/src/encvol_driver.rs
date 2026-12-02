// SPDX-License-Identifier: AGPL-3.0-or-later
//! Fixed-path lifecycle guard for the WinCommander encryption driver.
//!
//! This is deliberately not a pipe verb.  It is invoked only from the already
//! authenticated vault-mount path, accepts no caller input, and refuses to
//! start a driver whose payload or containing engine tree is not locked down.

use std::fs::File;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::atomic::{AtomicBool, Ordering};
use wincmd_shared::encvol_driver_activation::{ActivationRecord, ActivationStatus};

#[path = "encvol_driver_activation.rs"]
mod activation;
use activation::{ActivationStore, RunningAction};

const SERVICE_NAME: &str = "WinCommanderEncVol";
const COMPATIBLE_VERA_CRYPT_SERVICE_NAME: &str = "VeraCrypt";
const DRIVER_PATH: &str = r"C:\ProgramData\WinCommander\bin\engine\EncVolKm.sys";
// SCM stores `binPath=` verbatim into ImagePath, and a *kernel* service's
// ImagePath is resolved through the NT object namespace, not the Win32 path
// parser. It must therefore be the unquoted `\??\` form: surrounding quotes
// are part of the name, so the object manager rejects it and StartService
// fails with ERROR_INVALID_NAME (123) on every attempt. Only user-mode
// service ImagePaths (which are command lines) may be quoted.
const NT_DRIVER_PATH: &str = r"\??\C:\ProgramData\WinCommander\bin\engine\EncVolKm.sys";
const DRIVER_SHA256: &str = "7745B5194E5B4659CF3F8DD57096A18EE4C810899DAD69081168D43E3683501E";
const ERROR_SERVICE_DOES_NOT_EXIST: i32 = 1060;
const ERROR_SERVICE_EXISTS: i32 = 1073;
const ERROR_SERVICE_ALREADY_RUNNING: i32 = 1056;

// Authenticode is a property of the bytes, and the bytes are pinned to
// DRIVER_SHA256, so one successful signature check per process suffices.
static SIGNATURE_VERIFIED: AtomicBool = AtomicBool::new(false);

#[derive(Debug)]
pub(crate) enum EnsureDriverError {
    PayloadValidation,
    ServiceInspection,
    ServiceOwnership,
    ServiceCreate,
    ServiceConfigure,
    ServiceStart,
    ActivationState,
    RestartRequired,
}

impl EnsureDriverError {
    pub(crate) fn public_message(&self) -> &'static str {
        match self {
            Self::PayloadValidation => "encryption driver payload validation failed",
            Self::ServiceInspection => "encryption driver service could not be inspected",
            Self::ServiceOwnership => "encryption driver service is not owned by the fixed payload",
            Self::ServiceCreate => "encryption driver service could not be created",
            Self::ServiceConfigure => "encryption driver service could not be configured",
            Self::ServiceStart => "encryption driver service could not be started",
            Self::ActivationState => "encryption driver activation state could not be verified; retry or repair the installation",
            Self::RestartRequired => "encryption_driver_restart_required: Restart Windows to activate the updated encryption driver. Existing vaults can still be dismounted.",
        }
    }
}

/// A cheap existence probe for the service's post-install repair loop.  This
/// is not a trust decision; `ensure_for_vault_mount` always performs the full
/// fixed-path validation before any SCM action.
pub(crate) fn fixed_payload_present() -> bool {
    std::path::Path::new(DRIVER_PATH).is_file()
}

/// Ensure the fixed, system-start kernel driver is available before brokered
/// encryption work.  Validation precedes every SCM change; the client cannot
/// influence the service name, driver path, signer policy, or ACL policy.
pub(crate) fn ensure_for_vault_mount() -> Result<(), EnsureDriverError> {
    // Held until return: the payload cannot be rewritten or swapped between
    // validation and the SCM start that loads it.
    let _pinned = pin_payload().map_err(|_| EnsureDriverError::PayloadValidation)?;

    // VeraCrypt exposes one machine-wide `\\.\VeraCrypt` control device.
    // Its official driver and the signed WinCommander payload intentionally use
    // the same protocol and device name. Starting our dedicated service while
    // VeraCrypt already owns that device makes the second driver's DriverEntry
    // fail (commonly surfaced by SCM as ERROR_INVALID_PARAMETER). The engine
    // already supports this coexistence; the service gate must not reject it
    // first. This is a fixed, system-owned service/device probe -- no caller
    // input selects an alternate driver or path.
    if compatible_veracrypt_driver_is_ready() {
        // Compatibility with an externally managed driver is not bundled-driver activation.
        return Ok(());
    }

    let activation = ActivationStore::open()?;
    let record = activation.read()?;

    let query =
        run_sc(&["query", SERVICE_NAME]).map_err(|_| EnsureDriverError::ServiceInspection)?;
    let was_running = match query.status.code() {
        Some(0) => {
            let config =
                run_sc(&["qc", SERVICE_NAME]).map_err(|_| EnsureDriverError::ServiceInspection)?;
            if !config.status.success() {
                return Err(EnsureDriverError::ServiceInspection);
            }
            // A development service can run under the interactive user while
            // the installed kernel driver is already running under SCM. Do
            // not demand SERVICE_CHANGE_CONFIG merely to reconfirm that known
            // good state: normal users are correctly denied that right.
            if service_config_is_fixed(&config) && service_is_running(&query) {
                if !veracrypt_control_device_is_open() {
                    return Err(EnsureDriverError::ServiceInspection);
                }
                return confirm_running_activation(&activation, record.as_ref());
            }
            // Older builds registered the same fixed service name with a
            // build-tree path.  The fixed payload has already passed hash,
            // signer, ownership, and ACL validation above, so repair that
            // stale SCM record below instead of making every mount fail.
            // Nothing from the caller determines the replacement path.
            service_is_running(&query)
        }
        Some(ERROR_SERVICE_DOES_NOT_EXIST) => {
            let create = run_sc(&[
                "create",
                SERVICE_NAME,
                "type=",
                "kernel",
                "start=",
                "system",
                "binPath=",
                NT_DRIVER_PATH,
            ])
            .map_err(|_| EnsureDriverError::ServiceCreate)?;
            if !create.status.success() && create.status.code() != Some(ERROR_SERVICE_EXISTS) {
                return Err(EnsureDriverError::ServiceCreate);
            }
            false
        }
        _ => return Err(EnsureDriverError::ServiceInspection),
    };

    let configure = run_sc(&[
        "config",
        SERVICE_NAME,
        "type=",
        "kernel",
        "start=",
        "system",
        "binPath=",
        NT_DRIVER_PATH,
    ])
    .map_err(|_| EnsureDriverError::ServiceConfigure)?;
    if !configure.status.success() {
        return Err(EnsureDriverError::ServiceConfigure);
    }

    // `sc config` reports command acceptance, not the final registry value.
    // Read it back before starting anything so a blocked or rewritten service
    // record cannot make the mount path trust a different driver image.
    let repaired =
        run_sc(&["qc", SERVICE_NAME]).map_err(|_| EnsureDriverError::ServiceInspection)?;
    if !repaired.status.success() || !service_config_is_fixed(&repaired) {
        return Err(EnsureDriverError::ServiceOwnership);
    }

    // Changing ImagePath does not replace the already-loaded image.
    if was_running {
        activation.write(DRIVER_SHA256, ActivationStatus::PendingReboot)?;
        return Err(EnsureDriverError::RestartRequired);
    }
    if veracrypt_control_device_is_open() {
        return Err(EnsureDriverError::ServiceOwnership);
    }

    let start = run_sc(&["start", SERVICE_NAME]).map_err(|_| EnsureDriverError::ServiceStart)?;
    if start.status.code() == Some(ERROR_SERVICE_ALREADY_RUNNING) {
        activation.write(DRIVER_SHA256, ActivationStatus::PendingReboot)?;
        return Err(EnsureDriverError::RestartRequired);
    }
    if !start.status.success() {
        return Err(EnsureDriverError::ServiceStart);
    }
    let readback =
        run_sc(&["query", SERVICE_NAME]).map_err(|_| EnsureDriverError::ServiceInspection)?;
    if !readback.status.success()
        || !service_is_running(&readback)
        || !veracrypt_control_device_is_open()
    {
        return Err(EnsureDriverError::ServiceStart);
    }
    activation.write(DRIVER_SHA256, ActivationStatus::Active)?;
    Ok(())
}

fn confirm_running_activation(
    store: &ActivationStore,
    record: Option<&ActivationRecord>,
) -> Result<(), EnsureDriverError> {
    match activation::running_action(record, DRIVER_SHA256, &store.boot_id) {
        RunningAction::RecordPending => {
            store.write(DRIVER_SHA256, ActivationStatus::PendingReboot)?;
            Err(EnsureDriverError::RestartRequired)
        }
        RunningAction::RestartRequired => Err(EnsureDriverError::RestartRequired),
        RunningAction::ConfirmActive => {
            if !record.is_some_and(|record| {
                record.status == ActivationStatus::Active && record.is_current_boot(&store.boot_id)
            }) {
                store.write(DRIVER_SHA256, ActivationStatus::Active)?;
            }
            Ok(())
        }
    }
}

/// Open the fixed payload without write/delete sharing, then check on every
/// call (no length/mtime cache): each parent below ProgramData and the file
/// itself are administrator-owned with no non-administrator write access, and
/// the bytes read through the pinned handle hash to `DRIVER_SHA256`.
fn pin_payload() -> std::io::Result<File> {
    use std::os::windows::fs::{MetadataExt, OpenOptionsExt};
    use windows_sys::Win32::Storage::FileSystem::{
        FILE_ATTRIBUTE_REPARSE_POINT, FILE_FLAG_OPEN_REPARSE_POINT, FILE_SHARE_READ,
    };
    let denied = || std::io::Error::other("driver validation failed");
    for parent in payload_parents(Path::new(DRIVER_PATH)) {
        crate::peer_auth_deployment_acl::verify_component(parent).map_err(|_| denied())?;
    }
    let file = std::fs::OpenOptions::new()
        .read(true)
        .share_mode(FILE_SHARE_READ)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
        .open(DRIVER_PATH)?;
    let metadata = file.metadata()?;
    if !metadata.is_file() || metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
        return Err(denied());
    }
    crate::peer_auth_deployment_acl::verify_file_handle(&file).map_err(|_| denied())?;
    if !sha256_of(&file)?.eq_ignore_ascii_case(DRIVER_SHA256) {
        return Err(denied());
    }
    if !SIGNATURE_VERIFIED.load(Ordering::Acquire) {
        validate_signature()?;
        SIGNATURE_VERIFIED.store(true, Ordering::Release);
    }
    Ok(file)
}

/// `bin\engine`, `bin` and `WinCommander`: every directory below ProgramData.
fn payload_parents(driver: &Path) -> Vec<&Path> {
    driver.ancestors().skip(1).take(3).collect()
}

fn sha256_of(mut file: &File) -> std::io::Result<String> {
    use sha2::{Digest, Sha256};
    use std::io::Read;
    let mut digest = Sha256::new();
    let mut buffer = vec![0u8; 64 * 1024];
    loop {
        let read = file.read(&mut buffer)?;
        if read == 0 {
            break;
        }
        digest.update(&buffer[..read]);
    }
    Ok(digest.finalize().iter().map(|byte| format!("{byte:02x}")).collect())
}

fn run_sc(args: &[&str]) -> std::io::Result<Output> {
    let system_root = std::env::var_os("SystemRoot").unwrap_or_else(|| "C:\\Windows".into());
    let sc = PathBuf::from(system_root).join("System32").join("sc.exe");
    Command::new(sc).args(args).output()
}

fn compatible_veracrypt_driver_is_ready() -> bool {
    let Ok(query) = run_sc(&["query", COMPATIBLE_VERA_CRYPT_SERVICE_NAME]) else {
        return false;
    };
    compatible_veracrypt_service_is_running(&query) && veracrypt_control_device_is_open()
}

fn compatible_veracrypt_service_is_running(query: &Output) -> bool {
    query.status.success() && service_is_running(query)
}

#[cfg(windows)]
fn veracrypt_control_device_is_open() -> bool {
    use windows_sys::Win32::Foundation::{CloseHandle, INVALID_HANDLE_VALUE};
    use windows_sys::Win32::Storage::FileSystem::{
        CreateFileW, FILE_SHARE_READ, FILE_SHARE_WRITE, OPEN_EXISTING,
    };

    let device: Vec<u16> = r"\\.\VeraCrypt"
        .encode_utf16()
        .chain(std::iter::once(0))
        .collect();
    // SAFETY: `device` is NUL-terminated; zero desired access is the same
    // non-mutating probe used by the native engine, and all pointer arguments
    // are null where the Win32 API requires optional values.
    let handle = unsafe {
        CreateFileW(
            device.as_ptr(),
            0,
            FILE_SHARE_READ | FILE_SHARE_WRITE,
            std::ptr::null(),
            OPEN_EXISTING,
            0,
            std::ptr::null_mut(),
        )
    };
    if handle.is_null() || handle == INVALID_HANDLE_VALUE {
        return false;
    }
    // SAFETY: `handle` was returned by CreateFileW and is neither null nor
    // INVALID_HANDLE_VALUE.
    unsafe { CloseHandle(handle) };
    true
}

#[cfg(not(windows))]
fn veracrypt_control_device_is_open() -> bool {
    false
}

/// `sc qc` is used only to check the fixed, literal service record.  It is
/// never used to obtain a path that is later executed.
fn service_config_is_fixed(output: &Output) -> bool {
    let stdout = String::from_utf8_lossy(&output.stdout);
    stdout.lines().any(|line| {
        let trimmed = line.trim();
        trimmed.starts_with("BINARY_PATH_NAME")
            && fixed_image_path(trimmed.split_once(':').map_or("", |(_, value)| value))
    })
}

fn service_is_running(output: &Output) -> bool {
    String::from_utf8_lossy(&output.stdout)
        .lines()
        .map(str::trim)
        .any(|line| line.starts_with("STATE") && line.contains("4") && line.contains("RUNNING"))
}

fn fixed_image_path(value: &str) -> bool {
    let value = value.trim().trim_matches('"');
    let value = value.strip_prefix(r"\??\").unwrap_or(value);
    value.eq_ignore_ascii_case(DRIVER_PATH)
}

/// Fixed, non-interactive system PowerShell Authenticode check of the pinned
/// payload. Ownership, ACL and hash are checked natively in `pin_payload`. No
/// command text or path is derived from the pipe request, and failures are
/// indistinguishable to the caller, avoiding a filesystem-discovery oracle.
fn validate_signature() -> std::io::Result<()> {
    const SCRIPT: &str = r#"
$ErrorActionPreference='Stop'
$signature=Get-AuthenticodeSignature -LiteralPath 'C:\ProgramData\WinCommander\bin\engine\EncVolKm.sys'
if ($signature.Status -ne 'Valid') { throw 'signature' }
"#;
    let powershell = crate::system_paths::system_directory()
        .map_err(std::io::Error::other)?
        .join("WindowsPowerShell")
        .join("v1.0")
        .join("powershell.exe");
    let result = Command::new(powershell)
        .args(["-NoProfile", "-NonInteractive", "-Command", SCRIPT])
        .output()?;
    if result.status.success() {
        Ok(())
    } else {
        Err(std::io::Error::other("driver validation failed"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accepts_only_the_fixed_driver_image_path() {
        assert!(fixed_image_path(NT_DRIVER_PATH));
        // SCM keeps reporting the pre-fix quoted form on machines registered by
        // an older build, so ownership must still recognise it.
        assert!(fixed_image_path(
            r#""C:\ProgramData\WinCommander\bin\engine\EncVolKm.sys""#
        ));
        assert!(!fixed_image_path(r"C:\Temp\EncVolKm.sys"));
        assert!(!fixed_image_path(
            r"C:\ProgramData\WinCommander\bin\engine\other.sys"
        ));
    }

    #[test]
    fn recognises_only_a_running_driver_service() {
        let running = Command::new(crate::system_paths::system_directory().unwrap().join("cmd.exe"))
            .args(["/c", "echo STATE : 4 RUNNING"])
            .output()
            .unwrap();
        let stopped = Command::new(crate::system_paths::system_directory().unwrap().join("cmd.exe"))
            .args(["/c", "echo STATE : 1 STOPPED"])
            .output()
            .unwrap();
        assert!(service_is_running(&running));
        assert!(!service_is_running(&stopped));
    }

    /// Regression: a quoted `binPath=` lands in ImagePath verbatim, and the
    /// object manager cannot parse a kernel image name wrapped in quotes —
    /// every StartService then fails with ERROR_INVALID_NAME (123).
    #[test]
    fn kernel_image_path_is_registered_unquoted_in_nt_form() {
        assert!(NT_DRIVER_PATH.starts_with(r"\??\"));
        assert!(!NT_DRIVER_PATH.contains('"'));
        assert_eq!(NT_DRIVER_PATH.trim_start_matches(r"\??\"), DRIVER_PATH);
    }

    #[test]
    fn compatible_veracrypt_requires_a_running_service_and_open_control_device() {
        let running = Command::new(crate::system_paths::system_directory().unwrap().join("cmd.exe"))
            .args(["/c", "echo STATE : 4 RUNNING"])
            .output()
            .unwrap();
        let stopped = Command::new(crate::system_paths::system_directory().unwrap().join("cmd.exe"))
            .args(["/c", "echo STATE : 1 STOPPED"])
            .output()
            .unwrap();
        assert!(compatible_veracrypt_service_is_running(&running));
        assert!(!compatible_veracrypt_service_is_running(&stopped));
    }

    #[test]
    fn every_directory_below_program_data_is_checked() {
        let parents = payload_parents(Path::new(DRIVER_PATH));
        assert_eq!(
            parents,
            [
                Path::new(r"C:\ProgramData\WinCommander\bin\engine"),
                Path::new(r"C:\ProgramData\WinCommander\bin"),
                Path::new(r"C:\ProgramData\WinCommander"),
            ]
        );
    }

    #[test]
    fn payload_hash_is_read_fresh_from_the_pinned_handle() {
        let path = std::env::temp_dir().join(format!("wc-encvol-{}.sys", uuid::Uuid::new_v4().simple()));
        std::fs::write(&path, b"abc").unwrap();
        let file = File::open(&path).unwrap();
        assert_eq!(
            sha256_of(&file).unwrap(),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
        drop(file);
        std::fs::remove_file(path).unwrap();
    }
}