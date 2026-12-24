// SPDX-License-Identifier: AGPL-3.0-or-later
//! The caller's say over which folders' contents a search may name.

/// The answer for one folder.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Verdict {
    /// The caller was confirmed able to list the folder.
    Allow,
    /// The caller cannot list it, or that could not be established. Doubt hides.
    Deny,
    /// No more folders can be checked (time budget spent): the search stops walking and
    /// hides every result whose folder has not been decided.
    Stop,
}

/// Decides, per folder, whether the person asking may list it. The host asks for the parent
/// folder of each candidate result, in rank order, only until a page is full, and asks about
/// each distinct folder at most once per search, so an implementation may do real work (a
/// file system access check) per call. `folder` is the folder's full path as the index
/// holds it, e.g. `C:\Users\Meera\Documents`, or `C:\` for a volume root.
pub trait FolderGate {
    fn check(&mut self, folder: &str) -> Verdict;

    /// Asked before the host repeats a scan to look deeper. `false` once the gate's budget
    /// is spent, so a slow gate cannot also buy extra scans. It must not start a clock.
    fn has_budget(&mut self) -> bool {
        true
    }
}

/// For callers whose rights need no per-folder check (elevated administrators).
pub struct AllowAll;

impl FolderGate for AllowAll {
    fn check(&mut self, _folder: &str) -> Verdict {
        Verdict::Allow
    }
}
