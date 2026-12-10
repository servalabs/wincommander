// SPDX-License-Identifier: AGPL-3.0-or-later
// In-memory disk for the rollout folder tests: no real files, owners or ACLs.

use super::ports::FileRead;
use super::protected_fs::ProtectedFs;
use crate::paths::machine_security::FolderTrust;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Node {
    /// A folder; `trusted` = owned by an administrator with no rights for anyone else.
    Dir { trusted: bool },
    /// A junction or symlink; `target` is a path in the same fake.
    Link { target: PathBuf },
    File { bytes: Vec<u8>, trusted: bool, links: u32 },
}

/// An in-memory disk plus a log of what was done to it.
#[derive(Default)]
pub struct FakeFs {
    pub nodes: BTreeMap<PathBuf, Node>,
    pub elevated: bool,
    pub log: Vec<String>,
    pub refuse_repair: bool,
    /// Every folder check, repair and file adoption with the `private` flag it was asked for.
    pub private_requests: Vec<(String, bool)>,
}

impl FakeFs {
    pub fn elevated() -> Self {
        Self { elevated: true, ..Self::default() }
    }
    pub fn standard_user() -> Self {
        Self::default()
    }
    pub fn put(&mut self, path: &str, node: Node) {
        self.nodes.insert(PathBuf::from(path), node);
    }
    pub fn file(&self, path: &str) -> Option<(&Vec<u8>, bool, u32)> {
        match self.nodes.get(Path::new(path)) {
            Some(Node::File { bytes, trusted, links }) => Some((bytes, *trusted, *links)),
            _ => None,
        }
    }
    pub fn did(&self, what: &str) -> bool {
        self.log.iter().any(|l| l.starts_with(what))
    }
    fn children_of(&self, dir: &Path) -> Vec<PathBuf> {
        self.nodes.keys().filter(|p| p.parent() == Some(dir)).cloned().collect()
    }
}

impl ProtectedFs for FakeFs {
    fn dir_trust(&mut self, path: &Path, private: bool) -> Result<FolderTrust, String> {
        self.private_requests.push((format!("dir_trust {}", path.display()), private));
        Ok(match self.nodes.get(path) {
            None => FolderTrust::Missing,
            Some(Node::Dir { trusted: true }) => FolderTrust::AdminOnly,
            Some(_) => FolderTrust::Untrusted,
        })
    }
    fn may_repair(&self) -> bool {
        self.elevated
    }
    fn create_dir(&mut self, path: &Path) -> Result<(), String> {
        self.log.push(format!("create_dir {}", path.display()));
        // A new folder inherits its parent's rights: Users may read, so it is not private yet.
        self.nodes.insert(path.to_path_buf(), Node::Dir { trusted: false });
        Ok(())
    }
    fn repair_dir(&mut self, path: &Path, private: bool) -> Result<(), String> {
        self.private_requests.push((format!("repair_dir {}", path.display()), private));
        self.log.push(format!("repair_dir {}", path.display()));
        if self.refuse_repair {
            return Err("denied".into());
        }
        // Links are removed (not followed); children that were not already trusted are deleted.
        for child in self.children_of(path) {
            let keep = matches!(self.nodes.get(&child), Some(Node::Dir { trusted: true }) | Some(Node::File { trusted: true, links: 1, .. }));
            if !keep {
                self.nodes.remove(&child);
            }
        }
        self.nodes.insert(path.to_path_buf(), Node::Dir { trusted: true });
        Ok(())
    }
    fn read_protected(&mut self, path: &Path, _private: bool, max: usize) -> FileRead {
        match self.nodes.get(path) {
            None => FileRead::Missing,
            Some(Node::File { bytes, trusted: true, links: 1 }) if bytes.len() <= max => FileRead::Data(bytes.clone()),
            Some(_) => FileRead::Untrusted,
        }
    }
    fn create_new(&mut self, path: &Path, bytes: &[u8]) -> Result<(), String> {
        if self.nodes.contains_key(path) {
            return Err("exists".into());
        }
        self.log.push(format!("create_new {}", path.display()));
        // Owned by whoever runs the process; trusted only once `adopt_file` ran.
        self.nodes.insert(path.to_path_buf(), Node::File { bytes: bytes.to_vec(), trusted: false, links: 1 });
        Ok(())
    }
    fn adopt_file(&mut self, path: &Path, private: bool) -> Result<(), String> {
        self.private_requests.push((format!("adopt_file {}", path.display()), private));
        self.log.push(format!("adopt {}", path.display()));
        match self.nodes.get_mut(path) {
            Some(Node::File { trusted, .. }) => {
                *trusted = true;
                Ok(())
            }
            _ => Err("not a plain file".into()),
        }
    }
    fn is_plain_file_or_missing(&mut self, path: &Path) -> bool {
        matches!(self.nodes.get(path), None | Some(Node::File { .. }))
    }
    fn rename(&mut self, from: &Path, to: &Path) -> Result<(), String> {
        self.log.push(format!("rename {} -> {}", from.display(), to.display()));
        // A rename replaces the NAME at `to`; whatever a link there pointed at is untouched.
        let node = self.nodes.remove(from).ok_or("missing")?;
        self.nodes.insert(to.to_path_buf(), node);
        Ok(())
    }
    fn remove(&mut self, path: &Path) -> Result<(), String> {
        self.log.push(format!("remove {}", path.display()));
        self.nodes.remove(path);
        Ok(())
    }
}
