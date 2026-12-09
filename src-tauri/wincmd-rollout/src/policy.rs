// SPDX-License-Identifier: AGPL-3.0-or-later
//! Policy value registry and the merge rule.
//!
//! Group Policy (domain IT) ALWAYS wins and binds administrators too.
//! Fleet may set any value Group Policy has not set. Effective value =
//! Group Policy, else Fleet, else the user's own setting.

use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeMap;

/// Group Policy hive. Written only by Group Policy / the domain's tooling.
pub const GP_KEY: &str = "SOFTWARE\\Policies\\ServaLabs\\WinCommander";
/// Fleet's own key, so a Group Policy refresh never overwrites it. Written
/// only by the SYSTEM machine agent (Lane 5). Users may read it, never write.
pub const FLEET_KEY: &str = "SOFTWARE\\ServaLabs\\WinCommander\\FleetPolicy";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum PolicyKind {
    /// REG_DWORD 0/1, exposed as bool (any non-zero DWORD is true).
    Flag,
    /// REG_DWORD within an inclusive range, exposed as a number.
    Count { min: u32, max: u32 },
    /// REG_SZ (REG_EXPAND_SZ is read as text), exposed as a string. Max 1024 chars.
    Text,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PolicyDef {
    pub name: &'static str,
    pub kind: PolicyKind,
    /// May the Fleet layer set it? Provisioning inputs may not: Fleet cannot
    /// enrol a PC that is not yet enrolled.
    pub fleet_settable: bool,
}

const fn def(name: &'static str, kind: PolicyKind, fleet_settable: bool) -> PolicyDef {
    PolicyDef { name, kind, fleet_settable }
}

/// Every recognised value name. Same names and types under GP_KEY and FLEET_KEY.
/// Anything else in either key is ignored.
pub const POLICY_REGISTRY: &[PolicyDef] = &[
    // The five values that exist today (3.6.x).
    def("LockTelemetryOff", PolicyKind::Flag, true),
    def("ForceSecureDNS", PolicyKind::Text, true),
    def("DisableSelfDestruct", PolicyKind::Flag, true),
    def("RequireStartupPin", PolicyKind::Flag, true),
    def("ManagedBannerText", PolicyKind::Text, true),
    // New in 3.7.0: panels hidden from staff (administrator mode shows them).
    def("HideLockdown", PolicyKind::Flag, true),
    def("HideShred", PolicyKind::Flag, true),
    def("HideTraceWipes", PolicyKind::Flag, true),
    // Administrator mode. Default allowed, 10 minutes idle.
    def("AdminModeAllowed", PolicyKind::Flag, true),
    def("AdminModeIdleMinutes", PolicyKind::Count { min: 1, max: 60 }, true),
    // Provisioning inputs (read by `--provision`, Group Policy only).
    def("UpdateSharePath", PolicyKind::Text, false),
    def("FleetServerUrl", PolicyKind::Text, false),
    def("EnableMachineMode", PolicyKind::Flag, false),
    // Added at integration (Lane 3 catalogue, Lane 4 screens): staff profile, panel and Fix All
    // switches. Flags only; Fleet may set them like the Hide* values above.
    def("ForceCasualPersona", PolicyKind::Flag, true),
    def("ForceGuidedInterface", PolicyKind::Flag, true),
    def("SkipFirstRunTour", PolicyKind::Flag, true),
    def("UpdatesManagedByIT", PolicyKind::Flag, true),
    def("HideSavedSitesPanel", PolicyKind::Flag, true),
    def("HideFlowsPanel", PolicyKind::Flag, true),
    def("HideProductivityPanel", PolicyKind::Flag, true),
    def("FixAllExcludeServiceProfile", PolicyKind::Flag, true),
    def("FixAllExcludeClipboardHistory", PolicyKind::Flag, true),
    def("FixAllExcludeClipboardSync", PolicyKind::Flag, true),
];

pub fn policy_def(name: &str) -> Option<&'static PolicyDef> {
    POLICY_REGISTRY.iter().find(|d| d.name == name)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum PolicySource {
    Group,
    Fleet,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EffectiveEntry {
    pub value: Value,
    pub source: PolicySource,
}

/// Result of `get_effective_policy`. `values` holds only locked names (a name
/// absent here is the user's to change). `locked_by_group` / `locked_by_fleet`
/// are the same names split by source; the console and the heartbeat use them.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EffectivePolicy {
    pub values: BTreeMap<String, EffectiveEntry>,
    pub locked_by_group: Vec<String>,
    pub locked_by_fleet: Vec<String>,
}

impl EffectivePolicy {
    pub fn is_locked(&self, name: &str) -> bool {
        self.values.contains_key(name)
    }
}

/// Validate one raw registry read against the registry. `None` means the value
/// is ignored (unknown name, wrong type, out of range, too long).
pub fn normalise(name: &str, raw: &Value) -> Option<Value> {
    let def = policy_def(name)?;
    match (def.kind, raw) {
        (PolicyKind::Flag, Value::Bool(b)) => Some(Value::Bool(*b)),
        (PolicyKind::Flag, Value::Number(n)) => Some(Value::Bool(n.as_u64().is_some_and(|v| v != 0))),
        (PolicyKind::Count { min, max }, Value::Number(n)) => {
            let v = n.as_u64()?;
            (v >= u64::from(min) && v <= u64::from(max)).then(|| Value::from(v))
        }
        (PolicyKind::Text, Value::String(s)) if s.chars().count() <= 1024 => Some(Value::String(s.clone())),
        _ => None,
    }
}

/// The merge rule, in one place. `group` and `fleet` are raw (name, value)
/// reads of the two registry keys. A name set by Group Policy is never taken
/// from Fleet, even when Fleet's value would be "more restrictive".
pub fn merge_policy(group: &[(String, Value)], fleet: &[(String, Value)]) -> EffectivePolicy {
    let mut out = EffectivePolicy::default();
    for (name, raw) in group {
        if let Some(value) = normalise(name, raw) {
            out.values.insert(name.clone(), EffectiveEntry { value, source: PolicySource::Group });
        }
    }
    for (name, raw) in fleet {
        let Some(def) = policy_def(name) else { continue };
        if !def.fleet_settable || out.values.contains_key(name) {
            continue;
        }
        if let Some(value) = normalise(name, raw) {
            out.values.insert(name.clone(), EffectiveEntry { value, source: PolicySource::Fleet });
        }
    }
    for (name, entry) in &out.values {
        match entry.source {
            PolicySource::Group => out.locked_by_group.push(name.clone()),
            PolicySource::Fleet => out.locked_by_fleet.push(name.clone()),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn kv(n: &str, v: Value) -> (String, Value) {
        (n.to_string(), v)
    }

    #[test]
    fn group_policy_beats_fleet_even_when_false() {
        let p = merge_policy(&[kv("HideShred", json!(0))], &[kv("HideShred", json!(1))]);
        assert_eq!(p.values["HideShred"].value, json!(false));
        assert_eq!(p.values["HideShred"].source, PolicySource::Group);
        assert_eq!(p.locked_by_group, vec!["HideShred"]);
        assert!(p.locked_by_fleet.is_empty());
    }

    #[test]
    fn fleet_fills_what_group_policy_left() {
        let p = merge_policy(&[kv("HideShred", json!(1))], &[kv("HideLockdown", json!(1)), kv("HideShred", json!(0))]);
        assert_eq!(p.values["HideLockdown"].source, PolicySource::Fleet);
        assert_eq!(p.values["HideShred"].source, PolicySource::Group);
        assert!(!p.is_locked("HideTraceWipes"));
    }

    #[test]
    fn registry_names_are_unique_and_the_added_flags_are_fleet_settable() {
        let mut seen = std::collections::BTreeSet::new();
        for d in POLICY_REGISTRY {
            assert!(seen.insert(d.name), "duplicate {}", d.name);
        }
        assert_eq!(POLICY_REGISTRY.len(), 23);
        for name in ["UpdatesManagedByIT", "HideFlowsPanel", "ForceCasualPersona", "FixAllExcludeClipboardSync"] {
            let def = policy_def(name).unwrap();
            assert!(def.fleet_settable && def.kind == PolicyKind::Flag, "{name}");
        }
        let p = merge_policy(&[], &[kv("UpdatesManagedByIT", json!(1))]);
        assert_eq!(p.values["UpdatesManagedByIT"].source, PolicySource::Fleet);
    }

    #[test]
    fn fleet_cannot_set_provisioning_inputs() {
        let p = merge_policy(&[], &[kv("EnableMachineMode", json!(1)), kv("FleetServerUrl", json!("https://x"))]);
        assert!(p.values.is_empty());
    }

    #[test]
    fn bad_types_and_ranges_are_ignored_not_fallen_through_to_garbage() {
        assert_eq!(normalise("AdminModeIdleMinutes", &json!(0)), None);
        assert_eq!(normalise("AdminModeIdleMinutes", &json!(61)), None);
        assert_eq!(normalise("AdminModeIdleMinutes", &json!(15)), Some(json!(15)));
        assert_eq!(normalise("HideShred", &json!("yes")), None);
        assert_eq!(normalise("Unknown", &json!(1)), None);
        assert_eq!(normalise("ManagedBannerText", &json!("a".repeat(1025))), None);
    }

    #[test]
    fn a_bad_group_value_does_not_block_a_good_fleet_value() {
        let p = merge_policy(&[kv("HideShred", json!("junk"))], &[kv("HideShred", json!(1))]);
        assert_eq!(p.values["HideShred"].source, PolicySource::Fleet);
    }
}
