// SPDX-License-Identifier: AGPL-3.0-or-later
//! How likely a folder holds what a person is looking for, decided once at build time
//! so ranking a result never has to walk its path.

pub const HIDDEN_FILE_PENALTY: i8 = 10;
const USER_FOLDER: i8 = 20;
const START_MENU: i8 = 15;
const HIDDEN_FOLDER: i8 = -15;
const APP_DATA: i8 = -25;
const MACHINE_SOFTWARE: i8 = -25;
const OPERATING_SYSTEM: i8 = -40;
/// Below the operating system: nobody looks for a dependency's file by name.
const GENERATED: i8 = -60;

const TOP_LEVEL: &[(&str, i8)] = &[
    ("windows", OPERATING_SYSTEM),
    ("$recycle.bin", OPERATING_SYSTEM),
    ("system volume information", OPERATING_SYSTEM),
    ("recovery", OPERATING_SYSTEM),
    ("$windows.~bt", OPERATING_SYSTEM),
    ("$windows.~ws", OPERATING_SYSTEM),
    ("$winreagent", OPERATING_SYSTEM),
    ("msocache", OPERATING_SYSTEM),
    ("perflogs", OPERATING_SYSTEM),
    ("programdata", MACHINE_SOFTWARE),
    ("program files", MACHINE_SOFTWARE),
    ("program files (x86)", MACHINE_SOFTWARE),
];

/// Folders written by tools, not people.
const GENERATED_FOLDERS: &[&str] = &[
    "node_modules",
    ".git",
    ".svn",
    ".hg",
    "__pycache__",
    ".cache",
    "cache",
    "caches",
    "temp",
    "tmp",
    "winsxs",
    ".venv",
    "site-packages",
    ".gradle",
    ".nuget",
    ".cargo",
    ".rustup",
];

const USER_FOLDERS: &[&str] = &[
    "desktop",
    "documents",
    "downloads",
    "pictures",
    "videos",
    "music",
];

/// What a folder passes down to its children.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct FolderRank {
    pub prior: i8,
    depth: u8,
    is_users_root: bool,
    is_profile: bool,
}

impl FolderRank {
    pub fn volume_root() -> Self {
        Self::default()
    }

    /// `lower_name` is the folder's own lower-cased name.
    pub fn child(self, lower_name: &str, is_hidden_or_system: bool) -> Self {
        let depth = self.depth.saturating_add(1);
        let mut prior = self.prior;
        if depth == 1 {
            if let Some((_, value)) = TOP_LEVEL.iter().find(|(name, _)| *name == lower_name) {
                prior = *value;
            }
        }
        if GENERATED_FOLDERS.contains(&lower_name) {
            prior = prior.min(GENERATED);
        } else if lower_name == "start menu" {
            prior = START_MENU;
        } else if self.is_profile && lower_name == "appdata" {
            prior = APP_DATA;
        } else if self.is_profile
            && (USER_FOLDERS.contains(&lower_name) || lower_name.starts_with("onedrive"))
        {
            prior = USER_FOLDER;
        } else if is_hidden_or_system {
            prior = prior.min(HIDDEN_FOLDER);
        }
        Self {
            prior,
            depth,
            is_users_root: depth == 1 && lower_name == "users",
            is_profile: self.is_users_root,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rank(path: &[&str]) -> i8 {
        path.iter()
            .fold(FolderRank::volume_root(), |rank, name| {
                rank.child(name, false)
            })
            .prior
    }

    #[test]
    fn personal_folders_outrank_system_and_tool_folders() {
        let documents = rank(&["users", "meera", "documents", "tax"]);
        let plain = rank(&["projects", "site"]);
        let app_data = rank(&["users", "meera", "appdata", "local", "app"]);
        let modules = rank(&["projects", "site", "node_modules", "left-pad"]);
        let windows = rank(&["windows", "system32"]);
        assert!(documents > plain && plain > app_data && app_data > windows && windows > modules);
    }

    #[test]
    fn a_folder_called_documents_outside_a_profile_gets_no_boost() {
        assert_eq!(rank(&["archive", "documents"]), 0);
    }

    #[test]
    fn tool_folder_inside_documents_is_still_demoted() {
        assert!(rank(&["users", "meera", "documents", "app", "node_modules"]) < 0);
    }

    #[test]
    fn start_menu_shortcuts_are_promoted_even_under_programdata() {
        assert!(
            rank(&[
                "programdata",
                "microsoft",
                "windows",
                "start menu",
                "programs"
            ]) > 0
        );
    }

    #[test]
    fn hidden_folder_is_demoted() {
        assert!(FolderRank::volume_root().child("secret", true).prior < 0);
    }
}
