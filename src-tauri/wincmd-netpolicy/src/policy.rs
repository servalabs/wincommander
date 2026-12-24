// SPDX-License-Identifier: AGPL-3.0-or-later
//! What one text policy name resolves to, using the shared Group Policy / Fleet merge rule.

use serde_json::Value;
use wincmd_rollout::{merge_policy, PolicySource};

/// One registry key's answer for one value name.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Lookup {
    NotSet,
    Text(String),
    /// Present but not a string (a DWORD, binary, ...).
    WrongType,
    /// The key could not be read for a reason other than "not there".
    Unreadable,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Effective {
    /// Nothing enforces anything: absent, blank, or a wrong-typed Group Policy value.
    NotConfigured,
    Text { text: String, source: &'static str },
    /// The state cannot be known this time. Callers leave everything as it is.
    Unknown,
}

fn pair(name: &str, lookup: &Lookup) -> Vec<(String, Value)> {
    match lookup {
        Lookup::Text(t) if !t.trim().is_empty() => vec![(name.to_string(), Value::String(t.trim().to_string()))],
        Lookup::WrongType => vec![(name.to_string(), Value::Null)],
        _ => Vec::new(),
    }
}

/// Group Policy wins; a name it defines (even wrongly typed) is closed to Fleet; blank is "not configured".
pub fn effective(name: &str, group: &Lookup, fleet: &Lookup) -> Effective {
    if *group == Lookup::Unreadable || (*group == Lookup::NotSet && *fleet == Lookup::Unreadable) {
        return Effective::Unknown;
    }
    let merged = merge_policy(&pair(name, group), &pair(name, fleet));
    match merged.values.get(name) {
        Some(entry) => match (&entry.value, entry.source) {
            (Value::String(text), PolicySource::Group) => Effective::Text { text: text.clone(), source: "groupPolicy" },
            (Value::String(text), PolicySource::Fleet) => Effective::Text { text: text.clone(), source: "fleet" },
            _ => Effective::NotConfigured,
        },
        None => Effective::NotConfigured,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn t(s: &str) -> Lookup {
        Lookup::Text(s.to_string())
    }
    const N: &str = "EnforcedBlocklists";

    #[test]
    fn group_policy_beats_fleet_and_blank_means_not_configured() {
        assert_eq!(effective(N, &t("a"), &t("b")), Effective::Text { text: "a".into(), source: "groupPolicy" });
        assert_eq!(effective(N, &Lookup::NotSet, &t(" b ")), Effective::Text { text: "b".into(), source: "fleet" });
        assert_eq!(effective(N, &t("  "), &t("b")), Effective::Text { text: "b".into(), source: "fleet" });
        assert_eq!(effective(N, &Lookup::NotSet, &t("")), Effective::NotConfigured);
        assert_eq!(effective(N, &Lookup::NotSet, &Lookup::NotSet), Effective::NotConfigured);
    }

    #[test]
    fn a_wrong_typed_group_value_enforces_nothing_and_still_closes_fleet() {
        assert_eq!(effective(N, &Lookup::WrongType, &t("b")), Effective::NotConfigured);
        assert_eq!(effective(N, &Lookup::NotSet, &Lookup::WrongType), Effective::NotConfigured);
    }

    #[test]
    fn an_unreadable_key_is_unknown_never_not_configured() {
        assert_eq!(effective(N, &Lookup::Unreadable, &t("b")), Effective::Unknown);
        assert_eq!(effective(N, &Lookup::NotSet, &Lookup::Unreadable), Effective::Unknown);
        assert_eq!(effective(N, &t("a"), &Lookup::Unreadable), Effective::Text { text: "a".into(), source: "groupPolicy" });
    }

    #[test]
    fn over_long_text_is_not_enforced() {
        assert_eq!(effective(N, &Lookup::Text("a".repeat(1025)), &Lookup::NotSet), Effective::NotConfigured);
    }
}
