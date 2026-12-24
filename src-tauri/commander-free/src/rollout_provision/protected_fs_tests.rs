// SPDX-License-Identifier: AGPL-3.0-or-later
// Attack-named tests for the rollout folder and secret writer, over an in-memory disk.

use super::protected_fs_fake::{FakeFs, Node};
use super::protected_fs::*;
use super::ports::FileRead;
use std::path::{Path, PathBuf};


const ROOT: &str = r"C:\PD\WinCommander";
const DIR: &str = r"C:\PD\WinCommander\rollout";
const PRIVATE: &str = r"C:\PD\WinCommander\rollout\private";
const TOKEN: &str = r"C:\PD\WinCommander\rollout\enrol-token.json";

fn secure(fs: &mut FakeFs) {
    fs.put(ROOT, Node::Dir { trusted: true });
}

fn write(fs: &mut FakeFs) -> Result<(), String> {
    write_secret(fs, Path::new(DIR), "enrol-token.json", b"SECRET", "u1")
}

#[test]
fn a_missing_folder_is_created_locked_and_the_secret_lands_in_a_trusted_plain_file() {
    let mut fs = FakeFs::elevated();
    secure(&mut fs);
    write(&mut fs).unwrap();
    assert_eq!(fs.nodes[Path::new(DIR)], Node::Dir { trusted: true });
    assert_eq!(fs.nodes[Path::new(PRIVATE)], Node::Dir { trusted: true });
    assert_eq!(fs.file(TOKEN), Some((&b"SECRET".to_vec(), true, 1)));
    assert!(fs.nodes.keys().all(|p| !p.to_string_lossy().ends_with(".tmp")), "the temp file is gone");
}

#[test]
fn a_folder_a_standard_user_pre_created_and_still_owns_is_taken_over_before_any_secret_is_written() {
    let mut fs = FakeFs::elevated();
    secure(&mut fs);
    // The user owns it and has already planted a file and a sub-folder inside.
    fs.put(DIR, Node::Dir { trusted: false });
    fs.put(r"C:\PD\WinCommander\rollout\spy.txt", Node::File { bytes: b"x".to_vec(), trusted: false, links: 1 });
    fs.put(PRIVATE, Node::Dir { trusted: false });
    write(&mut fs).unwrap();
    let repaired = fs.log.iter().position(|l| l.starts_with("repair_dir C:\\PD\\WinCommander\\rollout")).expect("folder was taken over");
    let created = fs.log.iter().position(|l| l.starts_with("create_new")).unwrap();
    assert!(repaired < created, "the folder is repaired before the secret exists");
    assert!(fs.file(r"C:\PD\WinCommander\rollout\spy.txt").is_none(), "planted content is deleted, not trusted");
    assert_eq!(fs.nodes[Path::new(DIR)], Node::Dir { trusted: true });
    assert!(fs.file(TOKEN).is_some());
}

#[test]
fn a_standard_process_refuses_a_user_owned_folder_and_writes_nothing() {
    let mut fs = FakeFs::standard_user();
    secure(&mut fs);
    fs.put(DIR, Node::Dir { trusted: false });
    let error = write(&mut fs).unwrap_err();
    assert!(error.contains("administrator"), "{error}");
    assert!(!fs.did("create_new") && !fs.did("repair_dir") && fs.file(TOKEN).is_none());
}

#[test]
fn a_folder_that_cannot_be_taken_over_is_refused() {
    let mut fs = FakeFs::elevated();
    secure(&mut fs);
    fs.put(DIR, Node::Dir { trusted: false });
    fs.refuse_repair = true;
    assert!(write(&mut fs).is_err());
    assert!(!fs.did("create_new"));
}

#[test]
fn a_junction_squatting_on_the_folder_name_is_replaced_never_followed() {
    let mut fs = FakeFs::elevated();
    secure(&mut fs);
    fs.put(r"D:\elsewhere", Node::Dir { trusted: false });
    fs.put(r"D:\elsewhere\canary.txt", Node::File { bytes: b"keep".to_vec(), trusted: false, links: 1 });
    fs.put(DIR, Node::Link { target: PathBuf::from(r"D:\elsewhere") });
    write(&mut fs).unwrap();
    assert_eq!(fs.nodes[Path::new(DIR)], Node::Dir { trusted: true }, "the link was replaced by a real folder");
    assert_eq!(fs.nodes.keys().filter(|p| p.starts_with(r"D:\elsewhere")).count(), 2, "nothing was created below the link target");
    assert_eq!(fs.file(r"D:\elsewhere\canary.txt").unwrap().0, b"keep");
}

#[test]
fn a_junction_planted_at_the_secret_name_is_removed_itself_and_its_target_is_never_written() {
    let mut fs = FakeFs::elevated();
    secure(&mut fs);
    fs.put(DIR, Node::Dir { trusted: true });
    fs.put(PRIVATE, Node::Dir { trusted: true });
    fs.put(r"D:\victim.txt", Node::File { bytes: b"victim".to_vec(), trusted: false, links: 1 });
    fs.put(TOKEN, Node::Link { target: PathBuf::from(r"D:\victim.txt") });
    write(&mut fs).unwrap();
    assert_eq!(fs.file(r"D:\victim.txt").unwrap().0, b"victim", "nothing was written through the link");
    assert_eq!(fs.file(TOKEN), Some((&b"SECRET".to_vec(), true, 1)), "a fresh plain file replaced the link");
}

#[test]
fn a_pre_planted_secret_file_is_replaced_by_a_new_trusted_one_not_overwritten_in_place() {
    let mut fs = FakeFs::elevated();
    secure(&mut fs);
    fs.put(DIR, Node::Dir { trusted: true });
    fs.put(PRIVATE, Node::Dir { trusted: true });
    fs.put(TOKEN, Node::File { bytes: b"old".to_vec(), trusted: false, links: 1 });
    write(&mut fs).unwrap();
    assert_eq!(fs.file(TOKEN), Some((&b"SECRET".to_vec(), true, 1)));
    assert!(!fs.did("remove C:\\PD\\WinCommander\\rollout\\enrol-token.json"), "a plain file is replaced by the rename itself");
}

#[test]
fn a_temp_name_someone_pre_created_is_never_written_into() {
    let mut fs = FakeFs::elevated();
    secure(&mut fs);
    fs.put(DIR, Node::Dir { trusted: true });
    fs.put(PRIVATE, Node::Dir { trusted: true });
    fs.put(r"C:\PD\WinCommander\rollout\private\u1.tmp", Node::Link { target: PathBuf::from(r"D:\victim.txt") });
    fs.put(r"D:\victim.txt", Node::File { bytes: b"victim".to_vec(), trusted: false, links: 1 });
    assert!(write(&mut fs).is_err(), "CREATE_NEW refuses an existing name");
    assert_eq!(fs.file(r"D:\victim.txt").unwrap().0, b"victim");
    assert!(fs.file(TOKEN).is_none());
}

#[test]
fn a_hard_linked_or_user_owned_secret_is_not_trusted_when_read_back() {
    let mut fs = FakeFs::elevated();
    fs.put(TOKEN, Node::File { bytes: b"{}".to_vec(), trusted: true, links: 2 });
    assert_eq!(read_trusted(&mut fs, Path::new(DIR), "enrol-token.json", true, 1024), FileRead::Untrusted);
    fs.put(TOKEN, Node::File { bytes: b"{}".to_vec(), trusted: false, links: 1 });
    assert_eq!(read_trusted(&mut fs, Path::new(DIR), "enrol-token.json", true, 1024), FileRead::Untrusted);
    fs.put(TOKEN, Node::Link { target: PathBuf::from(r"D:\x") });
    assert_eq!(read_trusted(&mut fs, Path::new(DIR), "enrol-token.json", true, 1024), FileRead::Untrusted);
    fs.put(TOKEN, Node::File { bytes: b"{}".to_vec(), trusted: true, links: 1 });
    assert_eq!(read_trusted(&mut fs, Path::new(DIR), "enrol-token.json", true, 1024), FileRead::Data(b"{}".to_vec()));
    assert_eq!(read_trusted(&mut fs, Path::new(DIR), "enrol-token.json", true, 1), FileRead::Untrusted, "too large");
    assert_eq!(read_trusted(&mut fs, Path::new(DIR), "absent.json", false, 1024), FileRead::Missing);
}

#[test]
fn plain_rollout_files_and_the_folder_are_never_requested_readable_by_other_accounts() {
    // OBS (lab retest): a standard user cannot open provision-result.json. That is the design, not a bug:
    // the folder holds enrol-token.json, so the folder and every file in it are admin-only, results included.
    // The docs say so now; this pins the behaviour so nobody loosens it to match an old "readable by users" note.
    let mut fs = FakeFs::elevated();
    secure(&mut fs);
    let result = format!(r"{DIR}\provision-result.json");
    // Already trusted so the folder repair keeps it; adoption is what is under test.
    fs.put(&result, Node::File { bytes: b"{}".to_vec(), trusted: true, links: 1 });
    write_plain(&mut fs, Path::new(DIR), "provision-result.json", b"{}", |_, _| Ok(())).unwrap();
    assert!(!fs.private_requests.is_empty());
    assert!(fs.private_requests.iter().all(|(_, private)| *private), "every check, repair and adoption asked for admin-only: {:?}", fs.private_requests);
    assert!(fs.private_requests.iter().any(|(what, _)| what.starts_with("adopt_file ") && what.ends_with("provision-result.json")));
    assert!(fs.private_requests.iter().any(|(what, _)| what.starts_with("dir_trust ") && what.ends_with("rollout")));
}
