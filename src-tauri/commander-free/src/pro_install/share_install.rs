// SPDX-License-Identifier: AGPL-3.0-or-later
// Silent Pro install for `--provision --install-pro` (Lane 2): the file was copied from the rollout
// share and its SHA-256 already checked by the caller. This reuses the same guarded replace as the
// interactive install (admin-only folder, reservation, maintenance lease, rollback on failure).
// It does not call `require_update_entitlement`: at this step the licence may not exist yet.

use super::*;

/// A fresh staging path beside the managed Pro (same volume, administrator-only folder).
pub(crate) fn staging_path() -> Result<PathBuf, String> {
    let install_path = pro_install_path()?;
    let parent = install_path.parent().ok_or("install path has no parent")?;
    std::fs::create_dir_all(parent).map_err(|e| format!("create install dir: {e}"))?;
    crate::paths::machine_security::require_admin_only_dir(parent).map_err(|e| format!("install dir is not administrator-only: {e}"))?;
    Ok(update_replace::StagedFile::new(&install_path).0.clone())
}

pub(crate) fn installed_sha256() -> Option<String> {
    compute_install_path_sha256()
}

pub(crate) async fn install_staged(staged: &std::path::Path, version: &str, sha256: &str) -> Result<(), String> {
    let _staged_cleanup = update_replace::StagedFile(staged.to_path_buf());
    crate::updater::require_update_administrator()?;
    check_pro_version_compatible(Some(version))?;
    let install_path = pro_install_path()?;
    let _reservation = update_guard::reserve_install(&install_path)?;
    verify_pro_package_version(staged, Some(version))?;
    let _maintenance = update_guard::Maintenance::begin(&install_path).await?;
    if install_path.exists() {
        let target = install_path.clone();
        tokio::task::spawn_blocking(move || stop_running_pro_at_path(&target))
            .await
            .map_err(|error| format!("Pro stop worker failed: {error}"))??;
    }
    let version_owned = version.to_string();
    let sha = sha256.to_string();
    update_replace::replace_with_metadata(&install_path, staged, move || {
        write_pro_install_metadata(Some(version_owned), &sha, ProReleaseProof::default())
    })?;
    clear_disabled_markers();
    Ok(())
}
