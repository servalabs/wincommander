// SPDX-License-Identifier: AGPL-3.0-or-later
// What this PC itself says about a Fleet enrolment, from files only (presence, never DPAPI content):
// the same two things Pro's own `rollout-enrol` looks at. `enrol-result.json` is NOT evidence: it is a
// report of one earlier attempt and survives a wipe of the enrolment it describes.
//
//   enrolled           the enrolment record exists (`fleet-secrets` or `fleet-machine\secrets`)
//   recovery required  no record, but the agent's remote state still names an earlier enrolment and the
//                      device signing key (the action-outcome state secret) is gone. Pro's outcome emitter
//                      refuses to start then ("signing key is missing for an existing enrollment") so it
//                      never overwrites the old signer. It shows up in Pro only as a 2-minute wait and an
//                      "unavailable" answer, so Free recognises the state itself, before any call.
//
// Pro is the authority for everything else: when this says NotEnrolled, Pro is still asked and decides.

use std::path::Path;

/// The enrolment's own record (`commander-pro` `rollout_probe::BINDING_FILE`).
const RECORD_FILE: &str = "fleet-unenroll-binding-v1.dpapi";
/// The device signing key and queue (`commander-pro` `outcome_emitter::OUTCOME_EMITTER_STATE_SECRET`).
const SIGNING_STATE_FILE: &str = "fleet-action-outcome-state-v1.dpapi";
const REMOTE_STATE_FILE: &str = "fleet-remote-state.json";
/// The agent's hand-off file holds a bounded queue; anything larger is not read.
const MAX_REMOTE_STATE_BYTES: u64 = 8 * 1024 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LocalEnrolment {
    Enrolled,
    RecoveryRequired,
    /// No enrolment on the PC, or this could not be told: Pro decides.
    NotEnrolled,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum RemoteState {
    Absent,
    NamesAnEnrolment,
    NamesNone,
    Unreadable,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Facts {
    pub record_present: bool,
    pub remote_state: RemoteState,
    pub signing_state_present: bool,
}

pub(super) fn classify(facts: Facts) -> LocalEnrolment {
    if facts.record_present {
        return LocalEnrolment::Enrolled;
    }
    if facts.remote_state == RemoteState::NamesAnEnrolment && !facts.signing_state_present {
        return LocalEnrolment::RecoveryRequired;
    }
    LocalEnrolment::NotEnrolled
}

/// A plain file, not a link or a folder. Anything else (or an unreadable entry) is "not there".
fn plain_file(path: &Path) -> bool {
    std::fs::symlink_metadata(path).is_ok_and(|meta| meta.is_file())
}

/// Only the two field names are looked at; nothing in the file is logged or kept.
fn remote_state(path: &Path) -> RemoteState {
    let meta = match std::fs::symlink_metadata(path) {
        Ok(meta) => meta,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return RemoteState::Absent,
        Err(_) => return RemoteState::Unreadable,
    };
    if !meta.is_file() || meta.len() > MAX_REMOTE_STATE_BYTES {
        return RemoteState::Unreadable;
    }
    let Some(value) = std::fs::read(path).ok().and_then(|bytes| serde_json::from_slice::<serde_json::Value>(&bytes).ok()) else {
        return RemoteState::Unreadable;
    };
    let names = |field: &str| value.get(field).is_some_and(|v| !v.is_null());
    if names("enrollmentDeviceId") || names("enrollmentGeneration") {
        RemoteState::NamesAnEnrolment
    } else {
        RemoteState::NamesNone
    }
}

/// `product` is `%ProgramData%\WinCommander`.
pub(super) fn read_local(product: &Path) -> LocalEnrolment {
    classify(Facts {
        record_present: plain_file(&product.join("fleet-secrets").join(RECORD_FILE)) || plain_file(&product.join("fleet-machine").join("secrets").join(RECORD_FILE)),
        remote_state: remote_state(&product.join("fleet-state").join(REMOTE_STATE_FILE)),
        // Only `fleet-secrets` is looked at, on purpose, and not `fleet-machine\secrets`. The record is searched in
        // both because either one is an enrolment. The signing state is what the ENROL path's own agent
        // (`rollout-enrol`, no machine-mode secret store selected) reads, and that is `fleet-secrets` alone
        // (Pro `fleet_secret_store::store_dir`; only the `fleet-machine` process selects the machine folder).
        // Counting a copy in the machine folder would send Pro in, where its agent refuses all the same and
        // the answer would look like an outage again.
        signing_state_present: plain_file(&product.join("fleet-secrets").join(SIGNING_STATE_FILE)),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn put(product: &Path, relative: &[&str], bytes: &[u8]) {
        let mut path = product.to_path_buf();
        for part in relative {
            path.push(part);
        }
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, bytes).unwrap();
    }

    const NAMES_ENROLMENT: &[u8] = br#"{"enrollmentDeviceId":"d-1","enrollmentGeneration":"g-1","updates":[]}"#;

    #[test]
    fn an_empty_product_folder_is_not_enrolled() {
        let product = tempfile::tempdir().unwrap();
        assert_eq!(read_local(product.path()), LocalEnrolment::NotEnrolled);
    }

    #[test]
    fn either_record_location_counts_as_enrolled_and_a_result_file_alone_does_not() {
        let app = tempfile::tempdir().unwrap();
        put(app.path(), &["fleet-secrets", RECORD_FILE], b"x");
        assert_eq!(read_local(app.path()), LocalEnrolment::Enrolled);
        let machine = tempfile::tempdir().unwrap();
        put(machine.path(), &["fleet-machine", "secrets", RECORD_FILE], b"x");
        assert_eq!(read_local(machine.path()), LocalEnrolment::Enrolled);
        let stale = tempfile::tempdir().unwrap();
        put(stale.path(), &["rollout", "enrol-result.json"], br#"{"state":"enrolled"}"#);
        assert_eq!(read_local(stale.path()), LocalEnrolment::NotEnrolled, "a report of an earlier attempt is not an enrolment");
    }

    #[test]
    fn a_folder_in_the_place_of_the_record_does_not_count() {
        let product = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(product.path().join("fleet-secrets").join(RECORD_FILE)).unwrap();
        assert_eq!(read_local(product.path()), LocalEnrolment::NotEnrolled);
    }

    #[test]
    fn a_wipe_that_kept_the_remote_state_but_lost_the_signing_state_needs_recovery() {
        let product = tempfile::tempdir().unwrap();
        put(product.path(), &["fleet-state", REMOTE_STATE_FILE], NAMES_ENROLMENT);
        assert_eq!(read_local(product.path()), LocalEnrolment::RecoveryRequired);
    }

    #[test]
    fn recovery_is_not_called_when_the_signing_state_is_still_there_or_the_record_is() {
        let product = tempfile::tempdir().unwrap();
        put(product.path(), &["fleet-state", REMOTE_STATE_FILE], NAMES_ENROLMENT);
        put(product.path(), &["fleet-secrets", SIGNING_STATE_FILE], b"x");
        assert_eq!(read_local(product.path()), LocalEnrolment::NotEnrolled, "Pro can start with its key, so Pro decides");
        put(product.path(), &["fleet-secrets", RECORD_FILE], b"x");
        assert_eq!(read_local(product.path()), LocalEnrolment::Enrolled);
        let both_lost = tempfile::tempdir().unwrap();
        put(both_lost.path(), &["fleet-state", REMOTE_STATE_FILE], NAMES_ENROLMENT);
        put(both_lost.path(), &["fleet-secrets", RECORD_FILE], b"x");
        assert_eq!(read_local(both_lost.path()), LocalEnrolment::Enrolled, "the record wins");
    }


    #[test]
    fn the_signing_state_is_looked_for_in_the_app_store_only_because_that_is_where_the_enrol_agent_reads_it() {
        // Machine mode's copy of the signing state does not let the enrol path start: its agent reads fleet-secrets.
        let product = tempfile::tempdir().unwrap();
        put(product.path(), &["fleet-state", REMOTE_STATE_FILE], NAMES_ENROLMENT);
        put(product.path(), &["fleet-machine", "secrets", SIGNING_STATE_FILE], b"x");
        assert_eq!(read_local(product.path()), LocalEnrolment::RecoveryRequired);
        // With the record in the machine folder as well, it is an enrolment and nothing is asked of recovery.
        put(product.path(), &["fleet-machine", "secrets", RECORD_FILE], b"x");
        assert_eq!(read_local(product.path()), LocalEnrolment::Enrolled);
    }
    #[test]
    fn remote_state_that_names_no_enrolment_or_cannot_be_read_never_demands_recovery() {
        for (name, bytes) in [
            ("no enrolment fields", br#"{"updates":[]}"#.as_slice()),
            ("null fields", br#"{"enrollmentDeviceId":null,"enrollmentGeneration":null}"#.as_slice()),
            ("not json", b"{nope".as_slice()),
            ("empty", b"".as_slice()),
        ] {
            let product = tempfile::tempdir().unwrap();
            put(product.path(), &["fleet-state", REMOTE_STATE_FILE], bytes);
            assert_eq!(read_local(product.path()), LocalEnrolment::NotEnrolled, "{name}");
        }
        let folder = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(folder.path().join("fleet-state").join(REMOTE_STATE_FILE)).unwrap();
        assert_eq!(read_local(folder.path()), LocalEnrolment::NotEnrolled, "a folder in its place");
    }

    #[test]
    fn classify_is_the_whole_rule() {
        let facts = |record_present, remote_state, signing_state_present| Facts { record_present, remote_state, signing_state_present };
        use RemoteState::*;
        assert_eq!(classify(facts(true, Absent, false)), LocalEnrolment::Enrolled);
        assert_eq!(classify(facts(false, NamesAnEnrolment, false)), LocalEnrolment::RecoveryRequired);
        assert_eq!(classify(facts(false, NamesAnEnrolment, true)), LocalEnrolment::NotEnrolled);
        assert_eq!(classify(facts(false, Unreadable, false)), LocalEnrolment::NotEnrolled);
        assert_eq!(classify(facts(false, Absent, false)), LocalEnrolment::NotEnrolled);
        assert_eq!(classify(facts(false, NamesNone, false)), LocalEnrolment::NotEnrolled);
    }
}
