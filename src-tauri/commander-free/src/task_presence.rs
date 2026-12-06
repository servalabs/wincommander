// Cheap Task Scheduler registry check so launch can skip a PowerShell spawn
// that would only unregister tasks which are not there.

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Presence {
    Present,
    Absent,
    Unknown,
}

/// Spawn unless every task is certainly absent. An empty list fails safe.
pub fn should_spawn_removal(results: &[Presence]) -> bool {
    results.is_empty() || results.iter().any(|r| *r != Presence::Absent)
}

#[cfg(windows)]
const TREE: &str = r"SOFTWARE\Microsoft\Windows NT\CurrentVersion\Schedule\TaskCache\Tree";

/// Looks each task path (relative to the root folder) up in the TaskCache tree.
/// Only an openable `Tree` key plus a NotFound subkey counts as absent; access
/// denied (non-elevated) and everything else is Unknown.
#[cfg(windows)]
fn lookup(paths: &[&str]) -> Vec<Presence> {
    use winreg::{enums::HKEY_LOCAL_MACHINE, enums::KEY_READ, RegKey};
    let tree = match RegKey::predef(HKEY_LOCAL_MACHINE).open_subkey_with_flags(TREE, KEY_READ) {
        Ok(tree) => tree,
        Err(_) => return vec![Presence::Unknown; paths.len()],
    };
    paths
        .iter()
        .map(|p| match tree.open_subkey_with_flags(p, KEY_READ) {
            Ok(_) => Presence::Present,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Presence::Absent,
            Err(_) => Presence::Unknown,
        })
        .collect()
}

/// True when the removal script may have something to remove.
#[cfg(windows)]
pub fn tasks_may_exist(paths: &[&str]) -> bool {
    should_spawn_removal(&lookup(paths))
}

#[cfg(not(windows))]
#[allow(dead_code)]
pub fn tasks_may_exist(_paths: &[&str]) -> bool {
    true
}

#[cfg(test)]
mod tests {
    use super::{should_spawn_removal, Presence::*};

    #[test]
    fn skips_spawn_only_when_every_task_is_certainly_absent() {
        assert!(!should_spawn_removal(&[Absent, Absent, Absent]));
    }

    #[test]
    fn spawns_when_any_task_is_present() {
        assert!(should_spawn_removal(&[Absent, Present, Absent]));
    }

    #[test]
    fn spawns_when_any_lookup_is_unknown() {
        assert!(should_spawn_removal(&[Absent, Unknown, Absent]));
    }

    #[test]
    fn spawns_for_an_empty_list() {
        assert!(should_spawn_removal(&[]));
    }
}
