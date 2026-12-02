// SPDX-License-Identifier: AGPL-3.0-or-later
use super::*;

fn elevated() -> bool {
    let elevated = crate::process_privileges::current_process_elevation() == Ok(true);
    if !elevated {
        eprintln!("skipped: needs an elevated test process");
    }
    elevated
}

#[test]
fn token_sid_is_a_real_sid() {
    assert!(current_user_sid().unwrap().starts_with("S-1-5-"));
}

#[test]
fn user_owned_or_user_writable_folder_is_untrusted() {
    // Created by the test process: owned by (or writable for) its user,
    // the same state as a folder pre-created by a standard account.
    let dir = tempfile::tempdir().unwrap();
    assert_eq!(inspect(dir.path()).unwrap(), FolderTrust::Untrusted);
}

#[test]
fn windows_system_folder_is_admin_only() {
    assert_eq!(inspect(&crate::paths::system_directory().unwrap()).unwrap(), FolderTrust::AdminOnly);
}

#[test]
fn missing_folder_is_reported_missing() {
    let dir = tempfile::tempdir().unwrap();
    assert_eq!(inspect(&dir.path().join("absent")).unwrap(), FolderTrust::Missing);
}

#[test]
fn executable_folders_cover_every_machine_binary_location() {
    let names: Vec<_> = subdirs(Path::new(r"C:\ProgramData\WinCommander"))
        .into_iter()
        .map(|path| path.to_string_lossy().to_string())
        .collect();
    for expected in ["bin", r"bin\engine", "fleet-tools", "remote-support", "Scanner", "ShellPriority"] {
        assert!(names.contains(&format!(r"C:\ProgramData\WinCommander\{expected}")));
    }
}

#[test]
fn only_scanner_style_folders_hide_from_users() {
    let root = Path::new(r"C:\ProgramData\WinCommander");
    for hidden in ["fleet-tools", "Scanner", "ShellPriority"] {
        assert!(!users_may_read(&root.join(hidden)), "{hidden}");
    }
    for shown in ["bin", r"bin\engine", "remote-support"] {
        assert!(users_may_read(&root.join(shown)), "{shown}");
    }
}

fn make_junction(link: &Path, target: &Path) {
    let status = std::process::Command::new("cmd")
        .args(["/C", "mklink", "/J"])
        .arg(link)
        .arg(target)
        .output()
        .unwrap()
        .status;
    assert!(status.success(), "mklink /J failed");
}

#[test]
fn repair_deletes_planted_links_and_foreign_files_but_never_follows_a_link() {
    if !elevated() {
        return;
    }
    let scratch = tempfile::tempdir().unwrap();
    // Something a standard user must not be able to make us touch.
    let victim = scratch.path().join("victim");
    std::fs::create_dir(&victim).unwrap();
    std::fs::write(victim.join("canary.txt"), b"keep").unwrap();
    assert_eq!(inspect(&victim).unwrap(), FolderTrust::Untrusted);

    let bin = scratch.path().join("bin");
    std::fs::create_dir(&bin).unwrap();
    // First pass gives `bin` the administrator-only ACL. A test token's default
    // owner can be the user rather than Administrators, so what an
    // administrator would have installed is adopted explicitly.
    windows_repair::repair_for_test(&bin, true).unwrap();
    assert_eq!(inspect(&bin).unwrap(), FolderTrust::AdminOnly);
    std::fs::write(bin.join("kept.exe"), b"installed by an administrator").unwrap();
    adopt_admin_file(&bin.join("kept.exe"), true).unwrap();
    std::fs::create_dir(bin.join("engine")).unwrap();
    windows_repair::repair_for_test(&bin.join("engine"), true).unwrap();
    std::fs::write(bin.join("engine").join("driver.sys"), b"driver").unwrap();
    adopt_admin_file(&bin.join("engine").join("driver.sys"), true).unwrap();
    // Plants: a junction in the folder, one nested a level down, and a
    // file whose ACL lets Everyone write it.
    make_junction(&bin.join("link"), &victim);
    make_junction(&bin.join("engine").join("nested-link"), &victim);
    let planted = bin.join("planted.exe");
    std::fs::write(&planted, b"user editable").unwrap();
    let granted = std::process::Command::new(crate::paths::system_directory().unwrap().join("icacls.exe"))
        .arg(&planted)
        .args(["/grant", "*S-1-1-0:F"])
        .output()
        .unwrap();
    assert!(granted.status.success());

    windows_repair::repair_for_test(&bin, true).unwrap();

    assert!(!bin.join("link").exists() && std::fs::symlink_metadata(bin.join("link")).is_err());
    assert!(std::fs::symlink_metadata(bin.join("engine").join("nested-link")).is_err());
    assert!(!planted.exists(), "a file a non-administrator could write must be removed");
    assert_eq!(std::fs::read(bin.join("kept.exe")).unwrap(), b"installed by an administrator");
    assert_eq!(std::fs::read(bin.join("engine").join("driver.sys")).unwrap(), b"driver");
    // The junction target was neither deleted nor re-owned.
    assert_eq!(std::fs::read(victim.join("canary.txt")).unwrap(), b"keep");
    assert_eq!(inspect(&victim).unwrap(), FolderTrust::Untrusted);
    assert_eq!(inspect(&bin).unwrap(), FolderTrust::AdminOnly);
    assert_eq!(inspect(&bin.join("engine")).unwrap(), FolderTrust::AdminOnly);
}

#[test]
fn repair_replaces_a_link_squatting_on_the_folder_name() {
    if !elevated() {
        return;
    }
    let scratch = tempfile::tempdir().unwrap();
    let victim = scratch.path().join("victim");
    std::fs::create_dir(&victim).unwrap();
    std::fs::write(victim.join("canary.txt"), b"keep").unwrap();
    let bin = scratch.path().join("Scanner");
    make_junction(&bin, &victim);

    windows_repair::repair_for_test(&bin, false).unwrap();

    assert_eq!(inspect(&bin).unwrap(), FolderTrust::AdminOnly);
    assert!(std::fs::read_dir(&bin).unwrap().next().is_none(), "the fresh folder is empty");
    assert_eq!(std::fs::read(victim.join("canary.txt")).unwrap(), b"keep");
    assert_eq!(inspect(&victim).unwrap(), FolderTrust::Untrusted);
}

#[test]
fn an_adopted_file_becomes_administrator_only_whatever_the_token_default_owner() {
    if !elevated() {
        return;
    }
    let scratch = tempfile::tempdir().unwrap();
    let file = scratch.path().join("record.json");
    std::fs::write(&file, b"{}").unwrap();
    let before = std::fs::File::open(&file).unwrap();
    assert!(!handle_is_admin_only(&before, OBJECT_WRITE_MASK).unwrap());
    drop(before);

    adopt_admin_file(&file, true).unwrap();

    let after = std::fs::File::open(&file).unwrap();
    assert!(handle_is_admin_only(&after, OBJECT_WRITE_MASK).unwrap());
}

#[test]
fn adoption_refuses_a_link() {
    if !elevated() {
        return;
    }
    let scratch = tempfile::tempdir().unwrap();
    let victim = scratch.path().join("victim");
    std::fs::create_dir(&victim).unwrap();
    make_junction(&scratch.path().join("link"), &victim);
    assert!(adopt_admin_file(&scratch.path().join("link"), true).is_err());
    assert_eq!(inspect(&victim).unwrap(), FolderTrust::Untrusted);
}
