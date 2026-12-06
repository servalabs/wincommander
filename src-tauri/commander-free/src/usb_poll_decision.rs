// SPDX-License-Identifier: AGPL-3.0-or-later
use std::collections::BTreeMap;

/// The volume query is expensive, so it only runs when it can have changed.
pub(super) fn should_query_volumes<T: PartialEq>(
    previous_identities: &BTreeMap<String, T>,
    current_identities: &BTreeMap<String, T>,
    previous_mask: u32,
    current_mask: u32,
    last_volume_query_failed: bool,
    is_first_poll: bool,
) -> bool {
    is_first_poll
        || last_volume_query_failed
        || previous_mask != current_mask
        || previous_identities != current_identities
}

#[cfg(test)]
mod tests {
    use super::*;

    fn map(items: &[(&str, &str)]) -> BTreeMap<String, String> {
        items
            .iter()
            .map(|(key, status)| (key.to_string(), status.to_string()))
            .collect()
    }

    #[test]
    fn first_poll_always_queries() {
        let same = map(&[("a", "OK")]);
        assert!(should_query_volumes(&same, &same, 4, 4, false, true));
    }

    #[test]
    fn unchanged_state_skips_the_query() {
        let same = map(&[("a", "OK")]);
        assert!(!should_query_volumes(&same, &same, 4, 4, false, false));
    }

    #[test]
    fn changed_status_on_an_existing_device_queries() {
        let before = map(&[("a", "OK")]);
        let after = map(&[("a", "Error")]);
        assert!(should_query_volumes(&before, &after, 4, 4, false, false));
    }

    #[test]
    fn added_or_removed_device_queries() {
        let one = map(&[("a", "OK")]);
        let two = map(&[("a", "OK"), ("b", "OK")]);
        assert!(should_query_volumes(&one, &two, 4, 4, false, false));
        assert!(should_query_volumes(&two, &one, 4, 4, false, false));
    }

    #[test]
    fn changed_drive_mask_queries() {
        let same = map(&[("a", "OK")]);
        assert!(should_query_volumes(&same, &same, 4, 12, false, false));
    }

    #[test]
    fn previous_failure_queries_again() {
        let same = map(&[("a", "OK")]);
        assert!(should_query_volumes(&same, &same, 4, 4, true, false));
    }
}
