// SPDX-License-Identifier: AGPL-3.0-or-later
use super::*;

const ME: &str = "S-1-5-21-1-2-3-1001";

fn list() -> Vec<(String, String)> {
    [
        (ME, r"C:\Users\me"),
        ("S-1-5-21-1-2-3-1002", r"C:\Users\other"),
        ("S-1-5-21-1-2-3-1003", r"D:\Profiles\third\"),
        ("S-1-5-18", r"C:\WINDOWS\system32\config\systemprofile"),
    ]
    .iter()
    .map(|(s, p)| (s.to_string(), p.to_string()))
    .collect()
}

#[test]
fn standard_user_does_not_get_other_profiles() {
    let excluded = excluded_profile_folders(&list(), ME, false);
    assert_eq!(excluded.len(), 3);
    assert!(excluded.contains(&r"C:\Users\other".to_string()));
    assert!(excluded.contains(&r"D:\Profiles\third".to_string()));
    assert!(excluded.iter().any(|p| p.ends_with("systemprofile")));
}

#[test]
fn own_profile_is_never_excluded_whatever_the_sid_case() {
    let excluded = excluded_profile_folders(&list(), &ME.to_lowercase(), false);
    assert!(!excluded.iter().any(|p| p == r"C:\Users\me"));
}

#[test]
fn administrator_gets_no_exclusions() {
    assert!(excluded_profile_folders(&list(), ME, true).is_empty());
}

#[test]
fn sid_comparison_is_exact_not_a_prefix() {
    let excluded = excluded_profile_folders(&list(), "S-1-5-21-1-2-3-100", false);
    assert!(excluded.contains(&r"C:\Users\me".to_string()));
}

#[test]
fn empty_relative_and_duplicate_paths_are_dropped() {
    let mut profiles = list();
    profiles.push(("S-1-5-21-9".into(), "".into()));
    profiles.push(("S-1-5-21-8".into(), r"relative\dir".into()));
    profiles.push(("S-1-5-21-7".into(), r"c:\users\OTHER".into()));
    let excluded = excluded_profile_folders(&profiles, ME, false);
    assert_eq!(excluded.len(), 3);
}

#[test]
fn profile_list_reads_on_this_machine_and_includes_this_profile_folder() {
    let listed = read_profile_list().expect("ProfileList readable");
    assert!(listed.iter().any(|(sid, _)| sid == "S-1-5-18"));
}
