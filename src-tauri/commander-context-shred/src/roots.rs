//! Folders the Explorer erase verb must never remove.
//!
//! Locations come from the Windows known-folder registry, not from
//! environment variables a caller can set. Every user profile root under the
//! profiles folder is protected, and so is everything inside another
//! account's profile; only the caller's own profile contents and the shared
//! Public folder's contents remain erasable.
use std::path::{Path, PathBuf};

pub(crate) struct ProtectedRoots {
    /// The target may be neither one of these nor an ancestor of one.
    pub(crate) exact: Vec<PathBuf>,
    /// Nothing inside these may be targeted either.
    pub(crate) subtree: Vec<PathBuf>,
}

pub(crate) fn protected_roots() -> ProtectedRoots {
    let folders = KnownFolders::current();
    build(&folders, current_exe_parent(), profile_children(folders.user_profiles.as_deref()))
}

pub(crate) struct KnownFolders {
    pub(crate) system: Vec<PathBuf>,
    pub(crate) public: Option<PathBuf>,
    pub(crate) profile: Option<PathBuf>,
    pub(crate) user_profiles: Option<PathBuf>,
}

pub(crate) fn build(
    folders: &KnownFolders,
    executable_parent: Option<PathBuf>,
    profiles: Vec<PathBuf>,
) -> ProtectedRoots {
    let mut exact = folders.system.clone();
    let mut subtree = folders.system.clone();
    exact.extend(folders.public.clone());
    exact.extend(folders.profile.clone());
    exact.extend(folders.user_profiles.clone());
    if let Some(parent) = executable_parent {
        exact.push(parent.clone());
        subtree.push(parent);
    }
    let own = |path: &Path, other: &Option<PathBuf>| {
        other.as_deref().is_some_and(|other| super::normalized(path) == super::normalized(other))
    };
    for profile in profiles {
        exact.push(profile.clone());
        if !own(&profile, &folders.profile) && !own(&profile, &folders.public) {
            subtree.push(profile);
        }
    }
    ProtectedRoots { exact, subtree }
}

fn current_exe_parent() -> Option<PathBuf> {
    std::env::current_exe().ok()?.parent().map(Path::to_path_buf)
}

fn profile_children(root: Option<&Path>) -> Vec<PathBuf> {
    root.and_then(|root| std::fs::read_dir(root).ok())
        .into_iter()
        .flatten()
        .flatten()
        .map(|entry| entry.path())
        .collect()
}

impl KnownFolders {
    #[cfg(windows)]
    fn current() -> Self {
        use windows_sys::Win32::UI::Shell::{
            FOLDERID_Profile, FOLDERID_ProgramData, FOLDERID_ProgramFiles, FOLDERID_ProgramFilesX86,
            FOLDERID_Public, FOLDERID_UserProfiles, FOLDERID_Windows,
        };
        Self {
            system: [&FOLDERID_Windows, &FOLDERID_ProgramFiles, &FOLDERID_ProgramFilesX86, &FOLDERID_ProgramData]
                .into_iter()
                .filter_map(known_folder)
                .collect(),
            public: known_folder(&FOLDERID_Public),
            profile: known_folder(&FOLDERID_Profile),
            user_profiles: known_folder(&FOLDERID_UserProfiles),
        }
    }

    #[cfg(not(windows))]
    fn current() -> Self {
        let var = |name: &str| std::env::var_os(name).map(PathBuf::from);
        Self {
            system: Vec::new(),
            public: None,
            profile: var("HOME"),
            user_profiles: var("HOME").and_then(|home| home.parent().map(Path::to_path_buf)),
        }
    }
}

#[cfg(windows)]
fn known_folder(id: &windows_sys::core::GUID) -> Option<PathBuf> {
    use std::{ffi::OsString, os::windows::ffi::OsStringExt};
    use windows_sys::Win32::{System::Com::CoTaskMemFree, UI::Shell::SHGetKnownFolderPath};
    let mut value: *mut u16 = std::ptr::null_mut();
    // Windows allocates the buffer; it is freed below on every path.
    let result = unsafe { SHGetKnownFolderPath(id, 0, std::ptr::null_mut(), &mut value) };
    let path = (result >= 0 && !value.is_null()).then(|| {
        let length = (0..32_768).find(|&offset| unsafe { *value.add(offset) } == 0).unwrap_or(0);
        PathBuf::from(OsString::from_wide(unsafe { std::slice::from_raw_parts(value, length) }))
    });
    if !value.is_null() {
        unsafe { CoTaskMemFree(value.cast()) };
    }
    path.filter(|path| path.is_absolute())
}

/// The root of any volume, including one mounted on a folder, is refused.
pub(crate) fn is_volume_root(target: &Path) -> bool {
    if target.parent().is_none() {
        return true;
    }
    #[cfg(windows)]
    {
        use std::os::windows::ffi::OsStrExt;
        use windows_sys::Win32::Storage::FileSystem::GetVolumePathNameW;
        let wide: Vec<u16> = target.as_os_str().encode_wide().chain(Some(0)).collect();
        let mut buffer = vec![0u16; 32_768];
        // SAFETY: both buffers are valid; the length matches `buffer`.
        if unsafe { GetVolumePathNameW(wide.as_ptr(), buffer.as_mut_ptr(), buffer.len() as u32) } == 0 {
            // Unknown volume layout: fail closed.
            return true;
        }
        let length = buffer.iter().position(|&unit| unit == 0).unwrap_or(0);
        let volume = PathBuf::from(String::from_utf16_lossy(&buffer[..length]));
        super::normalized(&volume) == super::normalized(target)
    }
    #[cfg(not(windows))]
    {
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn folders() -> KnownFolders {
        KnownFolders {
            system: vec![PathBuf::from(r"C:\Windows"), PathBuf::from(r"C:\Program Files")],
            public: Some(PathBuf::from(r"C:\Users\Public")),
            profile: Some(PathBuf::from(r"C:\Users\Ada")),
            user_profiles: Some(PathBuf::from(r"C:\Users")),
        }
    }

    #[test]
    fn every_profile_root_is_exact_protected_and_other_profiles_are_subtrees() {
        let roots = build(
            &folders(),
            None,
            vec![
                PathBuf::from(r"C:\Users\Ada"),
                PathBuf::from(r"C:\Users\Bob"),
                PathBuf::from(r"C:\Users\Public"),
                PathBuf::from(r"C:\Users\Default"),
            ],
        );
        for root in [r"C:\Users", r"C:\Users\Ada", r"C:\Users\Bob", r"C:\Users\Public", r"C:\Users\Default"] {
            assert!(roots.exact.contains(&PathBuf::from(root)), "{root}");
        }
        assert!(roots.subtree.contains(&PathBuf::from(r"C:\Users\Bob")));
        assert!(roots.subtree.contains(&PathBuf::from(r"C:\Users\Default")));
        assert!(!roots.subtree.contains(&PathBuf::from(r"C:\Users\Ada")));
        assert!(!roots.subtree.contains(&PathBuf::from(r"C:\Users\Public")));
        assert!(roots.subtree.contains(&PathBuf::from(r"C:\Windows")));
    }

    #[test]
    fn drive_roots_are_volume_roots() {
        assert!(is_volume_root(Path::new(r"C:\")));
        assert!(is_volume_root(Path::new(r"\\?\C:\")));
    }

    #[cfg(windows)]
    #[test]
    fn an_ordinary_folder_is_not_a_volume_root() {
        let dir = std::env::temp_dir();
        assert!(!is_volume_root(&dir));
    }

    #[cfg(windows)]
    #[test]
    fn live_known_folders_do_not_come_from_the_environment() {
        let folders = KnownFolders::current();
        assert!(folders.user_profiles.is_some());
        assert!(folders.system.len() >= 3);
    }
}
