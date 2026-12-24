// SPDX-License-Identifier: AGPL-3.0-or-later
//! The firewall port blocks an administrator may enforce. A policy names presets from this fixed
//! catalogue and nothing else, so no policy text ever becomes a firewall rule. Each preset is checked
//! against a never-block list (domain, management and update traffic) before it is applied.

use std::collections::BTreeSet;

pub const PORT_BLOCKS_POLICY: &str = "EnforcedPortBlocks";
pub const RULE_PREFIX: &str = "WINCOMMANDER_POLICY_";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Direction {
    Inbound,
    Outbound,
}

/// One firewall rule. Inbound matches the local port, outbound the remote port.
#[derive(Debug, Clone, Copy)]
pub struct Rule {
    pub direction: Direction,
    pub protocol: &'static str,
    pub ports: &'static str,
}

#[derive(Debug)]
pub struct Preset {
    pub id: &'static str,
    pub summary: &'static str,
    pub rules: &'static [Rule],
}

const fn rule(direction: Direction, protocol: &'static str, ports: &'static str) -> Rule {
    Rule { direction, protocol, ports }
}
use Direction::{Inbound, Outbound};

pub const PRESETS: &[Preset] = &[
    Preset { id: "telnet", summary: "Telnet (TCP 23), both directions", rules: &[rule(Inbound, "TCP", "23"), rule(Outbound, "TCP", "23")] },
    Preset { id: "ftp-plain", summary: "Plain FTP control (TCP 21), both directions", rules: &[rule(Inbound, "TCP", "21"), rule(Outbound, "TCP", "21")] },
    Preset { id: "tftp", summary: "TFTP (UDP 69), both directions", rules: &[rule(Inbound, "UDP", "69"), rule(Outbound, "UDP", "69")] },
    Preset {
        id: "remote-access-ports",
        summary: "Default ports of VNC, TeamViewer, AnyDesk and RustDesk; other routes and relays are not blocked",
        rules: &[
            rule(Inbound, "TCP", "5900,5938,7070"),
            rule(Inbound, "UDP", "5938"),
            rule(Outbound, "TCP", "5938,7070,21115-21119"),
            rule(Outbound, "UDP", "5938"),
        ],
    },
    Preset {
        id: "legacy-name-discovery",
        summary: "LLMNR, mDNS and SSDP (UDP 5355, 5353, 1900), both directions",
        rules: &[rule(Inbound, "UDP", "5355,5353,1900"), rule(Outbound, "UDP", "5355,5353,1900")],
    },
];

/// Ports no policy rule may touch, in either direction and either protocol: DNS, Kerberos, NTP, RPC
/// and its dynamic range, NetBIOS/SMB, LDAP and Global Catalog, AD web services, RDP, WinRM, DHCP, web.
const NEVER_BLOCK: &[(u16, u16)] = &[
    (53, 53), (67, 68), (80, 80), (88, 88), (123, 123), (135, 139), (389, 389), (443, 443), (445, 445), (464, 464),
    (593, 593), (636, 636), (3268, 3269), (3389, 3389), (5985, 5986), (9389, 9389), (49152, 65535),
];

pub fn parse_ports(spec: &str) -> Option<Vec<(u16, u16)>> {
    spec.split(',')
        .map(|part| {
            let (a, b) = part.split_once('-').unwrap_or((part, part));
            let (a, b) = (a.trim().parse::<u16>().ok()?, b.trim().parse::<u16>().ok()?);
            (a >= 1 && a <= b).then_some((a, b))
        })
        .collect()
}

/// The first never-block (or `extra`) port this rule would match; an unreadable port list also refuses.
pub fn conflict(rule: &Rule, extra: &[u16]) -> Option<String> {
    let Some(ranges) = parse_ports(rule.ports) else { return Some(format!("unreadable port list '{}'", rule.ports)) };
    let overlaps = |lo: u16, hi: u16| ranges.iter().any(|&(a, b)| a <= hi && lo <= b);
    NEVER_BLOCK
        .iter()
        .find(|&&(lo, hi)| overlaps(lo, hi))
        .map(|&(lo, hi)| if lo == hi { lo.to_string() } else { format!("{lo}-{hi}") })
        .or_else(|| extra.iter().find(|&&p| overlaps(p, p)).map(|p| format!("{p} (Fleet server)")))
}

pub fn preset(id: &str) -> Option<&'static Preset> {
    PRESETS.iter().find(|p| p.id == id)
}

#[derive(Debug, Default, PartialEq, Eq)]
pub struct Selection {
    pub accepted: Vec<String>,
    pub unknown: Vec<String>,
    /// (preset id, why) for presets with a rule that would match a never-block port.
    pub refused: Vec<(String, String)>,
}

/// Comma-separated preset ids; case and spaces ignored. `extra` are ports to protect on this PC (the Fleet server's).
pub fn select(raw: &str, extra: &[u16]) -> Selection {
    let mut out = Selection::default();
    let (mut seen, mut unknown) = (BTreeSet::new(), BTreeSet::new());
    for part in raw.split(',') {
        let id = part.trim().to_ascii_lowercase();
        if id.is_empty() || !seen.insert(id.clone()) {
            continue;
        }
        let Some(p) = preset(&id) else { unknown.insert(id); continue };
        match p.rules.iter().find_map(|r| conflict(r, extra)) {
            Some(port) => out.refused.push((id, format!("would block port {port}"))),
            None => out.accepted.push(id),
        }
    }
    out.accepted.sort();
    out.unknown = unknown.into_iter().collect();
    out
}

/// Name of the n-th rule of a preset, e.g. `WINCOMMANDER_POLICY_telnet_1`.
pub fn rule_name(preset_id: &str, index: usize) -> String {
    format!("{RULE_PREFIX}{preset_id}_{}", index + 1)
}

/// Every rule name the catalogue can produce, with its rule.
pub fn all_rules() -> Vec<(String, &'static Rule)> {
    PRESETS.iter().flat_map(|p| p.rules.iter().enumerate().map(|(i, r)| (rule_name(p.id, i), r))).collect()
}

/// Arguments of `netsh advfirewall firewall add rule ...` for one rule.
pub fn add_args(name: &str, rule: &Rule) -> Vec<String> {
    let (dir, port_key) = match rule.direction {
        Inbound => ("in", "localport"),
        Outbound => ("out", "remoteport"),
    };
    ["advfirewall", "firewall", "add", "rule"].iter().map(|s| s.to_string())
        .chain([format!("name={name}"), format!("dir={dir}"), "action=block".into(), "enable=yes".into(), "profile=any".into(), format!("protocol={}", rule.protocol), format!("{port_key}={}", rule.ports)])
        .collect()
}

#[derive(Debug, PartialEq, Eq)]
pub struct Command {
    pub args: Vec<String>,
    /// A failed delete is normal (the rule was not there); a failed add is not.
    pub must_succeed: bool,
}

fn delete_args(name: &str) -> Vec<String> {
    ["advfirewall", "firewall", "delete", "rule"].iter().map(|s| s.to_string()).chain([format!("name={name}")]).collect()
}

/// The netsh calls that make the machine hold exactly the rules of `desired` presets: every other
/// catalogue rule is deleted, and each desired rule is deleted and added again so an edited or disabled copy is repaired.
pub fn commands(desired: &[String]) -> Vec<Command> {
    let mut out = Vec::new();
    for (name, rule) in all_rules() {
        let wanted = desired.iter().any(|id| name.starts_with(&format!("{RULE_PREFIX}{id}_")));
        out.push(Command { args: delete_args(&name), must_succeed: false });
        if wanted {
            out.push(Command { args: add_args(&name, rule), must_succeed: true });
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn commands_hold_exactly_the_desired_presets_and_never_name_a_rule_outside_the_catalogue() {
        let none = commands(&[]);
        assert!(none.iter().all(|c| c.args[2] == "delete") && none.len() == all_rules().len());
        let some = commands(&["telnet".to_string()]);
        let adds: Vec<&Command> = some.iter().filter(|c| c.args[2] == "add").collect();
        assert_eq!(adds.len(), 2);
        assert!(adds.iter().all(|c| c.must_succeed && c.args.iter().any(|a| a.starts_with("name=WINCOMMANDER_POLICY_telnet_"))));
        assert!(some.iter().all(|c| c.args.iter().any(|a| a.starts_with(&format!("name={RULE_PREFIX}")))));
        // `telnet` must not pull in a preset that merely starts with the same letters.
        assert!(commands(&["tftp".to_string()]).iter().all(|c| c.args[2] != "add" || c.args.iter().any(|a| a.contains("tftp"))));
    }

    #[test]
    fn no_shipped_preset_touches_a_never_block_port() {
        for p in PRESETS {
            for r in p.rules {
                assert_eq!(conflict(r, &[]), None, "{} {}", p.id, r.ports);
            }
        }
        assert_eq!(select("telnet,ftp-plain,tftp,remote-access-ports,legacy-name-discovery", &[]).refused, []);
    }

    #[test]
    fn every_directory_domain_and_management_port_is_refused_in_both_directions() {
        for port in ["53", "88", "123", "135", "139", "389", "443", "445", "464", "636", "3268", "3389", "5985", "5986", "9389", "80", "49152", "60000", "65535", "1-100", "3000-3400"] {
            for direction in [Inbound, Outbound] {
                let r = Rule { direction, protocol: "TCP", ports: port };
                assert!(conflict(&r, &[]).is_some(), "{port} {direction:?}");
            }
        }
        assert!(conflict(&Rule { direction: Outbound, protocol: "TCP", ports: "22,3389" }, &[]).is_some());
    }

    #[test]
    fn unreadable_port_lists_are_refused_and_harmless_ones_pass() {
        for bad in ["", "abc", "0", "70000", "9-3", "22,,23"] {
            assert!(conflict(&Rule { direction: Inbound, protocol: "TCP", ports: bad }, &[]).is_some(), "{bad}");
        }
        assert_eq!(conflict(&Rule { direction: Inbound, protocol: "TCP", ports: "2222,5000-5010" }, &[]), None);
    }

    #[test]
    fn the_fleet_servers_port_is_protected_on_this_pc() {
        let r = Rule { direction: Outbound, protocol: "TCP", ports: "5938,7070" };
        assert_eq!(conflict(&r, &[7070]).as_deref(), Some("7070 (Fleet server)"));
        let s = select("remote-access-ports,telnet", &[7070]);
        assert_eq!((s.accepted, s.refused.len()), (vec!["telnet".to_string()], 1));
    }

    #[test]
    fn ids_are_trimmed_case_blind_and_unknown_ones_reported_never_turned_into_rules() {
        let s = select(" Telnet, tftp,TELNET,permit-all,,3389 ", &[]);
        assert_eq!((s.accepted, s.unknown), (vec!["telnet".to_string(), "tftp".to_string()], vec!["3389".to_string(), "permit-all".to_string()]));
        assert_eq!(select("", &[]), Selection::default());
    }

    #[test]
    fn rule_names_are_unique_prefixed_and_the_netsh_arguments_use_the_right_port_side() {
        let all = all_rules();
        let names: BTreeSet<&String> = all.iter().map(|(n, _)| n).collect();
        assert_eq!(names.len(), all.len());
        assert!(all.iter().all(|(n, _)| n.starts_with(RULE_PREFIX) && !n.contains(' ')));
        let (name, inbound) = &all[0];
        assert!(add_args(name, inbound).contains(&"localport=23".to_string()) && add_args(name, inbound).contains(&"dir=in".to_string()));
        let (name, outbound) = &all[1];
        let args = add_args(name, outbound);
        assert!(args.contains(&"remoteport=23".to_string()) && args.contains(&"action=block".to_string()) && !args.iter().any(|a| a.starts_with("localport")));
    }
}
