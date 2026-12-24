// SPDX-License-Identifier: AGPL-3.0-or-later
//! The policy-owned block of the hosts file: what goes in it, and how it is put in or taken out.
//! Its markers differ from the Network panel's (`WINCOMMANDER_BLOCKLIST_*`), so neither side can
//! ever rewrite or undo the other's lines.

use crate::lists::Lists;
use crate::protect::Protected;

pub const START: &str = "# WINCOMMANDER_POLICY_BLOCKLIST_START";
pub const END: &str = "# WINCOMMANDER_POLICY_BLOCKLIST_END";

#[derive(Debug, Default, PartialEq, Eq)]
pub struct Plan {
    /// (list id, hosts that will be written).
    pub lists: Vec<(String, Vec<String>)>,
    /// Hosts dropped because they are protected: (list id, host).
    pub refused: Vec<(String, String)>,
}

impl Plan {
    pub fn host_count(&self) -> usize {
        self.lists.iter().map(|(_, hosts)| hosts.len()).sum()
    }
}

/// What the block will hold for `ids` (already validated against `lists`), minus protected names.
pub fn plan(ids: &[String], lists: &Lists, protected: &Protected) -> Plan {
    let mut out = Plan::default();
    for id in ids {
        let Some(all) = lists.hosts(id) else { continue };
        let (keep, drop): (Vec<&String>, Vec<&String>) = all.iter().partition(|h| !protected.is_protected(h));
        out.refused.extend(drop.into_iter().map(|h| (id.clone(), h.clone())));
        out.lists.push((id.clone(), keep.into_iter().cloned().collect()));
    }
    out
}

/// The block text, CRLF lines, no trailing newline. Only hosts in `plan` are ever written.
pub fn render(plan: &Plan) -> String {
    let ids: Vec<&str> = plan.lists.iter().map(|(id, _)| id.as_str()).collect();
    let mut lines = vec![START.to_string(), format!("# Enforced by policy: {}", ids.join(", ")), "# Managed by WinCommander policy - changes here are reverted".to_string()];
    for (id, hosts) in &plan.lists {
        lines.push(format!("# --- {id} ---"));
        lines.extend(hosts.iter().map(|h| format!("0.0.0.0 {h}")));
    }
    lines.push(END.to_string());
    lines.join("\r\n")
}

#[derive(Debug, PartialEq, Eq)]
pub enum MergeError {
    /// A marker is missing, repeated or out of order; nothing may be guessed.
    DamagedBlock,
}

/// Byte range of the existing block, from the first marker's line start to the end marker's line end
/// (without its newline).
fn find_block(content: &str) -> Result<Option<(usize, usize)>, MergeError> {
    let (mut start, mut end, mut offset) = (Vec::new(), Vec::new(), 0);
    for segment in content.split_inclusive('\n') {
        let trimmed = segment.trim_end_matches(['\r', '\n']);
        if trimmed == START {
            start.push(offset);
        } else if trimmed == END {
            end.push(offset + trimmed.len());
        }
        offset += segment.len();
    }
    match (start.as_slice(), end.as_slice()) {
        ([], []) => Ok(None),
        ([s], [e]) if s < e => Ok(Some((*s, *e))),
        _ => Err(MergeError::DamagedBlock),
    }
}

/// The content with the policy block set to `block`, or removed when `None`. Every byte outside the
/// block is copied unchanged.
pub fn merge(content: &str, block: Option<&str>) -> Result<String, MergeError> {
    let found = find_block(content)?;
    Ok(match (found, block) {
        (Some((s, e)), Some(b)) => format!("{}{}{}", &content[..s], b, &content[e..]),
        (Some((s, e)), None) => {
            let tail = content[e..].strip_prefix("\r\n").or_else(|| content[e..].strip_prefix('\n')).unwrap_or(&content[e..]);
            format!("{}{}", &content[..s], tail)
        }
        (None, Some(b)) => {
            let gap = if content.is_empty() || content.ends_with('\n') { "" } else { "\r\n" };
            format!("{content}{gap}{b}\r\n")
        }
        (None, None) => content.to_string(),
    })
}

/// The ids named in the current block, for reports. `None` when there is no block.
pub fn applied_ids(content: &str) -> Option<Vec<String>> {
    let (s, e) = find_block(content).ok().flatten()?;
    let line = content[s..e].lines().find_map(|l| l.strip_prefix("# Enforced by policy:"))?;
    Some(line.split(',').map(|p| p.trim().to_string()).filter(|p| !p.is_empty()).collect())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::lists::{lists, parse_data};

    fn sample() -> Lists {
        parse_data("'a' = @'\n0.0.0.0 one.example.com\n0.0.0.0 login.live.com\n0.0.0.0 x.corp.example.com\n'@\n'b' = @'\n0.0.0.0 two.example.com\n'@\n")
    }

    fn block_for(ids: &[&str]) -> (Plan, String) {
        let protected = Protected::new(["corp.example.com".to_string()]);
        let ids: Vec<String> = ids.iter().map(|s| s.to_string()).collect();
        let p = plan(&ids, &sample(), &protected);
        let text = render(&p);
        (p, text)
    }

    #[test]
    fn protected_hosts_are_refused_and_reported_and_never_written() {
        let (p, text) = block_for(&["a", "b"]);
        assert_eq!(p.refused, [("a".to_string(), "login.live.com".to_string()), ("a".to_string(), "x.corp.example.com".to_string())]);
        assert!(!text.contains("login.live.com") && !text.contains("corp.example.com"));
        assert!(text.contains("0.0.0.0 one.example.com") && text.contains("0.0.0.0 two.example.com"));
        assert_eq!(p.host_count(), 2);
    }

    #[test]
    fn only_listed_domains_are_ever_written() {
        let (_, text) = block_for(&["b"]);
        assert!(!text.contains("one.example.com"));
        let written: Vec<&str> = text.lines().filter(|l| l.starts_with("0.0.0.0")).collect();
        assert_eq!(written, ["0.0.0.0 two.example.com"]);
    }

    #[test]
    fn a_block_is_added_after_user_lines_and_removed_again_leaving_them_untouched() {
        let original = "# my notes\r\n127.0.0.1 localhost\r\n10.0.0.9 nas.home\r\n";
        let (_, text) = block_for(&["a"]);
        let with = merge(original, Some(&text)).unwrap();
        assert!(with.starts_with(original) && with.ends_with("\r\n"));
        assert_eq!(merge(&with, None).unwrap(), original);
    }

    #[test]
    fn merging_the_same_block_twice_changes_nothing() {
        let (_, text) = block_for(&["a", "b"]);
        let once = merge("1.2.3.4 host\r\n", Some(&text)).unwrap();
        assert_eq!(merge(&once, Some(&text)).unwrap(), once);
    }

    #[test]
    fn a_changed_list_replaces_the_old_block_in_place_and_keeps_lines_around_it() {
        let (_, a) = block_for(&["a"]);
        let (_, b) = block_for(&["b"]);
        let content = format!("top\r\n{a}\r\nbottom entry\r\n");
        let next = merge(&content, Some(&b)).unwrap();
        assert_eq!(next, format!("top\r\n{b}\r\nbottom entry\r\n"));
        assert_eq!(merge(&next, None).unwrap(), "top\r\nbottom entry\r\n");
    }

    #[test]
    fn the_panels_own_block_is_never_touched_or_mistaken_for_ours() {
        let panel = "# WINCOMMANDER_BLOCKLIST_START\r\n# Applied: ai-sites\r\n0.0.0.0 x.ai\r\n# WINCOMMANDER_BLOCKLIST_END\r\n";
        let (_, text) = block_for(&["a"]);
        let with = merge(panel, Some(&text)).unwrap();
        assert!(with.starts_with(panel));
        assert_eq!(merge(&with, None).unwrap(), panel);
        assert_eq!(merge(panel, None).unwrap(), panel);
    }

    #[test]
    fn a_damaged_block_is_refused_not_repaired() {
        let (_, text) = block_for(&["a"]);
        let only_start = format!("keep\r\n{START}\r\n0.0.0.0 stray.example.com\r\n");
        let reversed = format!("{END}\r\n{START}\r\n");
        let doubled = format!("{text}\r\n{text}\r\n");
        for bad in [only_start, reversed, doubled] {
            assert_eq!(merge(&bad, Some(&text)), Err(MergeError::DamagedBlock));
            assert_eq!(merge(&bad, None), Err(MergeError::DamagedBlock));
        }
    }

    #[test]
    fn lf_only_files_a_missing_final_newline_and_empty_files_are_handled() {
        let (_, text) = block_for(&["b"]);
        assert_eq!(merge("", Some(&text)).unwrap(), format!("{text}\r\n"));
        assert_eq!(merge("a b", Some(&text)).unwrap(), format!("a b\r\n{text}\r\n"));
        let lf = format!("x y\n{}\n", text.replace("\r\n", "\n"));
        assert_eq!(merge(&lf, None).unwrap(), "x y\n");
    }

    #[test]
    fn the_applied_ids_are_read_back_from_the_block() {
        let (_, text) = block_for(&["a", "b"]);
        assert_eq!(applied_ids(&merge("x\r\n", Some(&text)).unwrap()), Some(vec!["a".into(), "b".into()]));
        assert_eq!(applied_ids("x\r\n"), None);
    }

    #[test]
    fn a_real_list_renders_a_parseable_block_without_wildcards() {
        let ids: Vec<String> = ["remote-access", "social-media"].map(String::from).to_vec();
        let p = plan(&ids, lists(), &Protected::new([]));
        let text = render(&p);
        assert!(text.contains("0.0.0.0 anydesk.com") && text.contains("0.0.0.0 www.facebook.com"));
        assert!(!text.contains('*'));
    }
}
