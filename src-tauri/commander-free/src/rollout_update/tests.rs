// SPDX-License-Identifier: AGPL-3.0-or-later
// Update and Pro-install decisions with fakes: the share, the hash check and the installer are
// scripted, nothing real runs.

use super::*;
use crate::rollout_provision::fake::{args, FakeEnv, StageMode};
use crate::rollout_provision::markers::ProvisionState;
use wincmd_rollout::StepStatus;

const SHA_FREE: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const SHA_PRO: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";

fn manifest(version: &str, free_file: &str, free_sha: &str, pro: Option<(&str, &str)>) -> Result<Vec<u8>, String> {
    let mut value = serde_json::json!({"schemaVersion": 1, "version": version, "free": {"file": free_file, "sha256": free_sha}});
    if let Some((file, sha)) = pro {
        value["pro"] = serde_json::json!({"file": file, "sha256": sha});
    }
    Ok(serde_json::to_vec(&value).unwrap())
}

fn env_with(manifest: Result<Vec<u8>, String>) -> FakeEnv {
    let mut env = FakeEnv::new();
    env.manifest = manifest;
    env
}

fn update(env: &mut FakeEnv, flags: &[&str], state: &mut ProvisionState) -> UpdateOutcome {
    let version = env.version.clone();
    silent_update(env, &args(flags), state, &version)
}

#[test]
fn version_comparison_is_numeric_and_unparseable_means_not_newer() {
    assert!(is_newer("3.7.0", "3.6.9"));
    assert!(is_newer("3.10.0", "3.9.9"));
    assert!(is_newer("3.7.0.1", "3.7.0"));
    assert!(!is_newer("3.7.0", "3.7.0"));
    assert!(!is_newer("3.6.9", "3.7.0"));
    assert!(!is_newer("garbage", "3.7.0") && !is_newer("3.7.0", "garbage"));
}

#[test]
fn nothing_is_touched_unless_update_or_install_pro_was_asked_for() {
    let mut env = env_with(manifest("9.9.9", "s.exe", SHA_FREE, None));
    let out = update(&mut env, &["--source", "S"], &mut ProvisionState::default());
    assert_eq!(out.step.status(), StepStatus::Skipped);
    assert!(env.staged.is_empty());
    assert_eq!(silent_install_pro(&mut env, &args(&["--source", "S"])).status(), StepStatus::Skipped);
}

#[test]
fn a_missing_source_or_an_unreadable_manifest_is_reported_and_the_group_policy_share_is_the_fallback() {
    let mut env = env_with(manifest("3.7.0", "s.exe", SHA_FREE, None));
    let out = update(&mut env, &["--update"], &mut ProvisionState::default());
    assert_eq!((out.step.status(), out.step.exit, out.step.result.code.as_deref()), (StepStatus::Failed, EXIT_UPDATE_FAILED, Some("no_source")));
    env.policy_share = Some("\\\\srv\\wc".into());
    assert!(update(&mut env, &["--update"], &mut ProvisionState::default()).launch.is_some());
    env.manifest = Err("share offline".into());
    let out = update(&mut env, &["--update", "--source", "S"], &mut ProvisionState::default());
    assert_eq!((out.step.status(), out.step.result.code.as_deref()), (StepStatus::RetryLater, Some("share_unreachable")));
}

#[test]
fn a_manifest_that_is_not_valid_or_names_a_path_is_refused_before_anything_is_copied() {
    for bad in [
        Ok(b"not json".to_vec()),
        manifest("3.7.0", "..\\evil.exe", SHA_FREE, None),
        manifest("3.7.0", "dir/evil.exe", SHA_FREE, None),
        manifest("3.7.0", "C:evil.exe", SHA_FREE, None),
        manifest("3.7.0", "s.exe", "ABC", None),
        manifest("3.7.0", "s.exe", &SHA_FREE.to_uppercase(), None),
    ] {
        let mut env = env_with(bad);
        let out = update(&mut env, &["--update", "--source", "S"], &mut ProvisionState::default());
        assert_eq!((out.step.status(), out.step.exit), (StepStatus::Failed, EXIT_UPDATE_FAILED));
        assert!(env.staged.is_empty() && out.launch.is_none());
    }
}

#[test]
fn an_up_to_date_pc_is_ok_and_resets_the_attempt_counter() {
    let mut env = env_with(manifest("3.6.9", "s.exe", SHA_FREE, None));
    let mut state = ProvisionState { update_attempts: 2, ..ProvisionState::default() };
    let out = update(&mut env, &["--update", "--source", "S"], &mut state);
    assert_eq!((out.step.status(), state.update_attempts), (StepStatus::Ok, 0));
    assert!(env.staged.is_empty());
}

#[test]
fn a_newer_manifest_stages_the_installer_and_asks_for_it_to_be_started_last() {
    let mut env = env_with(manifest("3.7.0", "setup.exe", SHA_FREE, None));
    let mut state = ProvisionState::default();
    let out = update(&mut env, &["--update", "--source", "S"], &mut state);
    assert_eq!(env.staged, [("setup.exe".to_string(), SHA_FREE.to_string(), StageKind::Installer)]);
    assert_eq!((out.step.status(), out.step.exit, state.update_attempts), (StepStatus::RetryLater, 75, 1));
    assert!(out.launch.is_some());
}

#[test]
fn a_tampered_installer_exits_32_and_is_never_started() {
    let mut env = env_with(manifest("3.7.0", "setup.exe", SHA_FREE, None));
    env.stage_mode = StageMode::Mismatch;
    let out = update(&mut env, &["--update", "--source", "S"], &mut ProvisionState::default());
    assert_eq!((out.step.status(), out.step.exit, out.step.result.code.as_deref()), (StepStatus::Failed, EXIT_HASH_MISMATCH, Some("hash_mismatch")));
    assert!(out.launch.is_none());
}

#[test]
fn an_installer_that_keeps_running_without_changing_the_version_ends_failed_not_looping() {
    let mut env = env_with(manifest("3.7.0", "setup.exe", SHA_FREE, None));
    let mut state = ProvisionState::default();
    for _ in 0..3 {
        assert!(update(&mut env, &["--update", "--source", "S"], &mut state).launch.is_some());
    }
    let out = update(&mut env, &["--update", "--source", "S"], &mut state);
    assert_eq!((out.step.status(), out.step.exit, out.launch.is_none()), (StepStatus::Failed, EXIT_UPDATE_FAILED, true));
}

#[test]
fn a_dry_run_update_copies_and_starts_nothing() {
    let mut env = env_with(manifest("3.7.0", "setup.exe", SHA_FREE, None));
    let out = update(&mut env, &["--update", "--source", "S", "--dry-run"], &mut ProvisionState::default());
    assert_eq!(out.step.status(), StepStatus::Skipped);
    assert!(env.staged.is_empty() && out.launch.is_none());
}

fn pro(env: &mut FakeEnv) -> StepOutcome {
    silent_install_pro(env, &args(&["--install-pro", "--source", "S"]))
}

#[test]
fn pro_is_installed_from_the_share_after_the_copy_is_verified() {
    let mut env = env_with(manifest("3.6.9", "setup.exe", SHA_FREE, Some(("pro.exe", SHA_PRO))));
    let out = pro(&mut env);
    assert_eq!((out.status(), out.result.code.as_deref()), (StepStatus::Ok, Some("installed")));
    assert_eq!(env.staged, [("pro.exe".to_string(), SHA_PRO.to_string(), StageKind::Pro)]);
    assert_eq!(env.installs.len(), 1);
}

#[test]
fn an_installed_pro_that_already_matches_is_left_alone() {
    let mut env = env_with(manifest("3.6.9", "setup.exe", SHA_FREE, Some(("pro.exe", SHA_PRO))));
    env.installed_pro = Some(SHA_PRO.to_uppercase());
    assert_eq!(pro(&mut env).result.code.as_deref(), Some("already_current"));
    assert!(env.staged.is_empty() && env.installs.is_empty());
}

#[test]
fn a_pro_this_build_would_refuse_at_handshake_is_not_installed() {
    let mut env = env_with(manifest("3.6.9", "setup.exe", SHA_FREE, Some(("pro.exe", SHA_PRO))));
    env.pro_trusted = false;
    let out = pro(&mut env);
    assert_eq!((out.status(), out.exit, out.result.code.as_deref()), (StepStatus::Failed, EXIT_PRO_INSTALL_FAILED, Some("pro_not_trusted")));
    assert!(env.staged.is_empty() && env.installs.is_empty());
}

#[test]
fn a_tampered_pro_exits_32_and_nothing_is_installed() {
    let mut env = env_with(manifest("3.6.9", "setup.exe", SHA_FREE, Some(("pro.exe", SHA_PRO))));
    env.stage_mode = StageMode::Mismatch;
    let out = pro(&mut env);
    assert_eq!((out.exit, out.result.code.as_deref()), (EXIT_HASH_MISMATCH, Some("hash_mismatch")));
    assert!(env.installs.is_empty());
}

#[test]
fn pro_needs_a_manifest_entry_and_reports_an_install_failure_as_30() {
    let mut env = env_with(manifest("3.6.9", "setup.exe", SHA_FREE, None));
    assert_eq!(pro(&mut env).exit, EXIT_PRO_INSTALL_FAILED);
    env.manifest = manifest("3.6.9", "setup.exe", SHA_FREE, Some(("pro.exe", SHA_PRO)));
    env.install_ok = false;
    let out = pro(&mut env);
    assert_eq!((out.status(), out.exit), (StepStatus::Failed, EXIT_PRO_INSTALL_FAILED));
}

#[test]
fn an_unreachable_share_for_pro_is_retry_later_not_a_failure() {
    let mut env = env_with(manifest("3.6.9", "setup.exe", SHA_FREE, Some(("pro.exe", SHA_PRO))));
    env.stage_mode = StageMode::Io;
    assert_eq!(pro(&mut env).status(), StepStatus::RetryLater);
}

#[test]
fn the_silent_installer_runs_in_update_mode_so_it_never_releases_the_licence_seat() {
    assert!(INSTALLER_ARGS.contains(&"/UPDATE") && INSTALLER_ARGS.contains(&"/S"));
    let hooks = include_str!("../../nsis/hooks.nsh");
    let preuninstall = &hooks[hooks.find("!macro NSIS_HOOK_PREUNINSTALL").expect("hook exists")..];
    let guard = &preuninstall[..preuninstall.find("WC_RELEASE_LICENSE_SEAT_OR_ABORT").expect("release call")];
    assert!(guard.contains(r#"GetOptions} $CMDLINE "/UPDATE""#), "the seat release must stay behind the /UPDATE check");
}
