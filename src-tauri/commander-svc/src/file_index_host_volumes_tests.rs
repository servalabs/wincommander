// SPDX-License-Identifier: AGPL-3.0-or-later
use super::*;

type Drive = (char, bool, Option<&'static str>, Result<Inspected, ()>);

struct Fake {
    drives: Vec<Drive>,
}

impl VolumeProbe for Fake {
    fn letters(&self) -> Vec<char> {
        self.drives.iter().map(|d| d.0).collect()
    }
    fn is_fixed_disk(&self, l: char) -> bool {
        self.drives.iter().any(|d| d.0 == l && d.1)
    }
    fn file_system(&self, l: char) -> Option<String> {
        self.drives.iter().find(|d| d.0 == l).and_then(|d| d.2.map(str::to_owned))
    }
    fn inspect(&self, l: char) -> Result<Inspected, ()> {
        self.drives.iter().find(|d| d.0 == l).map(|d| d.3.clone()).unwrap()
    }
}

fn ok(private: bool, id: &str) -> Result<Inspected, ()> {
    Ok(Inspected { is_private: private, identity: id.into() })
}

#[test]
fn ordinary_fixed_ntfs_volume_is_eligible_with_its_identity() {
    let probe = Fake { drives: vec![('C', true, Some("NTFS"), ok(false, "dev:1234"))] };
    assert_eq!(decide(&probe), vec![EligibleVolume { drive: 'C', identity: "dev:1234".into() }]);
}

#[test]
fn private_volume_is_never_eligible() {
    let probe = Fake { drives: vec![('V', true, Some("NTFS"), ok(true, "veracrypt:ab:1"))] };
    assert!(decide(&probe).is_empty());
}

#[test]
fn removable_or_non_ntfs_volume_is_not_eligible() {
    let probe = Fake {
        drives: vec![
            ('E', false, Some("NTFS"), ok(false, "a")),
            ('F', true, Some("exFAT"), ok(false, "b")),
            ('G', true, Some("ReFS"), ok(false, "c")),
            ('H', true, None, ok(false, "d")),
        ],
    };
    assert!(decide(&probe).is_empty());
}

#[test]
fn probe_error_makes_a_volume_ineligible() {
    let probe = Fake {
        drives: vec![('C', true, Some("NTFS"), Err(())), ('D', true, Some("ntfs"), ok(false, "d:1"))],
    };
    let found = decide(&probe);
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].drive, 'D');
}

#[test]
fn volume_without_an_identity_is_ineligible() {
    let probe = Fake { drives: vec![('C', true, Some("NTFS"), ok(false, ""))] };
    assert!(decide(&probe).is_empty());
}

#[test]
fn reused_letter_with_another_volume_gets_a_different_identity() {
    let first = Fake { drives: vec![('D', true, Some("NTFS"), ok(false, "dev:1"))] };
    let second = Fake { drives: vec![('D', true, Some("NTFS"), ok(false, "dev:2"))] };
    assert_ne!(decide(&first), decide(&second));
}

#[test]
fn real_machine_evaluation_cost_and_result() {
    let start = std::time::Instant::now();
    let found = eligible_volumes();
    let first = start.elapsed();
    let start = std::time::Instant::now();
    for _ in 0..50 {
        let _ = eligible_volumes();
    }
    println!("eligible={:?} first={:?} avg_of_50={:?}", found, first, start.elapsed() / 50);
}
