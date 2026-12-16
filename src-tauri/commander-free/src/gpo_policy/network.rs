// SPDX-License-Identifier: AGPL-3.0-or-later
// src-tauri/commander-free/src/gpo_policy/network.rs
//
// Network Control policy as the app sees it: which hosts blocklists an administrator enforces. The
// SYSTEM service applies them (commander-svc network_enforcer); here they are read for the screens,
// the report and the backend refusal. The data and the parsing come from wincmd-netpolicy, the
// same crate the service uses.

use std::path::PathBuf;
use serde_json::{json, Value};
use wincmd_netpolicy::lists::{lists, parse_ids, IdParse};
use wincmd_netpolicy::ports::{select, PORT_BLOCKS_POLICY, PRESETS};
use wincmd_rollout::EffectivePolicy;

pub const ENFORCED_BLOCKLISTS: &str = "EnforcedBlocklists";

/// The ids an `EnforcedBlocklists` text names. Empty when the name is not set.
pub fn enforced_blocklists_setting(policy: &EffectivePolicy) -> IdParse {
    match policy.values.get(ENFORCED_BLOCKLISTS).map(|entry| &entry.value) {
        Some(Value::String(text)) => parse_ids(text, lists()),
        _ => IdParse::default(),
    }
}

/// Why add/remove of this blocklist is refused, when an administrator enforces it.
pub fn blocklist_change_refusal(policy: &EffectivePolicy, command: &str, params: &std::collections::HashMap<String, String>) -> Option<String> {
    if !["Add-BlocklistToHosts", "Remove-BlocklistFromHosts"].iter().any(|name| name.eq_ignore_ascii_case(command)) {
        return None;
    }
    let wanted = parse_ids(params.get("BlocklistName")?, lists()).accepted;
    let enforced = enforced_blocklists_setting(policy).accepted;
    let hit = wanted.iter().find(|id| enforced.contains(id))?;
    let by = match policy.values.get(ENFORCED_BLOCKLISTS).map(|e| e.source) {
        Some(wincmd_rollout::PolicySource::Fleet) => "your Fleet administrator",
        _ => "Group Policy",
    };
    Some(format!("The {hit} blocklist is enforced by {by} (EnforcedBlocklists) and can't be changed here. Ask your IT administrator."))
}

fn status_path() -> Option<PathBuf> {
    let base = std::env::var_os("ProgramData")?;
    Some(PathBuf::from(base).join("WinCommander").join("network-enforcer-status.json"))
}

/// What the service last wrote about its hosts pass, for the report. Informational only.
fn service_status() -> Value {
    let Some(path) = status_path() else { return Value::Null };
    match std::fs::read(&path) {
        Ok(bytes) if bytes.len() <= 64 * 1024 => serde_json::from_slice(&bytes).unwrap_or_else(|_| json!({ "error": "unreadable status file" })),
        Ok(_) => json!({ "error": "status file too large" }),
        Err(_) => json!({ "error": "no status file: the service has not run a pass since the policy was set, or is not installed" }),
    }
}

/// `enforcedNetwork.portBlocks` in `--policy-report`: the presets the service keeps as firewall rules.
pub fn port_blocks_report(policy: &EffectivePolicy) -> Value {
    let entry = policy.values.get(PORT_BLOCKS_POLICY);
    let text = entry.and_then(|e| e.value.as_str()).unwrap_or("");
    let selection = select(text, &[]);
    json!({
        "enforcedPresets": selection.accepted,
        "unknownIds": selection.unknown,
        "refusedNeverBlock": selection.refused,
        "source": entry.map(|e| match e.source { wincmd_rollout::PolicySource::Group => "groupPolicy", wincmd_rollout::PolicySource::Fleet => "fleet" }),
        "knownPresets": PRESETS.iter().map(|p| json!({ "id": p.id, "summary": p.summary })).collect::<Vec<_>>(),
        "appliedBy": "the WinCommander service (SYSTEM): Windows Firewall rules named WINCOMMANDER_POLICY_*, created within a minute and re-checked every 15 minutes",
        "neverApplied": "Lockdown mode, custom rules and any rule touching DNS, Kerberos, LDAP, SMB, RPC, NTP, DHCP, RDP, WinRM, ports 80/443 or the Fleet server's port",
        "serviceStatus": service_status().get("firewall").cloned().unwrap_or(Value::Null),
    })
}

/// `enforcedNetwork.hostsBlocklists` in `--policy-report`.
pub fn hosts_report(policy: &EffectivePolicy) -> Value {
    let parsed = enforced_blocklists_setting(policy);
    let source = policy.values.get(ENFORCED_BLOCKLISTS).map(|e| match e.source {
        wincmd_rollout::PolicySource::Group => "groupPolicy",
        wincmd_rollout::PolicySource::Fleet => "fleet",
    });
    json!({
        "enforcedIds": parsed.accepted,
        "unknownIds": parsed.unknown,
        "source": source,
        "knownIds": lists().ids().collect::<Vec<_>>(),
        "appliedBy": "the WinCommander service (SYSTEM), at start and every minute; no user needs to be signed in",
        "whereToLook": "the policy block in %SystemRoot%\\System32\\drivers\\etc\\hosts between # WINCOMMANDER_POLICY_BLOCKLIST_START and _END",
        "serviceStatus": service_status().get("hosts").cloned().unwrap_or(Value::Null),
        "limits": "A hosts file blocks exact names (no wildcards) for programs that use the Windows resolver. It does not stop a VPN, a proxy, a typed IP address or a program with its own DNS. DNS settings are never changed.",
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;
    use wincmd_rollout::{merge_policy, EffectivePolicy};

    fn policy(text: &str, fleet: bool) -> EffectivePolicy {
        let pair = vec![(ENFORCED_BLOCKLISTS.to_string(), json!(text))];
        if fleet { merge_policy(&[], &pair) } else { merge_policy(&pair, &[]) }
    }
    fn params(name: &str) -> HashMap<String, String> {
        HashMap::from([("BlocklistName".to_string(), name.to_string())])
    }

    #[test]
    fn the_enforced_ids_are_the_known_ones_from_the_text() {
        let p = enforced_blocklists_setting(&policy("Remote-Access, social-media, nope", false));
        assert_eq!((p.accepted, p.unknown), (vec!["remote-access".to_string(), "social-media".to_string()], vec!["nope".to_string()]));
        assert_eq!(enforced_blocklists_setting(&EffectivePolicy::default()), IdParse::default());
    }

    #[test]
    fn changing_an_enforced_list_is_refused_naming_who_enforces_it_and_other_lists_pass() {
        let group = policy("remote-access", false);
        let msg = blocklist_change_refusal(&group, "Remove-BlocklistFromHosts", &params("remote-access")).unwrap();
        assert!(msg.contains("Group Policy") && msg.contains("remote-access"), "{msg}");
        assert!(blocklist_change_refusal(&policy("remote-access", true), "add-blocklisttohosts", &params("remote-access")).unwrap().contains("Fleet"));
        assert_eq!(blocklist_change_refusal(&group, "Add-BlocklistToHosts", &params("ai-sites")), None);
        assert_eq!(blocklist_change_refusal(&group, "Get-BlocklistStatus", &params("remote-access")), None);
        assert_eq!(blocklist_change_refusal(&EffectivePolicy::default(), "Add-BlocklistToHosts", &params("remote-access")), None);
    }

    #[test]
    fn the_port_block_report_lists_accepted_presets_unknown_ids_and_the_never_applied_things() {
        let pair = vec![(PORT_BLOCKS_POLICY.to_string(), json!("Telnet,tftp,bogus"))];
        let r = port_blocks_report(&merge_policy(&pair, &[]));
        assert_eq!((&r["enforcedPresets"], &r["unknownIds"], &r["source"]), (&json!(["telnet", "tftp"]), &json!(["bogus"]), &json!("groupPolicy")));
        assert!(r["neverApplied"].as_str().unwrap().contains("Lockdown mode"));
        assert_eq!(port_blocks_report(&EffectivePolicy::default())["enforcedPresets"], json!([]));
    }

    #[test]
    fn the_report_names_the_ids_the_source_the_limits_and_never_says_dns_is_changed() {
        let r = hosts_report(&policy("social-media,zzz", true));
        assert_eq!((&r["enforcedIds"], &r["unknownIds"], &r["source"]), (&json!(["social-media"]), &json!(["zzz"]), &json!("fleet")));
        assert_eq!(r["knownIds"].as_array().unwrap().len(), 15);
        assert!(r["limits"].as_str().unwrap().contains("never changed"));
    }
}
