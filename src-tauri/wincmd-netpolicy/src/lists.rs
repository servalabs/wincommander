// SPDX-License-Identifier: AGPL-3.0-or-later
//! The blocklist data, taken from the file the Network panel's PowerShell uses (no second copy). `build.rs`
//! extracts only the host lists from that file, so none of its PowerShell ends up in the binary.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::OnceLock;

const DATA: &str = include_str!(concat!(env!("OUT_DIR"), "/blocklists-data.txt"));

#[derive(Debug, Default)]
pub struct Lists {
    hosts: BTreeMap<String, Vec<String>>,
    skipped: BTreeMap<String, usize>,
}

impl Lists {
    pub fn ids(&self) -> impl Iterator<Item = &str> {
        self.hosts.keys().map(String::as_str)
    }
    pub fn hosts(&self, id: &str) -> Option<&[String]> {
        self.hosts.get(id).map(Vec::as_slice)
    }
    /// Lines that are not a plain `0.0.0.0 <hostname>` (wildcards, paths): a hosts file cannot use them.
    pub fn skipped(&self, id: &str) -> usize {
        self.skipped.get(id).copied().unwrap_or(0)
    }
}

pub fn lists() -> &'static Lists {
    static LISTS: OnceLock<Lists> = OnceLock::new();
    LISTS.get_or_init(|| parse_data(DATA))
}

/// A DNS name a hosts entry can match: letters, digits, `-`, `_`, dots; not an IP address.
pub fn valid_hostname(host: &str) -> bool {
    if host.is_empty() || host.len() > 253 || !host.contains('.') {
        return false;
    }
    let labels_ok = host.split('.').all(|label| {
        !label.is_empty() && label.len() <= 63 && label.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
    });
    let numeric = host.split('.').all(|label| label.chars().all(|c| c.is_ascii_digit()));
    labels_ok && !numeric
}

/// Reads every `'name' = @' ... '@` here-string; line endings may be CRLF.
pub fn parse_data(text: &str) -> Lists {
    let mut out = Lists::default();
    let mut current: Option<String> = None;
    for raw in text.lines() {
        let line = raw.trim();
        match &current {
            None => {
                if let Some(name) = line.strip_prefix('\'').and_then(|rest| rest.split_once('\'')).and_then(|(name, tail)| {
                    let tail = tail.trim_start();
                    (tail.starts_with('=') && tail[1..].trim() == "@'").then(|| name.to_string())
                }) {
                    out.hosts.entry(name.clone()).or_default();
                    current = Some(name);
                }
            }
            Some(name) => {
                if line == "'@" {
                    current = None;
                    continue;
                }
                let mut parts = line.split_whitespace();
                let (ip, host) = (parts.next(), parts.next());
                match (ip, host, parts.next()) {
                    (Some("0.0.0.0"), Some(host), None) if valid_hostname(&host.to_ascii_lowercase()) => {
                        let list = out.hosts.get_mut(name).expect("opened above");
                        let host = host.to_ascii_lowercase();
                        if !list.contains(&host) {
                            list.push(host);
                        }
                    }
                    (None, _, _) => {}
                    _ => *out.skipped.entry(name.clone()).or_default() += 1,
                }
            }
        }
    }
    out
}

/// The result of reading an `EnforcedBlocklists` value.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct IdParse {
    /// Known list ids, sorted and unique.
    pub accepted: Vec<String>,
    pub unknown: Vec<String>,
}

/// Comma-separated list ids; case and spaces ignored; the `blocklist.` prefix of the app's ids is accepted.
pub fn parse_ids(raw: &str, known: &Lists) -> IdParse {
    let (mut accepted, mut unknown) = (BTreeSet::new(), BTreeSet::new());
    for part in raw.split(',') {
        let id = part.trim().to_ascii_lowercase();
        let id = id.strip_prefix("blocklist.").unwrap_or(&id).to_string();
        if id.is_empty() {
            continue;
        }
        if known.hosts(&id).is_some() {
            accepted.insert(id);
        } else {
            unknown.insert(id);
        }
    }
    IdParse { accepted: accepted.into_iter().collect(), unknown: unknown.into_iter().collect() }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_real_data_file_yields_every_list_and_only_valid_names() {
        let l = lists();
        assert_eq!(l.ids().count(), 15);
        for id in l.ids() {
            let hosts = l.hosts(id).unwrap();
            assert!(!hosts.is_empty(), "{id} is empty");
            assert!(hosts.iter().all(|h| valid_hostname(h) && !h.contains('*')), "{id}");
        }
        assert!(l.hosts("remote-access").unwrap().contains(&"anydesk.com".to_string()));
        assert!(l.hosts("social-media").unwrap().contains(&"www.facebook.com".to_string()));
    }

    #[test]
    fn wildcards_and_paths_are_skipped_and_counted_not_written() {
        let l = parse_data("'x' = @'\r\n0.0.0.0 good.example.com\r\n0.0.0.0 bad*.example.com\r\n0.0.0.0 a.org/forums\r\n127.0.0.1 other.com\r\n0.0.0.0 good.example.com\r\n'@\r\n");
        assert_eq!(l.hosts("x").unwrap(), ["good.example.com"]);
        assert_eq!(l.skipped("x"), 3);
        assert!(lists().skipped("autodesk") >= 1);
    }

    #[test]
    fn names_that_are_not_dns_names_are_rejected() {
        for bad in ["", "localhost", "1.2.3.4", "a..b.com", "-.com.", "x y.com", "a/b.com", "a*.com"] {
            assert!(!valid_hostname(bad), "{bad}");
        }
        assert!(valid_hostname("a-b_c.example.co.uk"));
    }

    #[test]
    fn ids_are_trimmed_case_blind_deduplicated_and_unknown_ones_are_reported() {
        let p = parse_ids(" Remote-Access, blocklist.social-media,remote-access,,nonsense,Telemetry ", lists());
        assert_eq!(p.accepted, ["remote-access", "social-media"]);
        assert_eq!(p.unknown, ["nonsense", "telemetry"]);
        assert_eq!(parse_ids("  ,, ", lists()), IdParse::default());
    }
}
