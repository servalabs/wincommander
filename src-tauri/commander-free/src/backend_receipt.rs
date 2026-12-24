// SPDX-License-Identifier: AGPL-3.0-or-later

use serde::Deserialize;
use serde_json::Value;
use std::sync::LazyLock;

/// Receipt status tiers shared with the dashboard (`src/lib/backendStatusContract.ts`).
/// The `succeeded` and `observed` tiers exist for the script scan; anything
/// outside the three tiers below keeps legacy success behaviour.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct StatusContract {
    failed: Vec<String>,
    not_applied: Vec<String>,
    pending: Vec<String>,
}

static CONTRACT: LazyLock<StatusContract> = LazyLock::new(|| {
    serde_json::from_str(include_str!("backend_status_contract.json"))
        .expect("backend_status_contract.json is a compile-time constant")
});

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum StatusTier {
    /// The command refused or failed, or Windows did not take the change.
    NotApplied,
    /// The change is written but takes effect after a restart or later step.
    Pending,
    /// Success, an observation, or an unclassified legacy status.
    Other,
}

pub(super) fn status_tier(status: Option<&str>) -> StatusTier {
    let Some(status) = status else {
        return StatusTier::Other;
    };
    let contains = |list: &[String]| list.iter().any(|known| known == status);
    if contains(&CONTRACT.failed) || contains(&CONTRACT.not_applied) {
        StatusTier::NotApplied
    } else if contains(&CONTRACT.pending) {
        StatusTier::Pending
    } else {
        StatusTier::Other
    }
}

pub(super) fn is_explicit_failure(result: &Value) -> bool {
    result.get("error").and_then(Value::as_bool) == Some(true)
        || ["ok", "success"]
            .iter()
            .any(|key| result.get(key).and_then(Value::as_bool) == Some(false))
        || status_tier(result.get("status").and_then(Value::as_str)) == StatusTier::NotApplied
        || result.as_str().is_some_and(has_legacy_failure)
        || result
            .get("stdout")
            .and_then(Value::as_str)
            .is_some_and(has_legacy_failure)
        || (result.get("success").and_then(Value::as_bool) == Some(true)
            && result
                .get("data")
                .and_then(Value::as_str)
                .is_some_and(has_legacy_failure))
}

fn has_legacy_failure(output: &str) -> bool {
    output
        .lines()
        .any(|line| line.trim_start().starts_with("fail:"))
}

pub(super) fn check_flow_command_receipt(result: Value) -> Result<(), String> {
    if is_explicit_failure(&result) {
        return Err("Backend command reported a failed or partial outcome".into());
    }
    if status_tier(result.get("status").and_then(Value::as_str)) == StatusTier::Pending {
        return Err("Backend command did not report a completed outcome".into());
    }
    // Unclassified legacy data retains its existing behavior; this is not OS read-back.
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn failure_flags_override_apparent_success() {
        for value in [
            json!({"status":"enabled", "error":true}),
            json!({"status":"applied", "ok":false}),
            json!({"status":"disabled", "success":false}),
            json!({"status":"partial"}),
        ] {
            assert!(is_explicit_failure(&value));
        }
    }

    #[test]
    fn status_contract_parses_with_disjoint_tiers() {
        let raw: Value =
            serde_json::from_str(include_str!("backend_status_contract.json")).unwrap();
        let mut seen = std::collections::HashMap::new();
        for tier in ["failed", "notApplied", "pending", "succeeded", "observed"] {
            for status in raw[tier].as_array().unwrap() {
                let status = status.as_str().unwrap();
                assert_eq!(
                    seen.insert(status.to_string(), tier),
                    None,
                    "{status} is in two tiers"
                );
            }
        }
        assert_eq!(status_tier(Some("blocked")), StatusTier::NotApplied);
        assert_eq!(status_tier(Some("reboot_required")), StatusTier::Pending);
        assert_eq!(status_tier(Some("applied")), StatusTier::Other);
        assert_eq!(status_tier(None), StatusTier::Other);
    }

    #[test]
    fn hardening_block_receipts_are_saved_as_applied() {
        // Block-WDigestCredentials and friends used to report status "blocked",
        // which every classifier reads as a refusal.
        for value in [
            json!({"status":"applied", "state":"blocked"}),
            json!({"status":"applied", "state":"blocked", "requiresRestart":true}),
            json!({"status":"allowed"}),
        ] {
            assert!(!is_explicit_failure(&value), "{value}");
            assert!(check_flow_command_receipt(value.clone()).is_ok(), "{value}");
        }
    }

    #[test]
    fn unsupported_or_unverified_changes_are_never_saved_as_applied() {
        for status in [
            "unsupported",
            "not_supported",
            "skipped",
            "no-gpu",
            "unverified",
            "rolled_back",
            "cancelled",
            "partially_applied",
        ] {
            let value = json!({"status":status, "message":"nothing changed"});
            assert!(is_explicit_failure(&value), "{value}");
        }
    }

    #[test]
    fn preserves_legacy_success_and_domain_data() {
        for value in [
            json!({"status":"enabled"}),
            json!({"success":true}),
            json!({"error":false}),
            json!({"error":"diagnostic text"}),
            json!([1, 2]),
            json!(null),
        ] {
            assert!(!is_explicit_failure(&value));
        }
    }

    #[test]
    fn flow_cannot_complete_from_an_explicit_failed_receipt() {
        for value in [
            json!({"error":true}),
            json!({"ok":false, "stdout":"fail: access denied"}),
            json!({"success":false}),
            json!({"status":"blocked"}),
            json!({"status":"partial"}),
        ] {
            assert!(
                check_flow_command_receipt(value.clone()).is_err(),
                "{value}"
            );
        }
    }

    #[test]
    fn flow_cannot_complete_from_pending_or_unsupported_receipts() {
        for status in [
            "pending",
            "reboot_required",
            "preference_set_reboot_needed",
            "unsupported",
            "not_supported",
            "partially_applied",
        ] {
            let value = json!({"status":status, "success":true});
            assert!(
                check_flow_command_receipt(value.clone()).is_err(),
                "{value}"
            );
        }
    }

    #[test]
    fn legacy_failure_output_cannot_become_applied_state_or_flow_completion() {
        for value in [
            json!("fail: access denied"),
            json!({"ok":true, "stdout":"ok: one item\n  fail: another item"}),
            json!({"success":true, "data":"fail: incomplete"}),
        ] {
            assert!(is_explicit_failure(&value), "{value}");
            assert!(
                check_flow_command_receipt(value.clone()).is_err(),
                "{value}"
            );
        }
    }

    #[test]
    fn flow_retains_legacy_success_and_unclassified_domain_data() {
        for value in [
            json!({"status":"enabled"}),
            json!({"success":true}),
            json!({"ok":true, "stdout":"ok: done"}),
            json!({"ok":true, "stdout":"diagnostic mentions fail: without reporting failure"}),
            json!({"status":"authorized_dismounted", "state":"unmounted"}),
            json!({"description":"fail: is diagnostic text"}),
            json!({"data":"fail: is inventory data"}),
            json!([1, 2]),
            json!(null),
        ] {
            assert!(check_flow_command_receipt(value.clone()).is_ok(), "{value}");
        }
    }

    #[test]
    fn flow_failure_does_not_copy_backend_output_into_execution_errors() {
        assert_eq!(
            check_flow_command_receipt(json!({"ok":false, "stdout":"private fixture output"})),
            Err("Backend command reported a failed or partial outcome".into())
        );
    }
}
