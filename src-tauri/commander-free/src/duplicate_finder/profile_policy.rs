// SPDX-License-Identifier: AGPL-3.0-or-later
use std::{
    fs,
    path::{Path, PathBuf},
    ptr,
};
use windows_sys::Win32::{
    Foundation::{CloseHandle, LocalFree},
    Security::{
        Authorization::ConvertSidToStringSidW, GetTokenInformation, TokenUser, TOKEN_QUERY,
        TOKEN_USER,
    },
    System::{
        SystemInformation::GetWindowsDirectoryW,
        Threading::{GetCurrentProcess, OpenProcessToken},
    },
};
use winreg::{enums::HKEY_LOCAL_MACHINE, RegKey};

/// The home-directory label and each browser profile's label and path.
type ProfileSet = (String, Vec<(String, PathBuf)>);

const UNAVAILABLE: &str = "user profile locations could not be verified";
const OTHER_PROFILE: &str = "another user profile is protected";

fn current_sid() -> Result<String, &'static str> {
    let mut token = ptr::null_mut();
    if unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) } == 0 {
        return Err(UNAVAILABLE);
    }
    let mut bytes = 0;
    unsafe {
        GetTokenInformation(token, TokenUser, ptr::null_mut(), 0, &mut bytes);
    }
    let mut data = vec![0usize; (bytes as usize).div_ceil(std::mem::size_of::<usize>())];
    let ok = bytes != 0
        && unsafe {
            GetTokenInformation(
                token,
                TokenUser,
                data.as_mut_ptr().cast(),
                bytes,
                &mut bytes,
            )
        } != 0;
    unsafe {
        CloseHandle(token);
    }
    if !ok {
        return Err(UNAVAILABLE);
    }
    let sid = unsafe { (*data.as_ptr().cast::<TOKEN_USER>()).User.Sid };
    let mut value = ptr::null_mut();
    if unsafe { ConvertSidToStringSidW(sid, &mut value) } == 0 || value.is_null() {
        return Err(UNAVAILABLE);
    }
    let mut length = 0;
    unsafe {
        while *value.add(length) != 0 {
            length += 1;
        }
    }
    let result = String::from_utf16(unsafe { std::slice::from_raw_parts(value, length) })
        .map_err(|_| UNAVAILABLE);
    unsafe {
        LocalFree(value.cast());
    }
    let sid = result?;
    #[cfg(feature = "experimental-disk-tree-delete")]
    ensure_session_identity(&sid, &session_user_sid()?)?;
    Ok(sid)
}

#[cfg(feature = "experimental-disk-tree-delete")]
fn ensure_session_identity(process_sid: &str, session_sid: &str) -> Result<(), &'static str> {
    if process_sid.is_empty() || session_sid.is_empty() {
        return Err(UNAVAILABLE);
    }
    if !process_sid.eq_ignore_ascii_case(session_sid) {
        return Err("the app runs as a different Windows user than the signed-in session");
    }
    Ok(())
}

// Resolve the account for this process's Windows logon session through WTS,
// rather than trusting environment variables inherited through elevation.
// An unavailable or ambiguous account fails closed.
#[cfg(feature = "experimental-disk-tree-delete")]
fn session_user_sid() -> Result<String, &'static str> {
    use windows_sys::Win32::{
        Security::{LookupAccountNameW, SID_NAME_USE},
        System::{
            RemoteDesktop::{
                ProcessIdToSessionId, WTSDomainName, WTSFreeMemory, WTSQuerySessionInformationW,
                WTSUserName, WTS_CURRENT_SERVER_HANDLE,
            },
            Threading::GetCurrentProcessId,
        },
    };
    fn query(session: u32, class: i32) -> Result<String, &'static str> {
        let mut value = ptr::null_mut();
        let mut bytes = 0;
        let ok = unsafe {
            WTSQuerySessionInformationW(
                WTS_CURRENT_SERVER_HANDLE,
                session,
                class,
                &mut value,
                &mut bytes,
            )
        };
        if ok == 0 || value.is_null() || bytes < 2 || bytes % 2 != 0 || bytes > 65536 {
            if !value.is_null() {
                unsafe { WTSFreeMemory(value.cast()) };
            }
            return Err(UNAVAILABLE);
        }
        let units = unsafe { std::slice::from_raw_parts(value, (bytes / 2) as usize) };
        let result = units
            .iter()
            .position(|unit| *unit == 0)
            .and_then(|end| String::from_utf16(&units[..end]).ok())
            .ok_or(UNAVAILABLE);
        unsafe { WTSFreeMemory(value.cast()) };
        result
    }
    let mut session = 0;
    if unsafe { ProcessIdToSessionId(GetCurrentProcessId(), &mut session) } == 0 {
        return Err(UNAVAILABLE);
    }
    let username = query(session, WTSUserName)?;
    let domain = query(session, WTSDomainName)?;
    if username.is_empty() || domain.is_empty() || username.contains('\\') || domain.contains('\\')
    {
        return Err(UNAVAILABLE);
    }
    let account: Vec<u16> = format!("{domain}\\{username}")
        .encode_utf16()
        .chain(Some(0))
        .collect();
    let mut sid_len = 0;
    let mut domain_len = 0;
    let mut kind: SID_NAME_USE = 0;
    unsafe {
        LookupAccountNameW(
            ptr::null(),
            account.as_ptr(),
            ptr::null_mut(),
            &mut sid_len,
            ptr::null_mut(),
            &mut domain_len,
            &mut kind,
        );
    }
    if sid_len == 0 || sid_len > 65536 || domain_len > 32768 {
        return Err(UNAVAILABLE);
    }
    let mut sid = vec![0usize; (sid_len as usize).div_ceil(std::mem::size_of::<usize>())];
    let mut resolved_domain = vec![0u16; domain_len as usize];
    if unsafe {
        LookupAccountNameW(
            ptr::null(),
            account.as_ptr(),
            sid.as_mut_ptr().cast(),
            &mut sid_len,
            resolved_domain.as_mut_ptr(),
            &mut domain_len,
            &mut kind,
        )
    } == 0
    {
        return Err(UNAVAILABLE);
    }
    let mut text = ptr::null_mut();
    if unsafe { ConvertSidToStringSidW(sid.as_mut_ptr().cast(), &mut text) } == 0 || text.is_null()
    {
        return Err(UNAVAILABLE);
    }
    let mut len = 0;
    unsafe {
        while *text.add(len) != 0 {
            len += 1;
        }
    }
    let result = String::from_utf16(unsafe { std::slice::from_raw_parts(text, len) })
        .map_err(|_| UNAVAILABLE);
    unsafe {
        LocalFree(text.cast());
    }
    result
}

fn resolve_profile_string(value: &str, windows_dir: &Path) -> Result<PathBuf, &'static str> {
    let normalized = value.to_ascii_lowercase();
    let path =
        if normalized.starts_with("%systemroot%\\") || normalized.starts_with("%systemroot%/") {
            windows_dir.join(&value[13..])
        } else if value.contains('%') {
            return Err(UNAVAILABLE);
        } else {
            PathBuf::from(value)
        };
    if !path.is_absolute() || path.to_string_lossy().contains('%') {
        return Err(UNAVAILABLE);
    }
    Ok(path)
}

fn expand_path(value: &str) -> Result<PathBuf, &'static str> {
    let mut buffer = vec![0u16; 32768];
    let length = unsafe { GetWindowsDirectoryW(buffer.as_mut_ptr(), buffer.len() as u32) } as usize;
    if length == 0 || length >= buffer.len() {
        return Err(UNAVAILABLE);
    }
    let windows_dir = String::from_utf16(&buffer[..length]).map_err(|_| UNAVAILABLE)?;
    let windows_dir = Path::new(&windows_dir);
    let path = resolve_profile_string(value, windows_dir)?;
    match fs::canonicalize(&path) {
        Ok(canonical) => Ok(canonical),
        // A standard user cannot open service or other accounts' profiles.
        Err(error) if error.kind() == std::io::ErrorKind::PermissionDenied => {
            denied_root(&path, windows_dir)
        }
        Err(_) => Err(UNAVAILABLE),
    }
}

/// Verifies a root that cannot be opened from what is readable above it.
fn denied_root(path: &Path, windows_dir: &Path) -> Result<PathBuf, &'static str> {
    // Everything under Windows is already refused as a system location, so the
    // registered spelling is enough there.
    if let Ok(rest) = path.strip_prefix(windows_dir) {
        if rest
            .components()
            .all(|part| matches!(part, std::path::Component::Normal(_)))
        {
            let mut walked = windows_dir.to_path_buf();
            for part in rest.components() {
                walked.push(part);
                // Nothing below an unreadable folder can be checked.
                let Ok(metadata) = fs::symlink_metadata(&walked) else {
                    break;
                };
                if super::safety::is_link_or_reparse(&metadata) {
                    return Err(UNAVAILABLE);
                }
            }
            let windows = fs::canonicalize(windows_dir).map_err(|_| UNAVAILABLE)?;
            return Ok(windows.join(rest));
        }
    }
    let parent = path.parent().ok_or(UNAVAILABLE)?;
    let name = path
        .file_name()
        .and_then(|name| name.to_str())
        .ok_or(UNAVAILABLE)?;
    let entry = fs::read_dir(parent)
        .map_err(|_| UNAVAILABLE)?
        .filter_map(Result::ok)
        .find(|entry| {
            entry
                .file_name()
                .to_str()
                .is_some_and(|found| found.eq_ignore_ascii_case(name))
        })
        .ok_or(UNAVAILABLE)?;
    // A linked root would protect the link and not the folder behind it.
    let metadata = entry.metadata().map_err(|_| UNAVAILABLE)?;
    if !metadata.is_dir() || super::safety::is_link_or_reparse(&metadata) {
        return Err(UNAVAILABLE);
    }
    let parent = fs::canonicalize(parent).map_err(|_| UNAVAILABLE)?;
    Ok(parent.join(entry.file_name()))
}

fn collect_profiles(resolve: impl Fn(&str) -> Result<PathBuf, &'static str>) -> Result<ProfileSet, &'static str> {
    let sid = current_sid()?;
    let key = RegKey::predef(HKEY_LOCAL_MACHINE)
        .open_subkey("SOFTWARE\\Microsoft\\Windows NT\\CurrentVersion\\ProfileList")
        .map_err(|_| UNAVAILABLE)?;
    let mut paths = Vec::new();
    for name in key.enum_keys() {
        let name = name.map_err(|_| UNAVAILABLE)?;
        if !name.starts_with("S-1-") {
            continue;
        }
        let subkey = key.open_subkey(&name).map_err(|_| UNAVAILABLE)?;
        let path: String = subkey
            .get_value("ProfileImagePath")
            .map_err(|_| UNAVAILABLE)?;
        paths.push((name, resolve(&path)?));
    }
    if !paths
        .iter()
        .any(|(profile_sid, _)| profile_sid.eq_ignore_ascii_case(&sid))
    {
        return Err(UNAVAILABLE);
    }
    Ok((sid, paths))
}

pub(crate) fn profiles() -> Result<ProfileSet, &'static str> {
    collect_profiles(expand_path)
}

#[cfg(feature = "experimental-disk-tree-delete")]
pub(crate) fn profiles_unresolved() -> Result<ProfileSet, &'static str> {
    let mut buffer = vec![0u16; 32768];
    let length = unsafe { GetWindowsDirectoryW(buffer.as_mut_ptr(), buffer.len() as u32) } as usize;
    if length == 0 || length >= buffer.len() { return Err(UNAVAILABLE); }
    let windows_dir = String::from_utf16(&buffer[..length]).map_err(|_| UNAVAILABLE)?;
    collect_profiles(|value| resolve_profile_string(value, Path::new(&windows_dir)))
}

fn contains(path: &Path, root: &Path) -> bool {
    let path = path.to_string_lossy().replace('/', "\\").to_lowercase();
    let root = root
        .to_string_lossy()
        .replace('/', "\\")
        .trim_end_matches('\\')
        .to_lowercase();
    path == root
        || path
            .strip_prefix(&root)
            .is_some_and(|suffix| suffix.starts_with('\\'))
}

fn classify(
    path: &Path,
    current_sid: &str,
    profiles: &[(String, PathBuf)],
) -> Result<(), &'static str> {
    if profiles.is_empty()
        || !profiles
            .iter()
            .any(|(sid, _)| sid.eq_ignore_ascii_case(current_sid))
    {
        return Err(UNAVAILABLE);
    }
    if profiles
        .iter()
        .any(|(sid, root)| !sid.eq_ignore_ascii_case(current_sid) && contains(path, root))
    {
        return Err(OTHER_PROFILE);
    }
    Ok(())
}

fn describe_profile<'a>(
    path: &Path,
    current_sid: &str,
    profiles: &'a [(String, PathBuf)],
) -> (&'static str, Option<&'a Path>) {
    if profiles.is_empty()
        || !profiles
            .iter()
            .any(|(sid, _)| sid.eq_ignore_ascii_case(current_sid))
    {
        return ("unavailable", None);
    }
    if let Some((_, root)) = profiles
        .iter()
        .find(|(sid, root)| !sid.eq_ignore_ascii_case(current_sid) && contains(path, root))
    {
        return ("other", Some(root.as_path()));
    }
    if let Some((_, root)) = profiles
        .iter()
        .find(|(sid, root)| sid.eq_ignore_ascii_case(current_sid) && contains(path, root))
    {
        return ("current", Some(root.as_path()));
    }
    ("outside", None)
}

pub(super) struct Snapshot(Result<ProfileSet, &'static str>);

impl Snapshot {
    pub(super) fn load() -> Self {
        Self(profiles())
    }

    #[cfg(test)]
    #[allow(dead_code)] // not reached in every feature combination or build path
    pub(super) fn fixture(current_root: PathBuf) -> Self {
        Self(Ok(("fixture-user".into(), vec![("fixture-user".into(), current_root)])))
    }

    pub(super) fn check(&self, path: &Path) -> Result<(), &'static str> {
        let (sid, paths) = self.0.as_ref().map_err(|error| *error)?;
        classify(path, sid, paths)
    }

    pub(super) fn describe(&self, path: &Path) -> (&'static str, Option<&Path>) {
        match &self.0 {
            Ok((sid, paths)) => describe_profile(path, sid, paths),
            Err(_) => ("unavailable", None),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn redirected_other_profile_on_another_drive_is_protected() {
        let profiles = vec![
            ("mine".into(), PathBuf::from(r"C:\Users\Me")),
            ("other".into(), PathBuf::from(r"D:\Redirected\Alice")),
        ];
        assert_eq!(
            classify(
                Path::new(r"d:\redirected\ALICE\shared\report.pdf"),
                "mine",
                &profiles
            ),
            Err(OTHER_PROFILE)
        );
        assert_eq!(
            classify(
                Path::new(r"D:\Redirected\Alice-archive\report.pdf"),
                "mine",
                &profiles
            ),
            Ok(())
        );
        assert_eq!(
            classify(
                Path::new(r"C:\Users\Me\Documents\report.pdf"),
                "mine",
                &profiles
            ),
            Ok(())
        );
    }
    #[test]
    fn profile_classification_uses_registered_roots_not_folder_names() {
        let paths = vec![
            ("mine".into(), PathBuf::from(r"C:\Custom\Me")),
            ("other".into(), PathBuf::from(r"D:\Redirected\Alice")),
        ];
        assert_eq!(
            describe_profile(Path::new(r"D:\Redirected\Alice\report.pdf"), "mine", &paths),
            ("other", Some(Path::new(r"D:\Redirected\Alice")))
        );
        assert_eq!(
            describe_profile(Path::new(r"C:\Custom\Me\a.pdf"), "mine", &paths).0,
            "current"
        );
        assert_eq!(
            describe_profile(Path::new(r"D:\Users\NotAProfile\a.pdf"), "mine", &paths).0,
            "outside"
        );
        assert_eq!(
            describe_profile(Path::new(r"C:\Custom\Me\a.pdf"), "missing", &paths).0,
            "unavailable"
        );
    }
    #[test]
    fn unavailable_or_unmatched_profile_inventory_fails_closed() {
        assert_eq!(
            classify(Path::new(r"D:\data\report.pdf"), "mine", &[]),
            Err(UNAVAILABLE)
        );
        assert_eq!(
            classify(
                Path::new(r"D:\data\report.pdf"),
                "missing",
                &[("other".into(), PathBuf::from(r"D:\Users\Other"))]
            ),
            Err(UNAVAILABLE)
        );
    }
    #[test]
    fn per_user_and_unrecognized_environment_variables_fail_closed() {
        let windows = Path::new(r"C:\Windows");
        assert_eq!(
            resolve_profile_string(r"%USERPROFILE%\Documents", windows),
            Err(UNAVAILABLE)
        );
        assert_eq!(
            resolve_profile_string(r"D:\Users\%USERNAME%", windows),
            Err(UNAVAILABLE)
        );
        assert_eq!(
            resolve_profile_string(r"%SystemRoot%\System32", windows).unwrap(),
            windows.join("System32")
        );
    }
    #[test]
    fn a_denied_root_still_protects_the_files_scanned_inside_it() {
        let users = tempfile::tempdir().unwrap();
        let other = users.path().join("Other");
        fs::create_dir(&other).unwrap();
        fs::write(other.join("report.pdf"), b"x").unwrap();
        // Not an ancestor of the root, so the parent listing is what resolves it.
        let windows = users.path().join("Windows");
        let root = denied_root(&users.path().join("other"), &windows).unwrap();
        assert_eq!(root, fs::canonicalize(&other).unwrap());
        let scanned = fs::canonicalize(other.join("report.pdf")).unwrap();
        let profiles = vec![("mine".into(), PathBuf::new()), ("other".into(), root)];
        assert_eq!(classify(&scanned, "mine", &profiles), Err(OTHER_PROFILE));
    }
    #[test]
    fn a_denied_root_that_is_missing_or_linked_fails_closed() {
        let users = tempfile::tempdir().unwrap();
        let windows = users.path().join("Windows");
        let target = users.path().join("Target");
        fs::create_dir(&target).unwrap();
        let link = users.path().join("Linked");
        let made = std::process::Command::new("cmd")
            .args(["/c", "mklink", "/J"])
            .arg(&link)
            .arg(&target)
            .output()
            .unwrap();
        assert!(made.status.success());
        assert_eq!(denied_root(&link, &windows), Err(UNAVAILABLE));
        assert_eq!(
            denied_root(&users.path().join("Gone"), &windows),
            Err(UNAVAILABLE)
        );
        // The same link reached through the Windows branch.
        assert_eq!(denied_root(&link, users.path()), Err(UNAVAILABLE));
        fs::remove_dir(&link).unwrap();
    }
    #[test]
    fn a_denied_root_inside_windows_keeps_its_registered_path() {
        let windows = PathBuf::from(std::env::var_os("SystemRoot").unwrap());
        let rest = r"system32\config\systemprofile";
        assert_eq!(
            denied_root(&windows.join(rest), &windows).unwrap(),
            fs::canonicalize(&windows).unwrap().join(rest)
        );
    }
    #[test]
    fn live_registry_includes_the_current_account() {
        let (sid, paths) = profiles().expect("profile inventory must be readable for removal");
        assert!(paths
            .iter()
            .any(|(entry, _)| entry.eq_ignore_ascii_case(&sid)));
    }
}
