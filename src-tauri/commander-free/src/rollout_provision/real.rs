// SPDX-License-Identifier: AGPL-3.0-or-later
// The real machine behind `Env`: files under %ProgramData%, the licence server, Pro, the installer.
// Nothing here decides anything; every decision is in `pass`/`licence_step`/`rollout_update`.

use super::keyfile::read_key_file;
use super::markers::{default_key_path, rollout_dir};
use super::ports::{ActivateReply, Env, KeyFile};
use super::stage::copy_and_verify;
use crate::rollout_update::{ShareOps, StageError, StageKind};
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use wincmd_rollout::{ENROL_TOKEN_FILE, MANIFEST_FILE, RESULT_FILE};

const CREATE_NO_WINDOW: u32 = 0x0800_0000;
const DETACHED_PROCESS: u32 = 0x0000_0008;
const CREATE_NEW_PROCESS_GROUP: u32 = 0x0000_0200;
const PRO_COMMAND_TIMEOUT: Duration = Duration::from_secs(240);
const MAX_SMALL_FILE: usize = 64 * 1024;
/// SYSTEM and Administrators only (the enrolment token is a secret to present, not to share).
const SECRET_DIR_GRANTS: [&str; 2] = ["*S-1-5-18:(OI)(CI)F", "*S-1-5-32-544:(OI)(CI)F"];

pub struct RealEnv {
    runtime: tokio::runtime::Runtime,
    proxy: Option<String>,
}

impl RealEnv {
    pub fn new(proxy: Option<String>) -> Result<Self, String> {
        let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build().map_err(|e| e.to_string())?;
        Ok(Self { runtime, proxy })
    }

    fn rollout_file(name: &str) -> Result<PathBuf, String> {
        Ok(rollout_dir()?.join(name))
    }
}

fn read_bounded(path: &Path) -> Option<Vec<u8>> {
    let bytes = std::fs::read(path).ok()?;
    (bytes.len() <= MAX_SMALL_FILE).then_some(bytes)
}

/// The temp file is created inside a folder that is already restricted to SYSTEM and
/// Administrators, then renamed into place: a rename keeps the file's own permissions, so the token
/// is never readable by another account, not even for the moment between write and restrict.
fn write_secret_file(path: &Path, bytes: &[u8]) -> Result<(), String> {
    let private = path.parent().ok_or("no parent")?.join("private");
    std::fs::create_dir_all(&private).map_err(|e| e.to_string())?;
    let status = std::process::Command::new(crate::paths::system_directory()?.join("icacls.exe"))
        .arg(&private)
        .args(["/inheritance:r", "/grant:r", SECRET_DIR_GRANTS[0], SECRET_DIR_GRANTS[1]])
        .creation_flags(CREATE_NO_WINDOW)
        .status()
        .map_err(|e| e.to_string())?;
    if !status.success() {
        return Err("could not restrict the private folder".to_string());
    }
    let temp = private.join(format!("{}.tmp", uuid::Uuid::new_v4()));
    let outcome = std::fs::write(&temp, bytes).and_then(|()| std::fs::rename(&temp, path)).map_err(|e| e.to_string());
    if outcome.is_err() {
        let _ = std::fs::remove_file(&temp);
    }
    outcome
}

impl Env for RealEnv {
    fn now(&self) -> i64 {
        SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs() as i64)
    }

    fn jitter(&mut self) -> f64 {
        let mut bytes = [0u8; 8];
        if getrandom::fill(&mut bytes).is_err() {
            return 0.5;
        }
        (u64::from_le_bytes(bytes) >> 11) as f64 / (1u64 << 53) as f64
    }

    fn sleep(&mut self, secs: u32) {
        std::thread::sleep(Duration::from_secs(u64::from(secs)));
    }

    fn is_admin(&self) -> bool {
        crate::startup_elevation::is_current_process_elevated()
    }

    fn app_version(&self) -> String {
        env!("CARGO_PKG_VERSION").to_string()
    }

    fn read_file(&self, name: &str) -> Option<Vec<u8>> {
        read_bounded(&Self::rollout_file(name).ok()?)
    }

    fn write_file(&mut self, name: &str, bytes: &[u8]) -> Result<(), String> {
        let path = Self::rollout_file(name)?;
        std::fs::create_dir_all(path.parent().ok_or("no parent")?).map_err(|e| e.to_string())?;
        if name == ENROL_TOKEN_FILE {
            write_secret_file(&path, bytes)
        } else {
            crate::datastore_io::atomic_write(&path, bytes)
        }
    }

    fn remove_file(&mut self, name: &str) -> Result<(), String> {
        match std::fs::remove_file(Self::rollout_file(name)?) {
            Ok(()) => Ok(()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(e) => Err(e.to_string()),
        }
    }

    fn read_external(&self, path: &str) -> Option<Vec<u8>> {
        read_bounded(Path::new(path))
    }

    fn launch_installer(&mut self, staged: &Path) -> Result<(), String> {
        std::process::Command::new(staged)
            .args(crate::rollout_update::INSTALLER_ARGS)
            .creation_flags(CREATE_NO_WINDOW | DETACHED_PROCESS | CREATE_NEW_PROCESS_GROUP)
            .spawn()
            .map(|_| ())
            .map_err(|e| e.to_string())
    }

    fn write_result(&mut self, override_path: Option<&str>, bytes: &[u8]) -> Result<(), String> {
        let path = match override_path {
            Some(path) => PathBuf::from(path),
            None => Self::rollout_file(RESULT_FILE)?,
        };
        std::fs::create_dir_all(path.parent().ok_or("no parent")?).map_err(|e| e.to_string())?;
        crate::datastore_io::atomic_write(&path, bytes)
    }

    fn read_key(&self, path: Option<&str>) -> KeyFile {
        match path.map(PathBuf::from).map_or_else(default_key_path, Ok) {
            Ok(path) => read_key_file(&path),
            Err(_) => KeyFile::Missing,
        }
    }

    fn holds_paid_licence(&self) -> bool {
        crate::license::provision::holds_paid_licence()
    }

    fn activate(&mut self, key: &str) -> ActivateReply {
        let proxy = self.proxy.clone();
        self.runtime.block_on(crate::license::provision::activate_for_provision(key, proxy.as_deref()))
    }

    fn pro_present(&self) -> bool {
        crate::pro_install::pro_resolve_path().is_some()
    }

    fn policy_machine_mode(&self) -> bool {
        crate::gpo_policy::read_registry_policy()
            .into_iter()
            .filter(|(name, _)| name.eq_ignore_ascii_case("EnableMachineMode"))
            .filter_map(|(name, raw)| wincmd_rollout::normalise("EnableMachineMode", &raw).map(|v| (name, v)))
            .any(|(_, value)| value == serde_json::Value::Bool(true))
    }

    fn run_pro(&mut self, subcommand: &str) -> Option<i32> {
        let path = crate::pro_install::pro_resolve_path()?;
        let mut child = std::process::Command::new(path).arg(subcommand).creation_flags(CREATE_NO_WINDOW).spawn().ok()?;
        let deadline = Instant::now() + PRO_COMMAND_TIMEOUT;
        loop {
            match child.try_wait() {
                Ok(Some(status)) => return status.code(),
                Ok(None) if Instant::now() < deadline => std::thread::sleep(Duration::from_millis(500)),
                _ => {
                    let _ = child.kill();
                    return None;
                }
            }
        }
    }
}

impl ShareOps for RealEnv {
    fn policy_share(&self) -> Option<String> {
        crate::gpo_policy::read_registry_policy()
            .into_iter()
            .find(|(name, _)| name == "UpdateSharePath")
            .and_then(|(_, value)| value.as_str().map(str::to_string))
            .filter(|path| !path.trim().is_empty() && path.len() <= 1024)
    }

    fn read_share_manifest(&self, source: &str) -> Result<Vec<u8>, String> {
        read_bounded(&Path::new(source).join(MANIFEST_FILE)).ok_or_else(|| "manifest unreadable".to_string())
    }

    fn stage_from_share(&mut self, source: &str, file: &str, sha256: &str, kind: StageKind) -> Result<PathBuf, StageError> {
        let dest = match kind {
            StageKind::Installer => {
                let dir = rollout_dir().map_err(|_| StageError::Io)?.join("staging");
                std::fs::create_dir_all(&dir).map_err(|_| StageError::Io)?;
                // Earlier installers are 100 MB+ each; only the one about to run is kept.
                for entry in std::fs::read_dir(&dir).into_iter().flatten().flatten() {
                    let _ = std::fs::remove_file(entry.path());
                }
                dir.join(format!("WinCommander-setup-{}.exe", uuid::Uuid::new_v4()))
            }
            StageKind::Pro => crate::pro_install::share_install::staging_path().map_err(|_| StageError::Io)?,
        };
        let max = crate::investigator_install::manifest::MAX_ARTIFACT_BYTES;
        copy_and_verify(&Path::new(source).join(file), &dest, sha256, max).map(|()| dest)
    }

    fn installed_pro_sha256(&self) -> Option<String> {
        crate::pro_install::share_install::installed_sha256()
    }

    fn pro_hash_trusted(&self, sha256: &str) -> bool {
        crate::sidecar::pro_hash_is_accepted(sha256)
    }

    fn install_staged_pro(&mut self, staged: &Path, version: &str, sha256: &str) -> Result<(), String> {
        self.runtime.block_on(crate::pro_install::share_install::install_staged(staged, version, sha256))
    }
}
