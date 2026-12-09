// SPDX-License-Identifier: AGPL-3.0-or-later
// src-tauri/commander-free/src/rollout_update.rs
//
// LANE 2: silent update of Free and silent Pro install from the rollout share, each checked against
// the SHA-256 in rollout-manifest.json (the installers are unsigned). Contract: INTERFACES.md
// sections 3 and 5. The installer or Pro file is copied to an administrator-only folder first and
// the hash is taken of THAT copy, which is also what runs; the share is never trusted twice.

use crate::rollout_provision::markers::ProvisionState;
use crate::rollout_provision::ports::StepOutcome;
use std::path::{Path, PathBuf};
use wincmd_rollout::{ProvisionArgs, RolloutManifest, EXIT_HASH_MISMATCH, EXIT_PRO_INSTALL_FAILED, EXIT_UPDATE_FAILED, MANIFEST_FILE};

/// Arguments for the Free installer. `/UPDATE` is what the in-app updater passes: without it the
/// installer runs the OLD uninstaller (`nsis/hooks.nsh` NSIS_HOOK_PREUNINSTALL), which releases this
/// PC's licence seat, and an update then also relaunches the app for the user via `--after-update`.
/// `/S` keeps it silent.
pub const INSTALLER_ARGS: [&str; 2] = ["/S", "/UPDATE"];

/// A silent installer that did not change the version this many times is reported failed.
const UPDATE_ATTEMPT_BUDGET: u32 = 3;

#[derive(Debug)]
pub enum StageError {
    HashMismatch,
    /// Share unreachable, file missing, disk full: worth another try later.
    Io,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StageKind {
    /// Free installer: staged in the rollout folder.
    Installer,
    /// Pro executable: staged beside the managed install so the replace stays on one volume.
    Pro,
}

pub trait ShareOps {
    /// `UpdateSharePath` from Group Policy, used when `--source` is not given.
    fn policy_share(&self) -> Option<String>;
    fn read_share_manifest(&self, source: &str) -> Result<Vec<u8>, String>;
    /// Copies `file` from the share into a protected folder and checks the SHA-256 of the COPY.
    fn stage_from_share(&mut self, source: &str, file: &str, sha256: &str, kind: StageKind) -> Result<PathBuf, StageError>;
    fn installed_pro_sha256(&self) -> Option<String>;
    /// This Free build would accept a Pro with this hash (compile-time pin).
    fn pro_hash_trusted(&self, sha256: &str) -> bool;
    fn install_staged_pro(&mut self, staged: &Path, version: &str, sha256: &str) -> Result<(), String>;
}

/// An update asks the pass to start the installer AFTER the result file is written, because a
/// Free installer stops and replaces this very process.
pub struct UpdateOutcome {
    pub step: StepOutcome,
    pub launch: Option<PathBuf>,
}

fn is_hex_sha256(value: &str) -> bool {
    value.len() == 64 && value.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

fn is_plain_file_name(name: &str) -> bool {
    !name.is_empty() && name.len() <= 128 && name != "." && name != ".." && !name.contains(['/', '\\', ':', '\0'])
}

fn parse_version(text: &str) -> Option<Vec<u64>> {
    let parts: Vec<u64> = text.trim().trim_start_matches('v').split('.').map(|p| p.parse().ok()).collect::<Option<_>>()?;
    (!parts.is_empty() && parts.len() <= 4).then_some(parts)
}

/// True when `candidate` is strictly newer than `current`; unparseable means not newer.
pub fn is_newer(candidate: &str, current: &str) -> bool {
    let (Some(mut a), Some(mut b)) = (parse_version(candidate), parse_version(current)) else { return false };
    a.resize(4, 0);
    b.resize(4, 0);
    a > b
}

enum Loaded {
    Manifest(Box<RolloutManifest>, String),
    Stop(StepOutcome),
}

fn load_manifest(ops: &dyn ShareOps, args: &ProvisionArgs, fail_exit: i32) -> Loaded {
    let Some(source) = args.source.clone().or_else(|| ops.policy_share()) else {
        return Loaded::Stop(StepOutcome::failed("no_source", "No rollout share was given (--source or the UpdateSharePath policy).", fail_exit));
    };
    let bytes = match ops.read_share_manifest(&source) {
        Ok(bytes) => bytes,
        Err(_) => return Loaded::Stop(StepOutcome::retry("share_unreachable", "The rollout share or its manifest could not be read.", None)),
    };
    match serde_json::from_slice::<RolloutManifest>(&bytes) {
        Ok(manifest) if manifest.schema_version == 1 => Loaded::Manifest(Box::new(manifest), source),
        _ => Loaded::Stop(StepOutcome::failed("manifest_invalid", &format!("{MANIFEST_FILE} is not a valid version 1 manifest."), fail_exit)),
    }
}

pub fn silent_update(ops: &mut dyn ShareOps, args: &ProvisionArgs, state: &mut ProvisionState, current_version: &str) -> UpdateOutcome {
    let none = |step| UpdateOutcome { step, launch: None };
    if !args.update {
        return none(StepOutcome::skipped("not_requested", "--update was not given."));
    }
    let (manifest, source) = match load_manifest(ops, args, EXIT_UPDATE_FAILED) {
        Loaded::Manifest(manifest, source) => (manifest, source),
        Loaded::Stop(step) => return none(step),
    };
    if !is_plain_file_name(&manifest.free.file) || !is_hex_sha256(&manifest.free.sha256) {
        return none(StepOutcome::failed("manifest_invalid", "The Free installer entry in the manifest is not valid.", EXIT_UPDATE_FAILED));
    }
    if !is_newer(&manifest.version, current_version) {
        state.update_attempts = 0;
        return none(StepOutcome::ok("up_to_date", "This PC already runs the manifest version or a newer one."));
    }
    if args.dry_run {
        return none(StepOutcome::skipped("dry_run", "Dry run: the Free installer would be started."));
    }
    if state.update_target == manifest.version && state.update_attempts >= UPDATE_ATTEMPT_BUDGET {
        return none(StepOutcome::failed("install_not_applied", "The Free installer ran several times but the version did not change.", EXIT_UPDATE_FAILED));
    }
    match ops.stage_from_share(&source, &manifest.free.file, &manifest.free.sha256, StageKind::Installer) {
        Err(StageError::HashMismatch) => none(StepOutcome::failed("hash_mismatch", "The Free installer does not match the SHA-256 in the manifest. It was not run.", EXIT_HASH_MISMATCH)),
        Err(StageError::Io) => none(StepOutcome::retry("share_unreachable", "The Free installer could not be copied from the share.", None)),
        Ok(staged) => {
            if state.update_target != manifest.version {
                state.update_attempts = 0;
                state.update_target = manifest.version.clone();
            }
            state.update_attempts += 1;
            UpdateOutcome {
                step: StepOutcome::retry("installer_started", "The Free installer was started; the remaining steps run on the next pass with the new version.", None),
                launch: Some(staged),
            }
        }
    }
}

pub fn silent_install_pro(ops: &mut dyn ShareOps, args: &ProvisionArgs) -> StepOutcome {
    if !args.install_pro {
        return StepOutcome::skipped("not_requested", "--install-pro was not given.");
    }
    let (manifest, source) = match load_manifest(ops, args, EXIT_PRO_INSTALL_FAILED) {
        Loaded::Manifest(manifest, source) => (manifest, source),
        Loaded::Stop(step) => return step,
    };
    let Some(pro) = manifest.pro.as_ref() else {
        return StepOutcome::failed("manifest_missing_pro", "The manifest has no Pro entry.", EXIT_PRO_INSTALL_FAILED);
    };
    if !is_plain_file_name(&pro.file) || !is_hex_sha256(&pro.sha256) {
        return StepOutcome::failed("manifest_invalid", "The Pro entry in the manifest is not valid.", EXIT_PRO_INSTALL_FAILED);
    }
    if ops.installed_pro_sha256().is_some_and(|installed| installed.eq_ignore_ascii_case(&pro.sha256)) {
        return StepOutcome::ok("already_current", "The installed Pro already matches the manifest.");
    }
    if !ops.pro_hash_trusted(&pro.sha256) {
        return StepOutcome::failed(
            "pro_not_trusted",
            "This Free build does not trust that Pro file (its hash is not pinned in this build), so it would never start. Ship the Pro that matches this Free release.",
            EXIT_PRO_INSTALL_FAILED,
        );
    }
    if args.dry_run {
        return StepOutcome::skipped("dry_run", "Dry run: Pro would be installed.");
    }
    let staged = match ops.stage_from_share(&source, &pro.file, &pro.sha256, StageKind::Pro) {
        Ok(path) => path,
        Err(StageError::HashMismatch) => return StepOutcome::failed("hash_mismatch", "The Pro file does not match the SHA-256 in the manifest. It was not installed.", EXIT_HASH_MISMATCH),
        Err(StageError::Io) => return StepOutcome::retry("share_unreachable", "The Pro file could not be copied from the share.", None),
    };
    match ops.install_staged_pro(&staged, &manifest.version, &pro.sha256) {
        Ok(()) => StepOutcome::ok("installed", "Pro was installed from the share."),
        Err(_) => StepOutcome::failed("install_failed", "Pro could not be installed (it may be running or the folder is not protected).", EXIT_PRO_INSTALL_FAILED),
    }
}

#[cfg(test)]
#[path = "rollout_update/tests.rs"]
mod tests;
