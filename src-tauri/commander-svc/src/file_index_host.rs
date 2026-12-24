// SPDX-License-Identifier: AGPL-3.0-or-later
//! `svc.file_index.search`: the SYSTEM service's side of file name search.
//!
//! The service alone decides which volumes are indexed, which other users' profile
//! folders a caller may not see, and which folders the caller cannot list (checked by
//! Windows as the caller, see `access`). Nothing in the request can influence any of them:
//! the caller's SID, elevation and token come from the authenticated pipe peer, never from
//! the arguments.
//! Search text, paths and file names are user data and are never logged.

use std::sync::OnceLock;
use std::time::{SystemTime, UNIX_EPOCH};

use wincmd_fileindex::{AllowAll, FileIndexHost, FolderGate, HostAnswer, HostQuery};
use wincmd_shared::file_index::FileIndexSearchRequest;

use crate::pipe::AuthenticatedPipePeer;

#[path = "file_index_host_access.rs"]
pub(crate) mod access;
#[path = "file_index_host_map.rs"]
mod map;
#[path = "file_index_host_profiles.rs"]
pub(crate) mod profiles;
#[path = "file_index_host_volumes.rs"]
pub(crate) mod volumes;

#[cfg(test)]
#[path = "file_index_host_tests.rs"]
mod tests;

/// A refusal: a stable `kind` plus a fixed message that never repeats request content.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct HostError {
    pub(crate) kind: &'static str,
    pub(crate) message: &'static str,
}

const INVALID: HostError = HostError {
    kind: "file_index_invalid",
    message: "The file search request is not valid.",
};
const NO_IDENTITY: HostError = HostError {
    kind: "file_index_forbidden",
    message: "File search requires an authenticated Windows session.",
};
const UNAVAILABLE: HostError = HostError {
    kind: "file_index_unavailable",
    message: "File search is unavailable.",
};

/// Who is asking, as the pipe established it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Caller {
    pub(crate) sid: String,
    pub(crate) is_admin: bool,
}

impl Caller {
    /// `caller_privileged` is the connection loop's token check (elevated administrator or
    /// SYSTEM). No peer, or a peer without a user SID, is not a caller.
    pub(crate) fn from_peer(
        peer: Option<&AuthenticatedPipePeer>,
        caller_privileged: bool,
    ) -> Option<Self> {
        let sid = peer?.caller_sid();
        sid.starts_with("S-1-").then(|| Self {
            sid: sid.to_owned(),
            is_admin: caller_privileged,
        })
    }
}

/// The engine as the handler sees it; tests substitute one that records its calls.
pub(crate) trait Engine {
    fn search(&self, query: &HostQuery, gate: &mut dyn FolderGate) -> HostAnswer;
}

impl Engine for FileIndexHost {
    fn search(&self, query: &HostQuery, gate: &mut dyn FolderGate) -> HostAnswer {
        FileIndexHost::search(self, query, gate)
    }
}

/// One host for the service lifetime: its tables are the expensive part.
fn shared_host() -> &'static FileIndexHost {
    static HOST: OnceLock<FileIndexHost> = OnceLock::new();
    HOST.get_or_init(|| FileIndexHost::new(Box::new(volumes::eligible_volumes)))
}

fn now_unix() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_secs())
}

/// Everything after authorization. Order matters: the request is checked before any
/// registry or engine work, so a malformed or oversized one costs nothing.
pub(crate) fn run(
    args: serde_json::Value,
    caller: Option<Caller>,
    engine: &dyn Engine,
    read_profiles: &dyn Fn() -> Result<Vec<(String, String)>, ()>,
    caller_gate: Option<&mut dyn FolderGate>,
    now_unix: u64,
) -> Result<serde_json::Value, HostError> {
    let caller = caller.ok_or(NO_IDENTITY)?;
    let request: FileIndexSearchRequest = serde_json::from_value(args).map_err(|_| INVALID)?;
    request.validate().map_err(|_| INVALID)?;

    // An administrator sees everything, so their profile list is never read. For anyone else
    // an unreadable list must stop the search: an empty list would expose every profile.
    let excluded_folders = if caller.is_admin {
        Vec::new()
    } else {
        let listed = read_profiles().map_err(|()| UNAVAILABLE)?;
        profiles::excluded_profile_folders(&listed, &caller.sid, false)
    };

    // An administrator needs no per-folder check. For anyone else a gate that could not be
    // built stops the search: running without one would show every folder's names.
    let mut open = AllowAll;
    let gate: &mut dyn FolderGate = match (caller.is_admin, caller_gate) {
        (true, _) => &mut open,
        (false, Some(gate)) => gate,
        (false, None) => return Err(UNAVAILABLE),
    };

    let query = map::host_query(&request, excluded_folders, now_unix);
    let response = map::wire_response(engine.search(&query, gate));
    serde_json::to_value(response).map_err(|_| UNAVAILABLE)
}

/// The dispatch entry. The engine may wait on disk and on a refresh, and the gate opens
/// folders as the caller, so both run off the async reactor.
pub(crate) async fn handle(
    args: serde_json::Value,
    peer: Option<&AuthenticatedPipePeer>,
    caller_privileged: bool,
) -> Result<serde_json::Value, HostError> {
    let caller = Caller::from_peer(peer, caller_privileged);
    // The caller's token is copied here, where the peer is alive, because the search runs on
    // another thread. Administrators get no gate and never need one.
    let mut gate = match (&caller, peer) {
        (Some(caller), Some(peer)) if !caller.is_admin => {
            access::CallerFolderGate::from_peer_token(peer.token(), access::SEARCH_BUDGET)
        }
        _ => None,
    };
    tokio::task::spawn_blocking(move || {
        run(
            args,
            caller,
            shared_host(),
            &profiles::read_profile_list,
            gate.as_mut().map(|gate| gate as &mut dyn FolderGate),
            now_unix(),
        )
    })
    .await
    .map_err(|_| UNAVAILABLE)?
}
