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

/// Runs the ACL decision over a descriptor built in memory from SDDL: no file, no real owner, no ACL change.
fn sddl_is_admin_only(sddl: &str, mask: u32) -> bool {
    use windows_sys::Win32::Security::{
        Authorization::ConvertStringSecurityDescriptorToSecurityDescriptorW, GetSecurityDescriptorDacl, GetSecurityDescriptorOwner, ACL,
    };
    let text: Vec<u16> = sddl.encode_utf16().chain(Some(0)).collect();
    let mut sd = std::ptr::null_mut();
    // SAFETY: `text` is NUL-terminated; Windows allocates `sd`, which the guard frees after the call.
    unsafe {
        assert_ne!(ConvertStringSecurityDescriptorToSecurityDescriptorW(text.as_ptr(), 1, &mut sd, std::ptr::null_mut()), 0, "bad SDDL {sddl}");
        let _guard = windows_acl::Local(sd);
        let (mut owner, mut defaulted) = (std::ptr::null_mut(), 0);
        GetSecurityDescriptorOwner(sd, &mut owner, &mut defaulted);
        let (mut present, mut acl, mut dacl_defaulted): (i32, *mut ACL, i32) = (0, std::ptr::null_mut(), 0);
        GetSecurityDescriptorDacl(sd, &mut present, &mut acl, &mut dacl_defaulted);
        windows_acl::admin_only(owner, acl, mask).unwrap()
    }
}

const ADMIN_ONLY: &str = "O:BAD:P(A;;FA;;;SY)(A;;FA;;;BA)";

#[test]
fn an_administrator_owned_system_and_administrators_only_descriptor_is_trusted_for_secrets_too() {
    assert!(sddl_is_admin_only(ADMIN_ONLY, u32::MAX));
    assert!(sddl_is_admin_only("O:SYD:P(A;;FA;;;SY)", u32::MAX));
}

#[test]
fn a_user_owned_descriptor_is_untrusted_even_with_perfect_allow_rules() {
    // The pre-created folder: allow rules look right, the standard user still owns it and keeps WRITE_DAC.
    assert!(!sddl_is_admin_only("O:BUD:P(A;;FA;;;SY)(A;;FA;;;BA)", u32::MAX));
    assert!(!sddl_is_admin_only("O:S-1-5-21-1-2-3-1001D:P(A;;FA;;;SY)(A;;FA;;;BA)", OBJECT_WRITE_MASK));
}

#[test]
fn creator_owner_is_not_a_trusted_principal() {
    assert!(!sddl_is_admin_only("O:BAD:P(A;;FA;;;SY)(A;;FA;;;BA)(A;;FA;;;CO)", OBJECT_WRITE_MASK));
    assert!(!sddl_is_admin_only("O:COD:P(A;;FA;;;SY)(A;;FA;;;BA)", OBJECT_WRITE_MASK));
}

#[test]
fn users_read_breaks_a_secret_but_not_a_folder_that_only_needs_to_be_unwritable() {
    let users_read = "O:BAD:P(A;;FA;;;SY)(A;;FA;;;BA)(A;;FR;;;BU)";
    assert!(!sddl_is_admin_only(users_read, u32::MAX), "a secret must not be readable by Users");
    assert!(sddl_is_admin_only(users_read, OBJECT_WRITE_MASK));
    assert!(!sddl_is_admin_only("O:BAD:P(A;;FA;;;SY)(A;;FA;;;BA)(A;;FW;;;BU)", OBJECT_WRITE_MASK));
}

#[test]
fn a_null_dacl_is_untrusted() {
    assert!(!sddl_is_admin_only("O:BAD:NO_ACCESS_CONTROL", u32::MAX));
}
