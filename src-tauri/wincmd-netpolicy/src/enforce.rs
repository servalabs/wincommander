// SPDX-License-Identifier: AGPL-3.0-or-later
//! One enforcement pass for the hosts file. The caller (the SYSTEM service) supplies the registry reads.

use crate::block::{plan, render};
use crate::file::{apply, Applied, FileError};
use crate::lists::{lists, parse_ids, Lists};
use crate::policy::{effective, Effective, Lookup};
use crate::protect::Protected;
use serde::Serialize;
use std::path::Path;

pub const BLOCKLISTS_POLICY: &str = "EnforcedBlocklists";
const SAMPLE_REFUSED: usize = 20;

pub trait PolicyReads {
    /// (Group Policy, Fleet) answers for one text name.
    fn read(&self, name: &str) -> (Lookup, Lookup);
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct HostsStatus {
    /// "applied", "unchanged", "removed", "none_configured", "policy_unreadable" or a `FileError` code.
    pub result: String,
    pub source: Option<String>,
    pub enforced_ids: Vec<String>,
    pub unknown_ids: Vec<String>,
    pub hosts_written: usize,
    /// Names the policy asked for but protection refused (count) and the first few of them.
    pub refused_protected: usize,
    pub refused_sample: Vec<String>,
    /// Lines in the data that a hosts file cannot hold (wildcards, paths), summed over the enforced lists.
    pub skipped_unusable: usize,
    pub backup_written: bool,
    pub error: Option<String>,
}

impl HostsStatus {
    /// Everything but the transient detail, to log only when it changes.
    pub fn signature(&self) -> String {
        format!("{}|{:?}|{:?}|{}", self.result, self.enforced_ids, self.unknown_ids, self.refused_protected)
    }
}

pub fn run_hosts(source: &dyn PolicyReads, protected: &Protected, hosts_file: &Path) -> HostsStatus {
    run_hosts_with(source, protected, hosts_file, lists())
}

pub fn run_hosts_with(source: &dyn PolicyReads, protected: &Protected, hosts_file: &Path, known: &Lists) -> HostsStatus {
    let (gp, fleet) = source.read(BLOCKLISTS_POLICY);
    let mut status = HostsStatus::default();
    let desired = match effective(BLOCKLISTS_POLICY, &gp, &fleet) {
        Effective::Unknown => {
            status.result = "policy_unreadable".into();
            return status;
        }
        Effective::NotConfigured => None,
        Effective::Text { text, source } => {
            let ids = parse_ids(&text, known);
            status.source = Some(source.to_string());
            status.unknown_ids = ids.unknown;
            (!ids.accepted.is_empty()).then_some(ids.accepted)
        }
    };
    let block = desired.as_ref().map(|ids| {
        let p = plan(ids, known, protected);
        status.enforced_ids = ids.clone();
        status.hosts_written = p.host_count();
        status.refused_protected = p.refused.len();
        status.refused_sample = p.refused.iter().take(SAMPLE_REFUSED).map(|(id, host)| format!("{id}:{host}")).collect();
        status.skipped_unusable = ids.iter().map(|id| known.skipped(id)).sum();
        render(&p)
    });
    match apply(hosts_file, block.as_deref()) {
        Ok(Applied::Unchanged) => status.result = if block.is_some() { "unchanged" } else { "none_configured" }.into(),
        Ok(Applied::Changed { backup_written }) => {
            status.backup_written = backup_written;
            status.result = if block.is_some() { "applied" } else { "removed" }.into();
        }
        // With nothing to enforce, a file we cannot parse holds nothing of ours: say nothing.
        Err(e) if block.is_none() && e != FileError::DamagedBlock => status.result = "none_configured".into(),
        Err(e) => {
            status.result = e.code().into();
            status.error = Some(format!("{e:?}"));
        }
    }
    status
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::lists::parse_data;
    use std::collections::BTreeMap;
    use std::fs;

    struct Fake(BTreeMap<&'static str, (Lookup, Lookup)>);
    impl PolicyReads for Fake {
        fn read(&self, name: &str) -> (Lookup, Lookup) {
            self.0.get(name).cloned().unwrap_or((Lookup::NotSet, Lookup::NotSet))
        }
    }
    fn policy(gp: Lookup, fleet: Lookup) -> Fake {
        Fake(BTreeMap::from([(BLOCKLISTS_POLICY, (gp, fleet))]))
    }
    fn data() -> Lists {
        parse_data("'social-media' = @'\n0.0.0.0 a.example.com\n0.0.0.0 login.live.com\n'@\n'remote-access' = @'\n0.0.0.0 anydesk.example.com\n'@\n")
    }
    fn hosts(tag: &str, text: &str) -> std::path::PathBuf {
        let d = std::env::temp_dir().join(format!("wcen-{tag}-{}", std::process::id()));
        fs::create_dir_all(&d).unwrap();
        let p = d.join("hosts");
        fs::write(&p, text).unwrap();
        p
    }
    fn t(s: &str) -> Lookup {
        Lookup::Text(s.into())
    }

    #[test]
    fn a_configured_policy_writes_the_block_once_and_then_reports_unchanged() {
        let path = hosts("apply", "127.0.0.1 localhost\r\n");
        let src = policy(t("Social-Media, bogus"), Lookup::NotSet);
        let first = run_hosts_with(&src, &Protected::new([]), &path, &data());
        assert_eq!((first.result.as_str(), first.hosts_written, first.refused_protected), ("applied", 1, 1));
        assert_eq!((first.unknown_ids, first.source.as_deref()), (vec!["bogus".to_string()], Some("groupPolicy")));
        let text = fs::read_to_string(&path).unwrap();
        assert!(text.contains("0.0.0.0 a.example.com") && !text.contains("login.live.com") && text.starts_with("127.0.0.1 localhost\r\n"));
        assert_eq!(run_hosts_with(&src, &Protected::new([]), &path, &data()).result, "unchanged");
    }

    #[test]
    fn removing_the_policy_removes_only_our_block() {
        let path = hosts("remove", "keep 1\r\n");
        run_hosts_with(&policy(t("remote-access"), Lookup::NotSet), &Protected::new([]), &path, &data());
        let gone = run_hosts_with(&policy(Lookup::NotSet, Lookup::NotSet), &Protected::new([]), &path, &data());
        assert_eq!(gone.result, "removed");
        assert_eq!(fs::read_to_string(&path).unwrap(), "keep 1\r\n");
        assert_eq!(run_hosts_with(&policy(Lookup::NotSet, Lookup::NotSet), &Protected::new([]), &path, &data()).result, "none_configured");
    }

    #[test]
    fn an_unreadable_policy_changes_nothing_not_even_removal() {
        let path = hosts("unreadable", "x y\r\n");
        run_hosts_with(&policy(t("remote-access"), Lookup::NotSet), &Protected::new([]), &path, &data());
        let before = fs::read_to_string(&path).unwrap();
        let s = run_hosts_with(&policy(Lookup::Unreadable, Lookup::NotSet), &Protected::new([]), &path, &data());
        assert_eq!(s.result, "policy_unreadable");
        assert_eq!(fs::read_to_string(&path).unwrap(), before);
    }

    #[test]
    fn only_unknown_ids_or_a_wrong_typed_value_count_as_nothing_enforced() {
        let path = hosts("junk", "x y\r\n");
        let s = run_hosts_with(&policy(t("nonsense"), Lookup::NotSet), &Protected::new([]), &path, &data());
        assert_eq!((s.result.as_str(), s.unknown_ids), ("none_configured", vec!["nonsense".to_string()]));
        let s = run_hosts_with(&policy(Lookup::WrongType, t("remote-access")), &Protected::new([]), &path, &data());
        assert_eq!(s.result, "none_configured");
        assert_eq!(fs::read_to_string(&path).unwrap(), "x y\r\n");
    }

    #[test]
    fn a_damaged_block_is_reported_even_when_nothing_is_configured() {
        let path = hosts("damaged", "# WINCOMMANDER_POLICY_BLOCKLIST_START\r\n0.0.0.0 x.example.com\r\n");
        let s = run_hosts_with(&policy(Lookup::NotSet, Lookup::NotSet), &Protected::new([]), &path, &data());
        assert_eq!(s.result, "hosts_policy_block_damaged");
    }

    #[test]
    fn a_read_only_hosts_file_is_reported_and_left_alone() {
        let path = hosts("ro", "x y\r\n");
        let mut perms = fs::metadata(&path).unwrap().permissions();
        perms.set_readonly(true);
        fs::set_permissions(&path, perms.clone()).unwrap();
        let s = run_hosts_with(&policy(t("remote-access"), Lookup::NotSet), &Protected::new([]), &path, &data());
        assert_eq!(s.result, "hosts_read_only");
        assert_eq!(fs::read_to_string(&path).unwrap(), "x y\r\n");
        #[allow(clippy::permissions_set_readonly_false)]
        perms.set_readonly(false);
        fs::set_permissions(&path, perms).unwrap();
    }

    #[test]
    fn the_real_lists_and_a_fleet_policy_give_the_same_result_as_group_policy() {
        let path = hosts("fleet", "");
        let s = run_hosts(&policy(Lookup::NotSet, t("remote-access,social-media")), &Protected::new(["corp.example.com".to_string()]), &path);
        assert_eq!((s.result.as_str(), s.source.as_deref()), ("applied", Some("fleet")));
        assert!(s.hosts_written > 60 && s.skipped_unusable == 0);
        let text = fs::read_to_string(&path).unwrap();
        assert!(text.contains("0.0.0.0 anydesk.com") && text.contains("0.0.0.0 www.facebook.com"));
    }
}
