//! The reported ACL shape on a temp tree: a folder with no SYSTEM entry,
//! inheritance removed, holding the selected container. A restricted copy of
//! this process's token stands in for the SYSTEM service; the plain token is
//! the caller who owns the folder.

use super::*;
use std::os::windows::fs::OpenOptionsExt;
use windows_sys::Win32::Foundation::{CloseHandle, LocalFree, HANDLE};
use windows_sys::Win32::Security::Authorization::ConvertStringSidToSidW;
use windows_sys::Win32::Security::{
    CreateRestrictedToken, DISABLE_MAX_PRIVILEGE, SID_AND_ATTRIBUTES, TOKEN_ASSIGN_PRIMARY,
    TOKEN_DUPLICATE, TOKEN_IMPERSONATE, TOKEN_QUERY,
};
use windows_sys::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};

const AUTHENTICATED_USERS: &str = "S-1-5-11";
const ADMINISTRATORS: &str = "S-1-5-32-544";

struct Token(HANDLE);

impl Drop for Token {
    fn drop(&mut self) {
        unsafe { CloseHandle(self.0) };
    }
}

fn process_token() -> Token {
    let mut token = std::ptr::null_mut();
    let access = TOKEN_QUERY | TOKEN_DUPLICATE | TOKEN_IMPERSONATE | TOKEN_ASSIGN_PRIMARY;
    assert_ne!(unsafe { OpenProcessToken(GetCurrentProcess(), access, &mut token) }, 0);
    Token(token)
}

/// A copy of `from` with the listed groups deny-only and every privilege except bypass-traverse removed.
fn restricted_without(from: &Token, groups: &[&str]) -> Result<Token, std::io::Error> {
    let sids: Vec<_> = groups
        .iter()
        .map(|group| {
            let text: Vec<u16> = group.encode_utf16().chain([0]).collect();
            let mut sid = std::ptr::null_mut();
            assert_ne!(unsafe { ConvertStringSidToSidW(text.as_ptr(), &mut sid) }, 0);
            sid
        })
        .collect();
    let disabled: Vec<SID_AND_ATTRIBUTES> =
        sids.iter().map(|&sid| SID_AND_ATTRIBUTES { Sid: sid, Attributes: 0 }).collect();
    let mut restricted = std::ptr::null_mut();
    let created = unsafe {
        CreateRestrictedToken(
            from.0,
            DISABLE_MAX_PRIVILEGE,
            disabled.len() as u32,
            disabled.as_ptr(),
            0,
            std::ptr::null(),
            0,
            std::ptr::null(),
            &mut restricted,
        )
    };
    let error = std::io::Error::last_os_error();
    for sid in sids {
        unsafe { LocalFree(sid as _) };
    }
    if created == 0 {
        return Err(error);
    }
    Ok(Token(restricted))
}

/// This process's token as a service that matches no ACE on the folder: Authenticated Users is deny-only, and so is
/// Administrators plus every privilege removed, because an elevated token (a CI runner's) would otherwise bypass the
/// folder's DACL through its group or its backup/restore privileges and the "refused" cases would never be refused.
fn service_stand_in(from: &Token) -> Token {
    // A standard-user token has no Administrators group to disable, which CreateRestrictedToken may reject.
    match restricted_without(from, &[AUTHENTICATED_USERS, ADMINISTRATORS]) {
        Ok(token) => {
            STAND_IN_VARIANT.store(1, std::sync::atomic::Ordering::SeqCst);
            token
        }
        Err(first) => {
            STAND_IN_FIRST_ERROR.store(first.raw_os_error().unwrap_or(-1), std::sync::atomic::Ordering::SeqCst);
            STAND_IN_VARIANT.store(2, std::sync::atomic::Ordering::SeqCst);
            restricted_without(from, &[AUTHENTICATED_USERS]).unwrap_or_else(|error| panic!("{error}"))
        }
    }
}

static STAND_IN_VARIANT: std::sync::atomic::AtomicI32 = std::sync::atomic::AtomicI32::new(0);
static STAND_IN_FIRST_ERROR: std::sync::atomic::AtomicI32 = std::sync::atomic::AtomicI32::new(0);

/// What a failed "the folder refuses the service" assertion needs to be understood from a CI log alone.
fn refusal_diagnostics(folder: &Path, file: &Path) -> String {
    let run = |program: &str, args: &[&str], extra: Option<&Path>| {
        let mut command = std::process::Command::new(program);
        command.args(args);
        if let Some(path) = extra {
            command.arg(path);
        }
        command.output().map_or_else(
            |error| format!("{program}: {error}"),
            |out| String::from_utf8_lossy(&out.stdout).into_owned(),
        )
    };
    format!(
        "\nstand-in variant {} (1 = Authenticated Users + Administrators deny-only, 2 = fallback; first error {})\n\
         folder acl:\n{}file acl:\n{}whoami /groups:\n{}whoami /priv:\n{}",
        STAND_IN_VARIANT.load(std::sync::atomic::Ordering::SeqCst),
        STAND_IN_FIRST_ERROR.load(std::sync::atomic::Ordering::SeqCst),
        run("icacls", &[], Some(folder)),
        run("icacls", &[], Some(file)),
        run("whoami", &["/groups", "/fo", "list"], None),
        run("whoami", &["/priv", "/fo", "list"], None),
    )
}

fn current_user_sid() -> String {
    let output = std::process::Command::new("whoami")
        .args(["/user", "/fo", "csv", "/nh"])
        .output()
        .unwrap();
    let text = String::from_utf8_lossy(&output.stdout);
    text.trim().rsplit(',').next().unwrap().trim_matches('"').to_owned()
}

fn icacls(path: &Path, args: &[&str]) {
    let status = std::process::Command::new("icacls")
        .arg(path)
        .args(args)
        .stdout(std::process::Stdio::null())
        .status()
        .unwrap();
    assert!(status.success(), "icacls {} {args:?}", path.display());
}

/// `root\New folder\test3`, shaped like the reported `D:\Vault\New folder\test3`.
struct Fixture {
    root: PathBuf,
    folder: PathBuf,
    file: PathBuf,
    user: String,
}

impl Fixture {
    fn new(tag: &str) -> Self {
        let root = std::env::temp_dir().join(format!("wc-chpw-acl-{tag}-{}", std::process::id()));
        let folder = root.join("New folder");
        std::fs::create_dir_all(&folder).unwrap();
        let file = folder.join("test3");
        std::fs::write(&file, vec![7u8; 1 << 16]).unwrap();
        let user = format!("*{}", current_user_sid());
        // The file grants its reader directly, like a WinCommander container ACL that names SYSTEM.
        icacls(&file, &["/inheritance:r", "/grant:r", &format!("{user}:F")]);
        icacls(&folder, &["/inheritance:r", "/grant:r", &format!("*{AUTHENTICATED_USERS}:(OI)(CI)F")]);
        // On a CI runner `/inheritance:r` left SYSTEM, Administrators and the runner's own account on both entries
        // as explicit ACEs, and the stand-in token still holds that account, so the folder never refused it.
        // Strip them; the owner keeps WRITE_DAC and `Drop` grants the user back for cleanup.
        let _ = std::process::Command::new("icacls")
            .arg(&folder)
            .args(["/remove:g", "*S-1-5-18", "*S-1-5-32-544", &user])
            .stdout(std::process::Stdio::null())
            .status();
        let _ = std::process::Command::new("icacls")
            .arg(&file)
            .args(["/remove:g", "*S-1-5-18", "*S-1-5-32-544"])
            .stdout(std::process::Stdio::null())
            .status();
        Self { root, folder, file, user }
    }

    fn path(&self) -> &str {
        self.file.to_str().unwrap()
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        // The owner keeps WRITE_DAC, so the folder can always be handed back before deletion.
        let _ = std::process::Command::new("icacls")
            .arg(&self.folder)
            .args(["/grant", &format!("{}:(OI)(CI)F", self.user)])
            .stdout(std::process::Stdio::null())
            .status();
        let _ = std::process::Command::new("icacls")
            .arg(&self.file)
            .args(["/grant", &format!("{}:F", self.user)])
            .stdout(std::process::Stdio::null())
            .status();
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

fn os(result: std::io::Result<impl Sized>) -> String {
    match result {
        Ok(_) => "ok".into(),
        Err(error) => format!("os error {}", error.raw_os_error().unwrap_or(-1)),
    }
}

/// Prints, for the service stand-in, the OS result of every step the target lookup takes.
#[test]
fn the_service_lookup_steps_and_their_os_errors_on_a_folder_without_a_system_entry() {
    let fixture = Fixture::new("steps");
    let store = crate::vault_access::test_windows_fs_store(fixture.root.join("policy"));
    let caller = process_token();
    let service = service_stand_in(&caller);
    let fs = WindowsVaultFs;
    let (steps, mount_route, change) = with_caller_impersonation(service.0, || {
        let canonical = std::fs::canonicalize(&fixture.file);
        let steps = vec![
            ("std::fs::symlink_metadata(file)", os(std::fs::symlink_metadata(&fixture.file))),
            ("std::fs::canonicalize(file)", os(std::fs::canonicalize(&fixture.file))),
            ("std::fs::File::open(file)", os(std::fs::File::open(&fixture.file))),
            ("std::fs::canonicalize(parent folder)", os(std::fs::canonicalize(&fixture.folder))),
            (
                "WindowsVaultFs::normalize_existing_container_path",
                format!("{:?}", fs.normalize_existing_container_path(&fixture.file).map(drop)),
            ),
            ("WindowsVaultFs::stable_file_identity", format!("{:?}", fs.stable_file_identity(&fixture.file).map(drop))),
            (
                "WindowsVaultFs::normalize_personal_creation_path(canonical)",
                format!("{:?}", fs.normalize_personal_creation_path(canonical.as_ref().unwrap()).map(drop)),
            ),
        ];
        Ok((
            steps,
            store.selected_container_mount_route(fixture.path(), "S-1-5-21-owner", 7).map(drop),
            store.password_change_target(fixture.path(), "S-1-5-21-owner", 7).map(drop),
        ))
    })
    .unwrap();
    for (step, result) in &steps {
        println!("service stand-in | {step} -> {result}");
    }
    println!("service stand-in | selected_container_mount_route (mount) -> {mount_route:?}");
    println!("service stand-in | password_change_target -> {change:?}");
    assert_eq!(steps[3].1, "os error 5", "the folder refuses the service{}", refusal_diagnostics(&fixture.folder, &fixture.file));
    assert_eq!(steps[6].1, "Err(Validation)", "and that refusal becomes Validation");
    assert_eq!(mount_route, Ok(()), "a mount never canonicalizes the parent");
    assert_eq!(change, Err(VaultError::Validation));
}

#[test]
fn a_caller_who_owns_the_folder_resolves_the_target_even_when_the_service_cannot() {
    let fixture = Fixture::new("owner");
    let store = crate::vault_access::test_windows_fs_store(fixture.root.join("policy"));
    let caller = process_token();
    let service = service_stand_in(&caller);
    let change = with_caller_impersonation(service.0, || {
        Ok(store.password_change_target_as_caller(fixture.path(), "S-1-5-21-owner", 7, caller.0))
    })
    .unwrap();
    let target = change.expect("the caller can open its own folder");
    assert!(target.container_path.ends_with(r"New folder\test3"));
    assert!(hold_password_change_files(&target, &[], caller.0).is_ok());
}

#[test]
fn a_caller_the_folder_refuses_gets_access_denied_never_not_found() {
    let fixture = Fixture::new("denied");
    let store = crate::vault_access::test_windows_fs_store(fixture.root.join("policy"));
    let refused = service_stand_in(&process_token());
    assert_eq!(
        store.password_change_target_as_caller(fixture.path(), "S-1-5-21-owner", 7, refused.0),
        Err(TargetLookupError::File(FileFault::AccessDenied)),
        "{}",
        refusal_diagnostics(&fixture.folder, &fixture.file)
    );
}

#[test]
fn a_missing_container_or_folder_is_not_found() {
    let fixture = Fixture::new("missing");
    let store = crate::vault_access::test_windows_fs_store(fixture.root.join("policy"));
    let caller = process_token();
    for missing in [fixture.folder.join("gone.hc"), fixture.root.join("no folder").join("gone.hc")] {
        assert_eq!(
            store.password_change_target_as_caller(missing.to_str().unwrap(), "S-1-5-21-owner", 7, caller.0),
            Err(TargetLookupError::File(FileFault::NotFound)),
            "{}",
            missing.display()
        );
    }
}

#[test]
fn a_container_another_program_holds_exclusively_is_in_use() {
    let fixture = Fixture::new("in-use");
    let store = crate::vault_access::test_windows_fs_store(fixture.root.join("policy"));
    let caller = process_token();
    let exclusive = std::fs::OpenOptions::new().read(true).share_mode(0).open(&fixture.file).unwrap();
    assert_eq!(
        store.password_change_target_as_caller(fixture.path(), "S-1-5-21-owner", 7, caller.0),
        Err(TargetLookupError::File(FileFault::InUse))
    );
    assert_eq!(container_fault_as_caller(fixture.path(), caller.0), Some(FileFault::InUse));
    drop(exclusive);
    assert_eq!(container_fault_as_caller(fixture.path(), caller.0), None);
}

#[test]
fn os_errors_map_to_the_contract_codes() {
    for (code, fault) in [
        (2, Some(FileFault::NotFound)),
        (3, Some(FileFault::NotFound)),
        (21, Some(FileFault::NotFound)),
        (123, Some(FileFault::NotFound)),
        (5, Some(FileFault::AccessDenied)),
        (32, Some(FileFault::InUse)),
        (33, Some(FileFault::InUse)),
        (1, None),
    ] {
        assert_eq!(FileFault::from_io(&std::io::Error::from_raw_os_error(code)), fault, "{code}");
    }
    assert_eq!(FileFault::NotFound.code(), "vault_file_not_found");
    assert_eq!(FileFault::AccessDenied.code(), "vault_access_denied");
    assert_eq!(FileFault::InUse.code(), "vault_file_in_use");
}

#[test]
fn the_caller_renames_a_file_in_a_folder_the_service_cannot_open_and_the_note_follows_it() {
    let fixture = Fixture::new("rename");
    let store = crate::vault_access::test_windows_fs_store(fixture.root.join("policy"));
    let caller = process_token();
    let service = service_stand_in(&caller);
    let renamed = fixture.folder.join("Test three");
    let new_path = renamed.to_str().unwrap();
    let target = with_caller_impersonation(service.0, || {
        Ok(store.password_change_target_as_caller(fixture.path(), "S-1-5-21-owner", 7, caller.0))
    })
    .unwrap()
    .unwrap();
    store.note_hidden_part(&target).unwrap();
    let acl_before = snapshot_one_acl(&fixture.file).unwrap();
    assert!(acl_before.dacl_protected);
    assert_eq!(
        rename_container_as_caller(&target.container_path, &target.container_identity, new_path, service.0),
        Err(RenameFault::File(FileFault::AccessDenied)),
        "the service's own token never renames it{}",
        refusal_diagnostics(&fixture.folder, &fixture.file)
    );
    assert_eq!(prove_rename_access_as_caller(&target, caller.0), Ok(()));
    assert_eq!(target_exists_as_caller(new_path, caller.0), Ok(false));
    assert_eq!(
        rename_container_as_caller(&target.container_path, &target.container_identity, new_path, caller.0),
        Ok(())
    );
    let saved = with_caller_impersonation(service.0, || store.move_records_for_rename(&target, "Test three"));
    assert_eq!(saved, Ok(()));
    assert!(renamed.is_file() && !fixture.file.exists());
    assert_eq!(WindowsVaultFs.stable_file_identity(&renamed).unwrap(), target.container_identity);
    let acl_after = snapshot_one_acl(&renamed).unwrap();
    assert_eq!(
        (acl_after.descriptor, acl_after.dacl_protected),
        (acl_before.descriptor, true),
        "a same-folder rename keeps the file's own ACL"
    );
    assert_eq!(store.has_hidden_part(&target.container_identity), Ok(true));
    let notes = std::fs::read_to_string(fixture.root.join("policy").join("vault-hidden-parts-v1.json")).unwrap();
    assert!(notes.contains(r"New folder\\Test three"), "{notes}");
    assert_eq!(target_exists_as_caller(new_path, caller.0), Ok(true));
}