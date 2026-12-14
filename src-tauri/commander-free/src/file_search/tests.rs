#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn no_indexed_roots_cannot_be_widened_by_an_explicit_scope() {
        assert!(resolve_content_roots(Some(r"V:\Secret".into()), vec![]).unwrap().is_empty());
        assert!(resolve_content_roots(Some(r"V:\Secret".into()), vec![PathBuf::from(r"C:\Public")]).unwrap().is_empty());
    }

    #[test]
    fn query_scope_intersects_current_allowed_roots() {
        let roots = vec![PathBuf::from(r"V:\Allowed")];
        assert_eq!(resolve_content_roots(None, roots.clone()).unwrap(), roots);
        assert_eq!(resolve_content_roots(Some(r"V:\".into()), roots.clone()).unwrap(), roots);
        assert_eq!(resolve_content_roots(Some(r"V:\Allowed\Child".into()), roots.clone()).unwrap(),
            vec![PathBuf::from(r"V:\Allowed\Child")]);
        assert!(resolve_content_roots(Some(r"V:\AllowedOther".into()), roots).unwrap().is_empty());
    }

    #[test]
    fn scope_rejects_empty_and_control_character_requests() {
        assert!(resolve_content_roots(Some("   ".into()), vec![]).is_err());
        assert!(resolve_content_roots(Some("C:\\a\n".into()), vec![]).is_ok());
        assert!(resolve_content_roots(Some("C:\\a\u{0007}b".into()), vec![]).is_err());
    }

    #[test]
    fn query_limits_are_bounded_and_default_to_keyword_search() {
        let default = build_content_query("test".into(), vec![], None, None, None);
        assert_eq!(default.limit, 50);
        assert_eq!(default.offset, 0);
        assert!(default.keyword_only);
        let capped = build_content_query("test".into(), vec![], Some(usize::MAX), Some(usize::MAX), Some(false));
        assert_eq!(capped.limit, 12_000);
        assert_eq!(capped.offset, 10_000);
        assert!(!capped.keyword_only);
    }

    #[test]
    fn default_roots_only_seed_existing_personal_folders() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir(dir.path().join("Desktop")).unwrap();
        std::fs::create_dir(dir.path().join("Private")).unwrap();
        assert_eq!(defaults::default_roots_from(Some(dir.path().to_string_lossy().into_owned())),
            vec![dir.path().join("Desktop")]);
        assert!(defaults::default_roots_from(None).is_empty());
    }

    #[test]
    fn old_settings_migrate_without_inventing_private_bindings() {
        let old: FileSearchSettings = serde_json::from_str(r#"{"roots":[],"exclusions":[]}"#).unwrap();
        assert!(!old.initialized);
        assert!(old.private_roots.is_empty());
        assert_eq!(old.result_limit, 200);
        let mut settings = old;
        settings.private_roots.push(crate::settings::PrivateSearchRoot {
            path: PathBuf::from(r"V:\Docs"), volume_root: PathBuf::from(r"V:\"),
            relative_path: PathBuf::from("Docs"), volume_id: "opaque-header-id".into(),
        });
        let parsed: FileSearchSettings = serde_json::from_slice(&serde_json::to_vec(&settings).unwrap()).unwrap();
        assert_eq!(parsed.private_roots, settings.private_roots);
    }
}

#[test]
fn built_in_exclusions_merge_once_so_user_removals_persist() {
    let mut fs: FileSearchSettings =
        serde_json::from_str(r#"{"roots":[],"exclusions":["node_modules","DIST","*.tmp"],"initialized":true}"#).unwrap();
    assert_eq!(fs.exclusion_defaults_version, 0);
    assert!(defaults::merge_exclusion_defaults(&mut fs));
    assert_eq!(fs.exclusion_defaults_version, defaults::EXCLUSION_DEFAULTS_VERSION);
    for added in [".venv", "venv", "__pycache__", "site-packages", "target", "build"] {
        assert!(fs.exclusions.iter().any(|e| e == added), "{added} merged");
    }
    // Existing entries are kept, not duplicated (compared case-insensitively).
    assert_eq!(fs.exclusions.iter().filter(|e| e.eq_ignore_ascii_case("dist")).count(), 1);
    // Data files are limited by size inside the engine, never blanket-excluded by name.
    assert!(!fs.exclusions.iter().any(|e| matches!(e.as_str(), "*.sql" | "*.csv" | "*.log" | "*.jsonl")));
    // The user removes one; the next pass must not bring it back.
    fs.exclusions.retain(|e| e != "target");
    assert!(!defaults::merge_exclusion_defaults(&mut fs));
    assert!(!fs.exclusions.iter().any(|e| e == "target"));
}

#[test]
fn old_settings_gain_a_default_budget_and_the_cap_is_clamped() {
    let _guard = CAP_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let old: FileSearchSettings = serde_json::from_str(r#"{"roots":[],"exclusions":[]}"#).unwrap();
    assert_eq!((old.max_index_bytes, old.exclusion_defaults_version), (0, 0));
    let saved = serde_json::to_value(&old).unwrap();
    assert!(saved.get("maxIndexBytes").is_some() && saved.get("exclusionDefaultsVersion").is_some());
    // Settings written while a ceiling existed still load; the key is simply ignored.
    let legacy: FileSearchSettings = serde_json::from_str(r#"{"roots":[],"exclusions":[],"indexCeilingBytes":5368709120}"#).unwrap();
    assert_eq!(legacy.max_index_bytes, 0);
    let mut fs = old;
    budget::apply_settings(&fs);
    assert_eq!(budget::cap(), wincmd_search::limits::DEFAULT_MAX_INDEX_BYTES);
    fs.max_index_bytes = 1;
    budget::apply_settings(&fs);
    assert_eq!(budget::cap(), wincmd_search::limits::MIN_MAX_INDEX_BYTES);
    fs.max_index_bytes = 40 * 1024 * 1024 * 1024;
    budget::apply_settings(&fs);
    assert_eq!(budget::cap(), 40 * 1024 * 1024 * 1024, "there is no upper clamp");
    fs.max_index_bytes = 1024 * 1024 * 1024;
    budget::apply_settings(&fs);
    assert_eq!(budget::cap(), 1024 * 1024 * 1024);
}

#[test]
fn private_index_sizes_count_against_the_ordinary_budget() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("a.store"), vec![0u8; 3000]).unwrap();
    budget::record_private_size("vol-test-a", dir.path());
    assert_eq!(budget::private_size("vol-test-a"), 3000);
    assert_eq!(budget::private_size("vol-test-unknown"), 0);
}

/// The cap and the acknowledgement are process-wide; tests that set them must not interleave.
static CAP_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

#[test]
fn a_full_index_is_paused_until_the_user_decides_and_asks_again_after_it_empties() {
    use wincmd_search::types::BudgetState;
    let _guard = CAP_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let mut fs = FileSearchSettings::default();
    budget::apply_settings(&fs);
    assert_eq!(budget::presented_state(BudgetState::Ok), BudgetState::Ok);
    assert_eq!(budget::presented_state(BudgetState::Near), BudgetState::Near);
    assert_eq!(budget::presented_state(BudgetState::Full), BudgetState::Paused);
    // "Keep": the cap the user saw is recorded, so the index is plainly full, not awaiting approval.
    fs.index_cap_ack_bytes = budget::cap();
    budget::apply_settings(&fs);
    assert_eq!(budget::presented_state(BudgetState::Full), BudgetState::Full);
    assert!(!budget::ack_should_clear(BudgetState::Near), "no re-prompt while it hovers near the limit");
    assert!(budget::ack_should_clear(BudgetState::Ok));
    budget::forget_ack();
    assert_eq!(budget::presented_state(BudgetState::Full), BudgetState::Paused);
    // A raise changes the cap, so an old "keep" never silences the new limit.
    fs.index_cap_ack_bytes = 2 * 1024 * 1024 * 1024;
    fs.max_index_bytes = 3 * 1024 * 1024 * 1024;
    budget::apply_settings(&fs);
    assert_eq!(budget::presented_state(BudgetState::Full), BudgetState::Paused);
}


#[test]
fn personal_folders_are_indexed_before_roots_the_user_added() {
    let profile = tempfile::tempdir().unwrap();
    for name in ["Desktop", "Downloads", "Documents"] {
        std::fs::create_dir(profile.path().join(name)).unwrap();
    }
    let defaults = defaults::default_roots_from(Some(profile.path().to_string_lossy().into_owned()));
    assert_eq!(defaults.len(), 3);
    let added = PathBuf::from(r"D:\Projects");
    let roots = vec![added.clone(), defaults[2].clone(), defaults[0].clone()];
    let ordered = defaults::prioritise_roots_by(roots, &defaults);
    assert_eq!(ordered, vec![defaults[0].clone(), defaults[2].clone(), added]);
}

#[test]
fn every_cap_hit_asks_again_so_a_raise_from_13_to_16_gb_prompts_at_the_next_hit() {
    use wincmd_search::types::BudgetState;
    let _guard = CAP_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let gib = 1024 * 1024 * 1024u64;
    // Cap 13 GB is hit and the user asked: still paused until they answer.
    let mut fs = FileSearchSettings { max_index_bytes: 13 * gib, ..FileSearchSettings::default() };
    budget::apply_settings(&fs);
    assert_eq!(budget::cap(), 13 * gib);
    assert_eq!(budget::presented_state(BudgetState::Full), BudgetState::Paused);
    // "Raise by 3 GB": the cap becomes 16 GB and the answer is not carried over.
    fs.max_index_bytes = 16 * gib;
    fs.index_cap_ack_bytes = 0;
    budget::apply_settings(&fs);
    assert_eq!(budget::cap(), 16 * gib);
    assert_eq!(budget::presented_state(BudgetState::Full), BudgetState::Paused, "asked again at the next cap");
    // "Keep 16 GB" quiets only that cap; a later raise to 19 GB asks once more.
    fs.index_cap_ack_bytes = 16 * gib;
    budget::apply_settings(&fs);
    assert_eq!(budget::presented_state(BudgetState::Full), BudgetState::Full);
    fs.max_index_bytes = 19 * gib;
    budget::apply_settings(&fs);
    assert_eq!(budget::presented_state(BudgetState::Full), BudgetState::Paused);
    // Low disk space is reported as such, never as a question the user can answer by raising.
    assert_eq!(budget::presented_state(BudgetState::LowDisk), BudgetState::LowDisk);
}

#[test]
fn free_disk_space_beyond_the_reserve_is_the_only_room_a_raise_can_use() {
    let gib = 1024 * 1024 * 1024u64;
    assert_eq!(budget::room_from(0, 0), u64::MAX, "an unreadable volume does not block");
    assert_eq!(budget::room_from(4 * gib, 500 * gib), 0, "below the 5 GiB reserve");
    assert_eq!(budget::room_from(50 * gib, 500 * gib), 25 * gib, "reserve is 5% of a 500 GiB volume");
    assert_eq!(budget::room_from(8 * gib, 100 * gib), 3 * gib);
}
