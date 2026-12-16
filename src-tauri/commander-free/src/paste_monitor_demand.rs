// SPDX-License-Identifier: AGPL-3.0-or-later
//! Who wants the clipboard watched. The user's own switch is one source, and
//! content rules the organisation published through Fleet are the other;
//! either is enough. When only the organisation wants it, the watcher matches
//! and reports but leaves the clipboard and the user's own rules alone.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;

use clipboard_guard_helper::policy::{ClipboardPolicyResponse, PolicyInstallError, PolicyStore};
use wincmd_clip_rules::Channel;

static LOCAL_WANTED: AtomicBool = AtomicBool::new(false);
static ORGANISATION_ONLY: AtomicBool = AtomicBool::new(false);
/// Set by the process that runs the Fleet loop, so a one-off CLI run never
/// starts a listener.
static FLEET_MAY_START: AtomicBool = AtomicBool::new(false);
static RECONCILE: Mutex<()> = Mutex::new(());

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Demand {
    Nobody,
    User,
    OrganisationOnly,
}

pub(super) fn decide(user: bool, published: bool, decoy: bool) -> Demand {
    if user {
        Demand::User
    } else if published && !decoy {
        Demand::OrganisationOnly
    } else {
        Demand::Nobody
    }
}

/// Publishing with the organisation's master switch off yields no rules here.
pub(super) fn publishes_clipboard_rules(managed: &ClipboardPolicyResponse) -> bool {
    managed.effective_rules().is_ok_and(|rules| {
        rules
            .iter()
            .any(|rule| rule.enabled && rule.options.channels.contains(&Channel::Clipboard))
    })
}

/// False while the watcher runs only for the organisation: the user's own
/// detectors, rules and clipboard actions then stay off.
pub(super) fn user_is_in_charge() -> bool {
    !ORGANISATION_ONLY.load(Ordering::SeqCst)
}

/// Install the user's own source, muted while only the organisation wants the
/// watcher. Disabled rules are never compiled, so the unmuted set is compiled
/// first: muting must not let a bad rule through to fail when the user's switch
/// comes back on.
pub(super) fn install_local(
    store: &mut PolicyStore,
    response: &ClipboardPolicyResponse,
) -> Result<(), PolicyInstallError> {
    if user_is_in_charge() {
        store.install_local(response)
    } else {
        install_muted(store, response)
    }
}

fn install_muted(
    store: &mut PolicyStore,
    response: &ClipboardPolicyResponse,
) -> Result<(), PolicyInstallError> {
    PolicyStore::new().install_local(response)?;
    let mut muted = response.clone();
    for rule in &mut muted.rules {
        rule.enabled = false;
    }
    store.install_local(&muted)
}

/// Returns the previous value.
pub(super) fn set_user_wants(wanted: bool) -> bool {
    LOCAL_WANTED.swap(wanted, Ordering::SeqCst)
}

pub(crate) fn allow_fleet_start() {
    FLEET_MAY_START.store(true, Ordering::SeqCst);
}

/// Bring the watcher in line with both sources. Callers must not hold the
/// policy or managed-rule locks.
pub(crate) fn reconcile() {
    let _one_at_a_time = RECONCILE
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let managed = super::MANAGED_FLEET_RULES.lock().unwrap().clone();
    let demand = decide(
        LOCAL_WANTED.load(Ordering::SeqCst),
        publishes_clipboard_rules(&managed),
        crate::settings::is_decoy_mode(),
    );
    let organisation_only = demand == Demand::OrganisationOnly;
    if ORGANISATION_ONLY.swap(organisation_only, Ordering::SeqCst) != organisation_only {
        if organisation_only {
            *super::PENDING_CLEAR.lock().unwrap() = None;
        }
        let enabled = *super::ENABLED_CATEGORIES.lock().unwrap();
        let _ = super::install_free_tier_policy(&enabled);
    }
    match demand {
        Demand::Nobody => super::halt_watcher(),
        Demand::OrganisationOnly if FLEET_MAY_START.load(Ordering::SeqCst) => {
            if let Some(app) = crate::sidecar::app_handle() {
                super::run_watcher(app);
            }
        }
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn published(rules: serde_json::Value, enabled: bool) -> ClipboardPolicyResponse {
        ClipboardPolicyResponse {
            policy_version: 3,
            rules: Vec::new(),
            content_rules: Some(
                serde_json::from_value(serde_json::json!({
                    "enabled": enabled, "schemaVersion": 1, "revision": 2,
                    "rules": rules, "tuning": {},
                }))
                .unwrap(),
            ),
            reporting_binding: Some("scope".into()),
        }
    }

    fn legacy(channel: &str, enabled: bool) -> ClipboardPolicyResponse {
        let rule = serde_json::from_value(serde_json::json!({
            "id": "a0000000000000000000000000000001", "revision": 1, "name": "Synthetic",
            "enabled": enabled, "priority": 100,
            "matcher": {"kind": "phrase", "params": {"value": "secret", "case_sensitive": false}},
            "severity": "warn", "actions": ["notify_user"], "cooldownSeconds": 30,
            "snoozable": true, "locked": false, "channels": [channel],
        }))
        .unwrap();
        ClipboardPolicyResponse {
            policy_version: 1,
            rules: vec![rule],
            content_rules: None,
            reporting_binding: Some("scope".into()),
        }
    }

    #[test]
    fn a_published_clipboard_rule_asks_for_the_watcher_with_the_local_switch_off() {
        for managed in [
            published(serde_json::json!([]), true),
            legacy("clipboard", true),
        ] {
            assert!(publishes_clipboard_rules(&managed));
        }
        assert_eq!(decide(false, true, false), Demand::OrganisationOnly);
    }

    #[test]
    fn nothing_published_or_switched_off_does_not_start_watching() {
        let empty = ClipboardPolicyResponse {
            policy_version: 0,
            rules: Vec::new(),
            content_rules: None,
            reporting_binding: None,
        };
        // What the service returns for an enrolled PC that was never sent a rule.
        let enrolled = ClipboardPolicyResponse {
            policy_version: 7,
            rules: Vec::new(),
            content_rules: None,
            reporting_binding: Some("scope".into()),
        };
        for managed in [
            empty,
            enrolled,
            published(serde_json::json!([]), false),
            legacy("clipboard", false),
            legacy("removable", true),
        ] {
            assert!(!publishes_clipboard_rules(&managed));
        }
        assert_eq!(decide(false, false, false), Demand::Nobody);
    }

    #[test]
    fn muting_the_users_rules_stops_them_matching_without_hiding_a_bad_one() {
        let mut own = legacy("clipboard", true);
        own.reporting_binding = None;
        let found = |store: &PolicyStore| {
            let compiled = &store.local().compiled;
            compiled.scan("secret", Channel::Clipboard).findings.len()
        };
        let mut store = PolicyStore::new();
        store.install_local(&own).unwrap();
        assert_eq!(found(&store), 1);
        install_muted(&mut store, &own).unwrap();
        assert_eq!(found(&store), 0);

        own.rules[0].options.channels.clear();
        assert!(install_muted(&mut store, &own).is_err());
    }

    #[test]
    fn the_user_switch_keeps_full_behaviour_and_a_decoy_session_hides_the_organisation() {
        assert_eq!(decide(true, true, false), Demand::User);
        assert_eq!(decide(true, false, false), Demand::User);
        assert_eq!(decide(false, true, true), Demand::Nobody);
    }
}
