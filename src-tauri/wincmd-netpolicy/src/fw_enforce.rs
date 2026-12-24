// SPDX-License-Identifier: AGPL-3.0-or-later
//! One enforcement pass for the policy firewall rules. The caller supplies the registry reads and a
//! runner for the fixed `netsh` calls built in `ports`.

use crate::enforce::PolicyReads;
use crate::policy::{effective, Effective};
use crate::ports::{commands, select, PORT_BLOCKS_POLICY};
use serde::Serialize;

pub trait Netsh {
    /// Runs `netsh <args>`; true when it exited 0.
    fn run(&self, args: &[String]) -> bool;
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FirewallStatus {
    /// "applied", "unchanged", "removed", "none_configured", "policy_unreadable" or "partial".
    pub result: String,
    pub source: Option<String>,
    pub enforced_ids: Vec<String>,
    pub unknown_ids: Vec<String>,
    /// (preset, why) for presets refused because a rule would touch a never-block port.
    pub refused_never_block: Vec<(String, String)>,
    pub failed_adds: usize,
    /// What was applied, so the caller can skip an identical pass.
    #[serde(skip)]
    pub applied_signature: Option<String>,
}

impl FirewallStatus {
    pub fn signature(&self) -> String {
        format!("{}|{:?}|{:?}|{:?}", self.result, self.enforced_ids, self.unknown_ids, self.refused_never_block)
    }
}

/// `previous` is the signature of the last applied selection (`None` at service start, which always
/// runs once so rules left by an older policy are cleaned up). `force` re-applies even when unchanged.
pub fn run_firewall(source: &dyn PolicyReads, extra_ports: &[u16], netsh: &dyn Netsh, previous: Option<&str>, force: bool) -> FirewallStatus {
    let (gp, fleet) = source.read(PORT_BLOCKS_POLICY);
    let mut status = FirewallStatus::default();
    let text = match effective(PORT_BLOCKS_POLICY, &gp, &fleet) {
        Effective::Unknown => {
            status.result = "policy_unreadable".into();
            return status;
        }
        Effective::NotConfigured => String::new(),
        Effective::Text { text, source } => {
            status.source = Some(source.to_string());
            text
        }
    };
    let selection = select(&text, extra_ports);
    let wanted = selection.accepted.join(",");
    status.enforced_ids = selection.accepted;
    status.unknown_ids = selection.unknown;
    status.refused_never_block = selection.refused;
    let configured = !status.enforced_ids.is_empty();
    let unchanged = previous == Some(wanted.as_str());
    if unchanged && (!configured || !force) {
        status.result = if configured { "unchanged" } else { "none_configured" }.into();
        status.applied_signature = Some(wanted);
        return status;
    }
    for command in commands(&status.enforced_ids) {
        if !netsh.run(&command.args) && command.must_succeed {
            status.failed_adds += 1;
        }
    }
    status.result = match (status.failed_adds, configured, previous.is_some_and(|p| !p.is_empty())) {
        (0, true, _) => "applied",
        (0, false, true) => "removed",
        (0, false, false) => "none_configured",
        _ => "partial",
    }
    .into();
    // A partial pass is retried at the next interval; do not record it as applied.
    status.applied_signature = (status.failed_adds == 0).then_some(wanted);
    status
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::policy::Lookup;
    use std::cell::RefCell;

    struct Src(Lookup, Lookup);
    impl PolicyReads for Src {
        fn read(&self, _: &str) -> (Lookup, Lookup) {
            (self.0.clone(), self.1.clone())
        }
    }
    #[derive(Default)]
    struct Fake {
        log: RefCell<Vec<String>>,
        fail_add: bool,
    }
    impl Netsh for Fake {
        fn run(&self, args: &[String]) -> bool {
            self.log.borrow_mut().push(args.join(" "));
            !(self.fail_add && args[2] == "add")
        }
    }
    fn t(s: &str) -> Lookup {
        Lookup::Text(s.into())
    }
    fn adds(f: &Fake) -> Vec<String> {
        f.log.borrow().iter().filter(|l| l.contains(" add rule ")).cloned().collect()
    }

    #[test]
    fn a_configured_policy_adds_its_rules_then_skips_until_forced() {
        let fake = Fake::default();
        let s = run_firewall(&Src(t("telnet,permit-all"), Lookup::NotSet), &[], &fake, None, false);
        assert_eq!((s.result.as_str(), s.enforced_ids.clone(), s.unknown_ids.clone()), ("applied", vec!["telnet".to_string()], vec!["permit-all".to_string()]));
        assert_eq!(adds(&fake).len(), 2);
        let n = fake.log.borrow().len();
        let again = run_firewall(&Src(t("telnet"), Lookup::NotSet), &[], &fake, s.applied_signature.as_deref(), false);
        assert_eq!((again.result.as_str(), fake.log.borrow().len()), ("unchanged", n));
        let forced = run_firewall(&Src(t("telnet"), Lookup::NotSet), &[], &fake, s.applied_signature.as_deref(), true);
        assert_eq!(forced.result, "applied");
        assert!(fake.log.borrow().len() > n);
    }

    #[test]
    fn removing_the_policy_deletes_the_rules_and_adds_nothing() {
        let fake = Fake::default();
        let s = run_firewall(&Src(Lookup::NotSet, Lookup::NotSet), &[], &fake, Some("telnet"), false);
        assert_eq!(s.result, "removed");
        assert!(adds(&fake).is_empty() && !fake.log.borrow().is_empty());
        let idle = run_firewall(&Src(Lookup::NotSet, Lookup::NotSet), &[], &fake, s.applied_signature.as_deref(), true);
        assert_eq!(idle.result, "none_configured");
    }

    #[test]
    fn the_first_pass_after_start_cleans_up_even_with_nothing_configured() {
        let fake = Fake::default();
        let s = run_firewall(&Src(Lookup::NotSet, Lookup::NotSet), &[], &fake, None, false);
        assert_eq!(s.result, "none_configured");
        assert!(!fake.log.borrow().is_empty() && adds(&fake).is_empty());
    }

    #[test]
    fn an_unreadable_policy_runs_nothing() {
        let fake = Fake::default();
        let s = run_firewall(&Src(Lookup::Unreadable, Lookup::NotSet), &[], &fake, Some("telnet"), true);
        assert_eq!(s.result, "policy_unreadable");
        assert!(fake.log.borrow().is_empty());
    }

    #[test]
    fn a_failed_add_is_partial_and_is_retried_not_recorded() {
        let fake = Fake { fail_add: true, ..Fake::default() };
        let s = run_firewall(&Src(t("telnet"), Lookup::NotSet), &[], &fake, None, false);
        assert_eq!((s.result.as_str(), s.failed_adds, s.applied_signature), ("partial", 2, None));
    }

    #[test]
    fn a_preset_that_would_touch_the_fleet_port_is_refused_and_reported_with_nothing_added() {
        let fake = Fake::default();
        let s = run_firewall(&Src(t("remote-access-ports"), Lookup::NotSet), &[5938], &fake, None, false);
        assert!(s.enforced_ids.is_empty() && s.refused_never_block.len() == 1 && adds(&fake).is_empty());
    }

    #[test]
    fn fleet_values_apply_when_group_policy_is_silent() {
        let fake = Fake::default();
        let s = run_firewall(&Src(Lookup::NotSet, t("tftp")), &[], &fake, None, false);
        assert_eq!((s.source.as_deref(), s.result.as_str()), (Some("fleet"), "applied"));
    }
}
