// SPDX-License-Identifier: AGPL-3.0-or-later
use std::path::{Path, PathBuf};

use windows_sys::Win32::Security::{
    DuplicateTokenEx, SecurityImpersonation, TokenImpersonation, TOKEN_DUPLICATE,
    TOKEN_IMPERSONATE, TOKEN_QUERY,
};
use windows_sys::Win32::System::Threading::OpenProcessToken;

use super::*;

#[test]
fn only_drive_absolute_folders_get_a_global_path() {
    let text = |folder: &str| global_path(folder).map(|wide| String::from_utf16(&wide).unwrap());
    assert_eq!(text(r"C:\Users\Meera").as_deref(), Some(r"\GLOBAL??\C:\Users\Meera"));
    assert_eq!(text(r"d:\").as_deref(), Some(r"\GLOBAL??\D:\"));
    for refused in [
        "",
        "C:",
        r"C:Users",
        r"\\server\share\x",
        r"\??\C:\x",
        r"\\?\C:\x",
        "C:\\a\0b",
        "1:\\x",
        "C:/x",
    ] {
        assert_eq!(text(refused), None, "{refused:?}");
    }
}

#[test]
fn a_path_too_long_for_a_native_name_is_refused() {
    let long = format!(r"C:\{}", "a".repeat(33_000));
    assert!(global_path(&long).is_none());
}

#[test]
fn the_budget_starts_at_the_first_check_and_stays_spent() {
    let start = Instant::now();
    let mut budget = Budget { length: Duration::from_millis(100), deadline: None };
    assert!(!budget.is_spent(start));
    assert!(!budget.is_spent(start + Duration::from_millis(99)));
    assert!(budget.is_spent(start + Duration::from_millis(100)));
    assert!(budget.is_spent(start + Duration::from_secs(5)));
    let mut none = Budget { length: Duration::ZERO, deadline: None };
    assert!(none.is_spent(start), "a zero budget stops at once");
}

#[test]
fn no_token_means_no_gate() {
    assert!(CallerFolderGate::from_peer_token(std::ptr::null_mut(), SEARCH_BUDGET).is_none());
}

#[test]
fn a_spent_budget_stops_before_any_open() {
    let mut gate = this_process_gate(Duration::ZERO);
    assert_eq!(gate.check(&temp_root().display().to_string()), Verdict::Stop);
}

#[test]
fn an_unusable_folder_name_is_denied_not_stopped() {
    let mut gate = this_process_gate(SEARCH_BUDGET);
    assert_eq!(gate.check(r"\\server\share"), Verdict::Deny);
    assert_eq!(gate.check(""), Verdict::Deny);
}

/// This process's own token as an impersonation token, standing in for a pipe client.
fn this_process_gate(budget: Duration) -> CallerFolderGate {
    let mut process = std::ptr::null_mut();
    let access = TOKEN_QUERY | TOKEN_DUPLICATE | TOKEN_IMPERSONATE;
    assert_ne!(unsafe { OpenProcessToken(GetCurrentProcess(), access, &mut process) }, 0);
    let mut copy = std::ptr::null_mut();
    let made = unsafe {
        DuplicateTokenEx(
            process,
            TOKEN_QUERY | TOKEN_DUPLICATE | TOKEN_IMPERSONATE,
            std::ptr::null_mut(),
            SecurityImpersonation,
            TokenImpersonation,
            &mut copy,
        )
    };
    unsafe { CloseHandle(process) };
    assert_ne!(made, 0);
    let gate = CallerFolderGate::from_peer_token(copy, budget).expect("token copy");
    unsafe { CloseHandle(copy) };
    gate
}

fn temp_root() -> PathBuf {
    std::env::temp_dir()
}

/// A folder of our own under the system temp folder, removed with its ACL changes undone.
struct Sandbox {
    root: PathBuf,
    sid: String,
}

impl Sandbox {
    fn new() -> Self {
        let unique = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_nanos());
        let root = temp_root().join(format!("wc-gate-test-{}-{unique}", std::process::id()));
        std::fs::create_dir_all(&root).unwrap();
        Self { root, sid: current_user_sid() }
    }

    fn icacls(&self, path: &Path, args: &[&str]) -> bool {
        std::process::Command::new("icacls")
            .arg(path)
            .args(args)
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status()
            .is_ok_and(|status| status.success())
    }
}

impl Drop for Sandbox {
    fn drop(&mut self) {
        let _ = std::fs::read_dir(&self.root).map(|entries| {
            for entry in entries.flatten() {
                self.icacls(&entry.path(), &["/remove:d", &format!("*{}", self.sid)]);
            }
        });
        self.icacls(&self.root, &["/remove:d", &format!("*{}", self.sid)]);
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

fn current_user_sid() -> String {
    let output = std::process::Command::new("whoami")
        .args(["/user", "/fo", "csv", "/nh"])
        .output()
        .unwrap();
    let text = String::from_utf8_lossy(&output.stdout);
    text.trim().rsplit(',').next().unwrap().trim_matches('"').to_owned()
}

#[test]
fn the_callers_own_open_decides_listing_rights() {
    let sandbox = Sandbox::new();
    let open = sandbox.root.join("open");
    let shut = sandbox.root.join("shut");
    let file = sandbox.root.join("plain.txt");
    std::fs::create_dir(&open).unwrap();
    std::fs::create_dir(&shut).unwrap();
    std::fs::write(&file, b"x").unwrap();
    let mut gate = this_process_gate(SEARCH_BUDGET);
    let verdict = |gate: &mut CallerFolderGate, path: &Path| gate.check(&path.display().to_string());

    assert_eq!(verdict(&mut gate, &open), Verdict::Allow);
    assert_eq!(verdict(&mut gate, &sandbox.root.join("missing")), Verdict::Deny);
    assert_eq!(verdict(&mut gate, &file), Verdict::Deny, "a file is not a folder");

    // A deny entry beats even an elevated token when no backup intent is claimed. If it
    // does not take effect here (unusual ACL policy), the precondition fails and we skip.
    let denied = sandbox.icacls(&shut, &["/deny", &format!("*{}:(RD)", sandbox.sid)]);
    if !denied || std::fs::read_dir(&shut).is_ok() {
        eprintln!("SKIPPED: could not deny list access on the temp folder; nothing to assert");
        return;
    }
    assert_eq!(verdict(&mut gate, &shut), Verdict::Deny);
    assert_eq!(verdict(&mut gate, &open), Verdict::Allow);
}
