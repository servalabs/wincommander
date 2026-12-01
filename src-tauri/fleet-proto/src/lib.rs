// SPDX-License-Identifier: AGPL-3.0-or-later
//! Fleet wire types — shared by the fleet server (`commander-pro/fleet-server`)
//! and the desktop Fleet admin panel (`commander` frontend, generated via
//! ts-rs). These are pure data shapes: the protocol's security comes from
//! Ed25519 signatures + RBAC, not from keeping the definitions private.
//!
//! Invariant: NO AV-flagged command strings appear here. Remote commands
//! reference a catalog id (`catalog_id: String`), never a recombined literal.

use base64::{engine::general_purpose::STANDARD as B64, Engine as _};
use ed25519_dalek::{Signature, VerifyingKey};
use serde::{Deserialize, Serialize};
use serde_json::Value;

#[cfg(feature = "autonomous-test")]
pub mod autonomous_test;
pub mod checkin;
pub mod console_wire;
mod deployment_digest;
pub mod events;
pub mod outcomes;
pub mod policy;
#[cfg(feature = "windows-v2")]
pub mod windows_v2;

#[cfg(feature = "autonomous-test")]
pub use autonomous_test::*;
pub use checkin::*;
pub use console_wire::*;
pub use deployment_digest::canonical_json_sha256;
pub use events::*;
pub use outcomes::*;
pub use policy::*;

/// Re-exported from `wincmd-clip-rules`, the clipboard-guard rule engine's
/// SSOT for policy types (plan §4.1). This crate deliberately does NOT
/// redefine `Severity`/`Action`/`Rule`/`MatchKind`/etc. — `NON-GOALS.md`
/// forbids duplicating a shared wire type, and `wincmd-clip-rules` is
/// already the one place both the fleet console (rule editor + test panel,
/// plan §4.5) and the endpoint (the actual clipboard matcher) compile it
/// from, so a rule that validates in the console behaves identically
/// on-device. Re-exporting here gives every consumer of THIS crate —
/// fleet-server, the admin panel's `ts-codegen` output, and (through
/// `wincmd_shared::fleet`'s existing blanket re-export) Free/Pro — ONE
/// import path (`fleet_proto::{Rule, Action, Severity, ...}`) instead of a
/// second, independent dependency edge on `wincmd-clip-rules` that could
/// drift out of lockstep with this crate's own re-export.
pub use wincmd_clip_rules::{
    compile, truncate_for_match, Action, BuiltinPattern, CompileError, CompiledRuleSet,
    CooldownLedger, Emit, MatchKind, Rule, RuleId, RuleIdError, RuleSetLimits, Severity,
    StructuredKind, Verdict,
};

/// Tenant identifier. `"local"` for single-tenant self-host installs; real
/// org slugs once multi-tenancy is enabled.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[cfg_attr(feature = "ts-codegen", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts-codegen", ts(export, export_to = "fleet.ts"))]
pub struct OrgId(pub String);

/// Device identifier — the agent's `settings.device_id` (a UUID) carried as a
/// string on the wire so this crate stays dependency-light (no `uuid`). The
/// fleet server parses it to a real UUID at the storage boundary.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[cfg_attr(feature = "ts-codegen", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts-codegen", ts(export, export_to = "fleet.ts"))]
pub struct DeviceId(pub String);

/// Risk tier of a remote action — drives the safety-gate ladder in the fleet
/// server (Milestone 3) and tells the admin panel which confirmation UI to
/// render. Contains no command strings.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts-codegen", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts-codegen", ts(export, export_to = "fleet.ts"))]
#[serde(rename_all = "snake_case")]
pub enum ActionClass {
    /// Reversible, no data loss (status reads, benign config).
    Safe,
    /// Reversible but disruptive (service restart, network reconfig).
    Destructive,
    /// Cannot be undone (lockdown, erase, dismount) — top of the gate ladder.
    Irreversible,
}

impl ActionClass {
    /// The wire string used in command preimages and DB storage.
    // KT: SSOT for ActionClass → string mapping. Drive this from serde's
    // snake_case representation so it stays in sync with the JSON wire format.
    // All prior hand-written copies in store/mod.rs and fleet_push.rs are deleted.
    pub fn as_wire_str(self) -> &'static str {
        match self {
            ActionClass::Safe => "safe",
            ActionClass::Destructive => "destructive",
            ActionClass::Irreversible => "irreversible",
        }
    }
}

/// Accept only the privacy-preserving vault projection used in recovered
/// command receipts. No paths, labels, or per-user vault details are allowed.
pub fn valid_recovery_vault_status(value: &serde_json::Value) -> bool {
    let Some(object) = value.as_object() else { return false; };
    if object.get("installed").and_then(serde_json::Value::as_bool).is_none() { return false; }
    match object.get("scope").and_then(serde_json::Value::as_str) {
        Some("agent_authorized") => object.len() == 3 && object.get("mounted_count")
            .and_then(serde_json::Value::as_u64).is_some_and(|n| n <= 26),
        Some("unavailable") => object.len() == 2,
        _ => false,
    }
}

#[cfg(test)]
#[test]
fn recovery_vault_status_rejects_paths_and_unavailable_counts() {
    use serde_json::json;
    assert!(valid_recovery_vault_status(&json!({"installed":true,"scope":"agent_authorized","mounted_count":2})));
    assert!(valid_recovery_vault_status(&json!({"installed":false,"scope":"unavailable"})));
    for invalid in [json!({"installed":true,"scope":"agent_authorized","mounted_count":27}),
        json!({"installed":true,"scope":"agent_authorized","mounted_count":2,"path":"private"}),
        json!({"installed":true,"scope":"unavailable","mounted_count":0}),
        json!({"installed":true,"scope":"agent_authorized"})] { assert!(!valid_recovery_vault_status(&invalid)); }
}

/// Catalog ids for OPERATOR-signed control commands — verified against the
/// org's operator command key, NEVER the server signing key. Every catalog id
/// NOT in this list is a server-signed ordinary command. This is the SSOT for
/// the dual-key command-verification routing in `fleet-agent-core` and the
/// operator-command issuance gate in `fleet-server` (whose constant retains
/// this historical name and carries the `ActionClass` mapping). A server test
/// pins its ids equal to this list. Always compiled: every verifier needs it.
pub const DURESS_CATALOG_IDS: &[&str] = &[
    "duress_seal",
    "raise_posture",
    "duress_wipe",
    "all_clear_revoke",
    "duress_unseal",
    "all_clear",
    "rotate_key",
    "unenroll",
    "suspend_deadman",
    "set_deadman_policy",
    "set_posture_policy",
];

/// Canonical Android/operator command action classes. Android consumers must
/// validate their local table against `bindings/android-action-class-v1.json`,
/// which is pinned to this list by the `android_action_class_vectors_are_canonical`
/// test. Keeping this small operator-control table here makes it available to
/// every verifier without adding a platform-specific transport or a second
/// source of truth.
pub const DURESS_ACTION_CLASS_VECTORS: &[(&str, ActionClass)] = &[
    ("duress_seal", ActionClass::Destructive),
    ("raise_posture", ActionClass::Destructive),
    ("duress_wipe", ActionClass::Irreversible),
    ("all_clear_revoke", ActionClass::Irreversible),
    ("duress_unseal", ActionClass::Safe),
    ("all_clear", ActionClass::Safe),
    ("rotate_key", ActionClass::Safe),
    ("unenroll", ActionClass::Destructive),
    ("suspend_deadman", ActionClass::Safe),
    ("set_deadman_policy", ActionClass::Safe),
    ("set_posture_policy", ActionClass::Safe),
];

/// Whether `catalog_id` is an operator-signed control command (see
/// [`DURESS_CATALOG_IDS`]). The dual-key verifier routes these commands to the
/// pinned OPERATOR key and every other command to the pinned SERVER signing
/// key, so the server can't forge an operator command (it lacks the operator
/// key) and an operator-signed blob can't masquerade as an ordinary command.
pub fn is_duress_catalog(catalog_id: &str) -> bool {
    DURESS_CATALOG_IDS.contains(&catalog_id)
}

/// Lifecycle of a remote command. `pending` awaits multi-party approval;
/// `approved` is signed and pollable; `dispatched` was handed to the agent;
/// `acked` proves only that the agent responded; `applying` means execution is
/// still in progress; `applied` requires an explicit device-side postcondition
/// receipt. `verified` requires a separate, fresh Windows state read-back that
/// matches the applied command; it is never inferred from an acknowledgement or
/// action outcome. `failed`/`rejected`/`expired` are terminal results.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts-codegen", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts-codegen", ts(export, export_to = "fleet.ts"))]
#[serde(rename_all = "snake_case")]
pub enum CommandStatus {
    Pending,
    Approved,
    Dispatched,
    Acked,
    Applying,
    Applied,
    Verified,
    Failed,
    Rejected,
    Expired,
}

/// Explicit lifecycle state of an enrolled device. `pending` is reserved for a
/// future approve-before-active enrollment flow; devices enrolled today start
/// `active`. `suspended` is reversible (temporary hold — no re-enroll needed to
/// lift it); `revoked` and `decommissioned` are terminal (all credential
/// material is invalidated; the device must re-enroll to rejoin, subject to the
/// blocklist). A `suspended` or `revoked` device is denied config resolution and
/// command polling.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts-codegen", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts-codegen", ts(export, export_to = "fleet.ts"))]
#[serde(rename_all = "snake_case")]
pub enum DeviceLifecycle {
    Pending,
    Active,
    Suspended,
    Revoked,
    Decommissioned,
}

/// Admin request to create a remote command. `catalog_id` references a
/// COMMAND_CATALOG entry — NEVER a raw command string. `confirmation_token` is
/// required for irreversible actions (obtained from the confirm-token endpoint).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts-codegen", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts-codegen", ts(export, export_to = "fleet.ts"))]
pub struct CommandRequest {
    pub device_id: DeviceId,
    pub catalog_id: String,
    pub action_class: ActionClass,
    #[serde(default)]
    pub payload: Value,
    pub idempotency_key: String,
    pub confirmation_token: Option<String>,
}

/// Admin-facing view of a command and its gate state.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts-codegen", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts-codegen", ts(export, export_to = "fleet.ts"))]
pub struct CommandView {
    pub command_id: String,
    pub device_id: DeviceId,
    pub catalog_id: String,
    pub action_class: ActionClass,
    pub status: CommandStatus,
    pub approvals: i32,
    pub required_approvals: i32,
    pub requested_by: String,
    pub created_at: String,
    #[serde(default)]
    pub updated_at: Option<String>,
    #[serde(default)]
    pub approved_at: Option<String>,
    #[serde(default)]
    pub dispatched_at: Option<String>,
    #[serde(default)]
    pub acknowledged_at: Option<String>,
    #[serde(default)]
    pub applying_at: Option<String>,
    #[serde(default)]
    pub applied_at: Option<String>,
    #[serde(default)]
    pub verified_at: Option<String>,
    #[serde(default)]
    pub terminal_at: Option<String>,
    /// Stable request/correlation id supplied when the command was created.
    /// This is distinct from the server-assigned `command_id`.
    #[serde(default)]
    pub request_id: String,
    /// Safe, human-readable terminal reason. This is deliberately a bounded
    /// classification, not arbitrary device output or sensitive result data.
    #[serde(default)]
    pub terminal_reason: Option<String>,
    /// Command payload — included so the admin panel can reconstruct current
    /// per-capability state from command history without a separate endpoint.
    #[serde(default)]
    pub payload: Value,
}

/// What an agent receives when it polls — the signed, executable envelope. The
/// agent verifies `signature` against `signer_key` and checks `epoch_version`
/// (anti-rollback) before executing the `catalog_id` action.
///
/// # `idempotency_key` — the actual signed id (P0 fix)
///
/// The operator (offline signing tool `sign-duress-command.rs`) signs
/// `canonical_command_bytes(command_id = idempotency_key, …)` because the
/// server-assigned UUID does not exist yet at signing time. `command_id` on
/// this struct is the server-assigned UUID (delivery/dedup/ack id) — it is
/// NOT what was signed. Every verifier (fleet-agent-core, Android) MUST
/// rebuild the preimage using `idempotency_key`, never `command_id`, or
/// signature verification silently fails and the command (including
/// `duress_wipe`) never executes. See `canonical_command_bytes`'s doc.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts-codegen", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts-codegen", ts(export, export_to = "fleet.ts"))]
pub struct SignedCommand {
    pub command_id: String,
    /// The stable id the signer actually signed over (operator-signed
    /// commands: the offline tool's `--idempotency-key`; server-signed
    /// commands: the same `idempotency_key` the caller supplied at creation —
    /// see `finalize_if_ready`). Verifiers must use THIS field, not
    /// `command_id`, when rebuilding `canonical_command_bytes`.
    pub idempotency_key: String,
    pub device_id: DeviceId,
    pub catalog_id: String,
    pub action_class: ActionClass,
    pub payload: Value,
    pub epoch_version: i64,
    pub signature: String,
    pub signer_key: String,
}

/// Request a single-use confirmation token for an irreversible action.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts-codegen", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts-codegen", ts(export, export_to = "fleet.ts"))]
pub struct ConfirmTokenRequest {
    pub device_id: DeviceId,
    pub catalog_id: String,
}

/// Issued confirmation token (single-use, short-lived, bound to device+catalog).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts-codegen", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts-codegen", ts(export, export_to = "fleet.ts"))]
pub struct ConfirmTokenResponse {
    pub token: String,
    pub expires_at: String,
}

// ── File-search seam (reserved, not yet wired) ──────────────────────────────
// Reserved seam for future remote file-search; carried in a command payload +
// returned via the command result endpoint. Not yet wired to any catalog entry
// or handler.

/// Search backend a remote file-search request should use. Open/extensible —
/// new variants may be added as backends are built (Keyword ships first).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts-codegen", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts-codegen", ts(export, export_to = "fleet.ts"))]
#[serde(rename_all = "snake_case")]
pub enum SearchMode {
    Keyword,
    Semantic,
    Forensic,
}

/// Result predicates evaluated ON THE DEVICE, during the walk and *before* the
/// row cap.
///
/// This exists because the cap truncates, it does not rank: `fleet_search_walk`
/// returns the moment it reaches `FLEET_SEARCH_MAX_ROWS` in depth-first
/// traversal order. Filtering those rows in the console therefore filters an
/// arbitrary sample — a search for spreadsheets could return none while the
/// device holds hundreds, because the cap was spent on rows the operator was
/// about to discard. Pushing the predicate down makes the capped set 200
/// *relevant* rows.
///
/// Every field is `#[serde(default)]`: the whole struct is optional in a signed
/// payload, and an omitted predicate means "no constraint", never "match
/// nothing".
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts-codegen", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts-codegen", ts(export, export_to = "fleet.ts"))]
pub struct SearchPredicates {
    /// Lowercase extensions WITHOUT the leading dot (`["xlsx", "csv"]`).
    /// Empty ⇒ any extension.
    #[serde(default)]
    pub ext_in: Vec<String>,
    /// Inclusive size bounds in bytes.
    #[serde(default)]
    pub size_min: Option<u64>,
    #[serde(default)]
    pub size_max: Option<u64>,
    /// Inclusive mtime bounds, Unix seconds.
    #[serde(default)]
    pub modified_after: Option<u64>,
    #[serde(default)]
    pub modified_before: Option<u64>,
    /// Case-insensitive path substrings to skip (e.g. `node_modules`). Applied
    /// to the full path, and used to prune directory recursion where possible.
    #[serde(default)]
    pub path_exclude: Vec<String>,
}

/// Which rows survive the cap when more match than it allows. `TraversalOrder`
/// is the pre-predicate behaviour, kept so an explicit request can still get it;
/// `ModifiedDesc` is the default because "what changed most recently" is the
/// question an operator is nearly always actually asking.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts-codegen", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts-codegen", ts(export, export_to = "fleet.ts"))]
pub enum SearchRank {
    #[default]
    ModifiedDesc,
    SizeDesc,
    TraversalOrder,
}

/// Per-device signed `files.search` command payload. The server derives the
/// result limit and any continuation cursor; the console chooses query/scope.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts-codegen", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts-codegen", ts(export, export_to = "fleet.ts"))]
pub struct RemoteSearchRequest {
    pub terms: String,
    /// Roots to walk. Omitted/empty ⇒ the device uses a bounded default scope
    /// (the common user-profile dirs). `#[serde(default)]` so the payload can
    /// omit it and the JSON-Schema `required` stays `[terms, mode]`.
    #[serde(default)]
    pub scope: Vec<String>,
    pub mode: SearchMode,
    /// Device-side filters applied before the row cap. `#[serde(default)]` keeps
    /// the JSON-Schema `required` at `[terms, mode]`, so an older console that
    /// omits this is unaffected.
    #[serde(default)]
    pub predicates: SearchPredicates,
    #[serde(default)]
    pub rank: SearchRank,
    /// Maximum result rows the device may return. Fleet derives this from the
    /// organization setting before signing the command; callers cannot select
    /// a larger limit through the search request itself.
    #[serde(default = "default_remote_search_result_limit")]
    pub result_limit: usize,
    /// Opaque device snapshot from a prior page. Only Fleet may put this in a
    /// signed continuation command; an initial search must leave it absent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub snapshot_id: Option<String>,
    /// Zero for the initial page. Continuations must be a page boundary from
    /// the same signed query and snapshot.
    #[serde(default)]
    pub page_offset: usize,
}

fn default_remote_search_result_limit() -> usize {
    200
}

/// Cross-device file search — one result row. Wired to `FILES_SEARCH_CATALOG_ID`
/// and commander-pro's `fleet_file_search` handler; dispatched via
/// `routes::search`'s fan-out endpoint. Name/path/size/mtime metadata only —
/// never content (see `NON-GOALS.md`'s "aggregate scalars, not raw filenames"
/// boundary — that boundary is about PASSIVE telemetry; this is an explicit,
/// audited, admin-triggered pull, the same distinction `files.recent_downloads`
/// below draws).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts-codegen", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts-codegen", ts(export, export_to = "fleet.ts"))]
pub struct RemoteSearchResultRow {
    pub doc_id: String,
    pub path: String,
    pub name: String,
    pub ext: String,
    pub mtime: u64,
    pub size: u64,
    pub score: f32,
    pub match_kind: String,
    /// Compatibility field. Files search leaves this empty; Content search has a separate response.
    pub snippet: String,
}

/// Cross-device file search result, returned via the command result endpoint
/// (§3.4) / the search fan-out aggregation route.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts-codegen", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts-codegen", ts(export, export_to = "fleet.ts"))]
pub struct RemoteSearchResult {
    pub command_id: String,
    pub rows: Vec<RemoteSearchResultRow>,
    pub index_status: Option<Value>,
    /// The server-signed cap accepted by the device after applying local
    /// bounds. `None` denotes an agent that predates cap receipts.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub accepted_result_limit: Option<usize>,
    /// `true` only when further eligible rows existed beyond the accepted cap.
    /// This must not be inferred from `rows.len()`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cap_reached: Option<bool>,
    /// A bounded, short-lived device snapshot makes later signed pages stable
    /// even if the filesystem or index changes between check-ins.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub snapshot_id: Option<String>,
    #[serde(default)]
    pub page_offset: usize,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub snapshot_rows: Option<usize>,
    /// True when the snapshot itself stopped before every eligible result.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub snapshot_truncated: Option<bool>,
    /// Whether this device actually evaluated `RemoteSearchRequest::predicates`.
    ///
    /// Serde ignores unknown fields, so an agent older than the predicate
    /// contract accepts a filtered search and answers with UNFILTERED rows. The
    /// console would then render an arbitrary capped sample as though it were
    /// the filtered answer — a wrong result presented as a right one. Agents
    /// that honour predicates set this true; `#[serde(default)]` makes every
    /// older ack read false, so the console can say "this device ignored your
    /// filters" instead of quietly lying.
    ///
    /// False is also correct for a request that carried no predicates at all;
    /// the console only surfaces the warning when it actually sent some.
    #[serde(default)]
    pub predicates_applied: bool,
}

/// Catalog id for the cross-device file-search command (`ActionClass::Safe`).
/// The fleet-server fan-out endpoint and the agent use this constant so both
/// sides stay on the same literal.
pub const FILES_SEARCH_CATALOG_ID: &str = "files.search";

/// One entry in a device's Downloads folder, returned by the
/// `files.recent_downloads` command. Metadata only (name/path/size/mtime) —
/// same disclosure boundary as `RemoteSearchResultRow`: an explicit,
/// audited, admin-triggered listing, never passive/automatic collection.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts-codegen", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts-codegen", ts(export, export_to = "fleet.ts"))]
pub struct RecentDownloadEntry {
    pub name: String,
    pub path: String,
    pub size_bytes: u64,
    /// RFC3339 last-modified time.
    pub modified_at: String,
}

/// `files.recent_downloads` command result — newest-first, capped at a
/// device-side limit (see the handler).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts-codegen", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts-codegen", ts(export, export_to = "fleet.ts"))]
pub struct RecentDownloadsResult {
    pub entries: Vec<RecentDownloadEntry>,
}

/// Catalog id for the per-device recent-downloads listing command
/// (`ActionClass::Safe`). Same wiring contract as `FILES_SEARCH_CATALOG_ID`.
pub const FILES_RECENT_DOWNLOADS_CATALOG_ID: &str = "files.recent_downloads";

/// Catalog id for the bounded, on-demand endpoint triage snapshot.
pub const ENDPOINT_SECURITY_SNAPSHOT_CATALOG_ID: &str = "endpoint.security_snapshot";

/// Maximum rows returned for each security-snapshot domain. The endpoint must
/// stop collecting at this cap; the server re-validates it before persistence.
pub const SECURITY_SNAPSHOT_MAX_ROWS_PER_DOMAIN: usize = 200;
/// Maximum UTF-8 bytes accepted for the complete security-snapshot result.
pub const SECURITY_SNAPSHOT_MAX_RESULT_BYTES: usize = 256 * 1024;
/// Maximum UTF-8 bytes accepted for an individual snapshot text field.
pub const SECURITY_SNAPSHOT_MAX_TEXT_BYTES: usize = 1024;

/// Transport protocol for a listening socket. Snapshot v1 intentionally
/// excludes connection history and remote peers.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts-codegen", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts-codegen", ts(export, export_to = "fleet.ts"))]
#[serde(rename_all = "snake_case")]
pub enum SecuritySnapshotProtocol {
    Tcp,
    Udp,
}

/// One bounded process row from `endpoint.security_snapshot`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts-codegen", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts-codegen", ts(export, export_to = "fleet.ts"))]
#[serde(deny_unknown_fields)]
pub struct SecuritySnapshotProcess {
    pub pid: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent_pid: Option<u32>,
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
}

/// One bounded listening-port row from `endpoint.security_snapshot`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts-codegen", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts-codegen", ts(export, export_to = "fleet.ts"))]
#[serde(deny_unknown_fields)]
pub struct SecuritySnapshotListeningPort {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pid: Option<u32>,
    pub protocol: SecuritySnapshotProtocol,
    pub local_address: String,
    pub local_port: u16,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub process_name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub process_path: Option<String>,
}

/// One bounded Windows service row from `endpoint.security_snapshot`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts-codegen", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts-codegen", ts(export, export_to = "fleet.ts"))]
#[serde(deny_unknown_fields)]
pub struct SecuritySnapshotService {
    pub name: String,
    pub start_type: String,
    pub status: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
}

/// Typed result for `endpoint.security_snapshot`. Version 1 contains exactly
/// processes, listening ports, and services; it deliberately excludes files,
/// scheduled tasks, startup items, hashes, and connection history. `truncated`
/// is true whenever an endpoint reached a collection bound, so an incomplete
/// result must never be rendered as a full inventory.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts-codegen", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts-codegen", ts(export, export_to = "fleet.ts"))]
#[serde(deny_unknown_fields)]
pub struct SecuritySnapshotResult {
    pub processes: Vec<SecuritySnapshotProcess>,
    pub listening_ports: Vec<SecuritySnapshotListeningPort>,
    pub services: Vec<SecuritySnapshotService>,
    pub truncated: bool,
}

/// Validate the fixed, bounded v1 snapshot result before it crosses a process
/// or persistence boundary. This is shared by the endpoint and server.
pub fn validate_security_snapshot_result(
    result: &SecuritySnapshotResult,
) -> Result<(), &'static str> {
    if result.processes.len() > SECURITY_SNAPSHOT_MAX_ROWS_PER_DOMAIN
        || result.listening_ports.len() > SECURITY_SNAPSHOT_MAX_ROWS_PER_DOMAIN
        || result.services.len() > SECURITY_SNAPSHOT_MAX_ROWS_PER_DOMAIN
    {
        return Err("security snapshot row limit exceeded");
    }

    let text_is_valid =
        |text: &str| !text.is_empty() && text.len() <= SECURITY_SNAPSHOT_MAX_TEXT_BYTES;
    let optional_text_is_valid = |text: &Option<String>| text.as_deref().is_none_or(text_is_valid);

    if result
        .processes
        .iter()
        .any(|row| !text_is_valid(&row.name) || !optional_text_is_valid(&row.path))
    {
        return Err("security snapshot process field is invalid");
    }
    if result.listening_ports.iter().any(|row| {
        !text_is_valid(&row.local_address)
            || !optional_text_is_valid(&row.process_name)
            || !optional_text_is_valid(&row.process_path)
    }) {
        return Err("security snapshot listening-port field is invalid");
    }
    if result.services.iter().any(|row| {
        !text_is_valid(&row.name)
            || !text_is_valid(&row.start_type)
            || !text_is_valid(&row.status)
            || !optional_text_is_valid(&row.path)
    }) {
        return Err("security snapshot service field is invalid");
    }

    let bytes = serde_json::to_vec(result).map_err(|_| "security snapshot cannot serialize")?;
    if bytes.len() > SECURITY_SNAPSHOT_MAX_RESULT_BYTES {
        return Err("security snapshot byte limit exceeded");
    }
    Ok(())
}

/// `files.fetch_content` command payload. `path` must be echoed from a prior
/// `files.search`/`files.recent_downloads` result for the SAME device — never
/// admin-typed free text (closes off an arbitrary-path read/enumeration
/// primitive). `transfer_token` is minted server-side, injected into the
/// payload BEFORE the command is signed (so it travels under the same
/// signature as `path`, no second unsigned side-channel) — the admin never
/// supplies it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts-codegen", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts-codegen", ts(export, export_to = "fleet.ts"))]
pub struct FetchContentPayload {
    pub path: String,
    pub transfer_token: String,
}

/// Catalog id for the remote file-content-fetch command (`ActionClass::Safe`
/// — it mutates nothing on the device; sensitivity is handled out-of-band by
/// the server's Admin-role gate + `OrgSettings.file_content_fetch_enabled`
/// opt-in + full audit, the same "Safe = reversibility, not sensitivity"
/// split `files.search` already draws).
pub const FILES_FETCH_CONTENT_CATALOG_ID: &str = "files.fetch_content";

// ── File-operations catalog result types ─────────────────────────────────────
// Result shapes for the "file operations" fleet feature (files.list_dir / stat /
// hash / mkdir / rename / move / copy / recycle / delete_permanent / shred /
// write_content). commander-pro's `fleet_files` handlers build these; the
// console renders them. Every result carries at least `{ok, path}` (+ `detail`
// when `ok` is false); the reads (list_dir / stat / hash) add their own fields.
// `path` echoes the (server-disclosed) request path for correlation.
//
// write_content REUSES `FetchContentPayload` above ({path, transfer_token}) —
// the payload shape is identical; only the byte direction (console → device) is
// reversed.

/// One row of a `files.list_dir` result — metadata only, never content.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts-codegen", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts-codegen", ts(export, export_to = "fleet.ts"))]
pub struct FileEntry {
    pub name: String,
    pub path: String,
    pub is_dir: bool,
    pub size_bytes: u64,
    /// RFC3339 last-modified time, or `None` if unavailable.
    pub modified_at: Option<String>,
}

/// `files.list_dir` result — a bounded directory listing (see the handler's
/// entry cap). `entries` is empty when `ok` is false.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts-codegen", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts-codegen", ts(export, export_to = "fleet.ts"))]
pub struct ListDirResult {
    pub ok: bool,
    pub path: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
    pub entries: Vec<FileEntry>,
}

/// `files.stat` result — size / timestamps / attributes for one path.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts-codegen", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts-codegen", ts(export, export_to = "fleet.ts"))]
pub struct FileStatResult {
    pub ok: bool,
    pub path: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
    pub is_dir: bool,
    pub size_bytes: u64,
    /// RFC3339 last-modified time, or `None` if unavailable.
    pub modified_at: Option<String>,
    /// RFC3339 creation time, or `None` if the platform doesn't record it.
    pub created_at: Option<String>,
    /// Windows file-attribute bitmask (0 on non-Windows agents).
    pub attributes: u32,
}

/// `files.hash` result — a content digest (currently SHA-256 only).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts-codegen", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts-codegen", ts(export, export_to = "fleet.ts"))]
pub struct HashResult {
    pub ok: bool,
    pub path: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
    pub algo: String,
    pub hex: String,
    pub size_bytes: u64,
}

/// Result of a `files.*` MUTATION (mkdir / rename / move / copy / recycle /
/// delete_permanent / shred / write_content). `ok` is ALWAYS derived from a
/// post-op re-stat of the effect on the device — never hardcoded — so a
/// denied / locked / still-present target reports `ok:false` with `detail`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts-codegen", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts-codegen", ts(export, export_to = "fleet.ts"))]
pub struct FileOpResult {
    pub ok: bool,
    pub path: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
}

/// Aggregate productivity sample sent by an agent. Carries NO raw titles, URLs,
/// or keystrokes — only scalars + category scores (raw signals stay AES-GCM
/// encrypted on the device). `consent_version` is a legacy wire field kept for
/// compatibility. `disclosure_version` names the version of the on-device
/// privacy notice that was in force when the sample was collected, and is
/// stored with the sample as a record of that notice.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts-codegen", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts-codegen", ts(export, export_to = "fleet.ts"))]
pub struct ProductivitySample {
    pub window_start: String,
    pub window_end: String,
    pub active_seconds: i32,
    pub idle_seconds: i32,
    /// Aggregate category → score map, e.g. `{"productive": 0.8}`. Aggregate only.
    pub category_scores: Value,
    pub consent_version: i32,
    pub disclosure_version: i32,
}

/// Per-device productivity rollup for the admin dashboard.
// `Eq` is intentionally NOT derived: `category_totals` is a `serde_json::Value`
// (holds floats), which is `PartialEq` but not `Eq` — matching `ProductivitySample`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts-codegen", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts-codegen", ts(export, export_to = "fleet.ts"))]
pub struct DeviceProductivity {
    pub device_id: DeviceId,
    pub hostname: Option<String>,
    pub active_seconds: i64,
    pub idle_seconds: i64,
    pub sample_count: i64,
    pub last_window_end: Option<String>,
    /// Per-category weighted totals folded from each sample's `category_scores`
    /// (each score weighted by that sample's `active_seconds`), e.g.
    /// `{"productive": 135.0, "distracting": 20.0}`. Aggregate scalars only — no
    /// PII. Empty object when no samples carried category scores.
    pub category_totals: Value,
}

/// Admin-authored rule that maps an app/title to a category path and optional
/// display color. Validation belongs to the Fleet server; this is only the
/// shared wire shape used by the server and its console.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts-codegen", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts-codegen", ts(export, export_to = "fleet.ts"))]
pub struct ProductivityCategoryRule {
    pub name: Vec<String>,
    pub regex: String,
    pub ignore_case: bool,
    /// Empty means no display color has been set.
    pub color: String,
}

/// Fully resolved organization branding returned to the Fleet console. The
/// server supplies its defaults, so `display_name` and `accent_color` are
/// always present while `logo_url` remains optional.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts-codegen", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts-codegen", ts(export, export_to = "fleet.ts"))]
pub struct BrandingView {
    pub org_id: String,
    pub display_name: String,
    pub logo_url: Option<String>,
    pub accent_color: String,
}

/// Typed failure surface shared with the admin panel so the UI can branch on
/// the kind rather than parsing error strings.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts-codegen", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts-codegen", ts(export, export_to = "fleet.ts"))]
#[serde(rename_all = "snake_case")]
pub enum FleetError {
    NotFound,
    /// A config epoch (or command) was rejected as older than the current one.
    StaleEpoch,
    BadSignature,
    /// Malformed input (bad timestamps or negative counts).
    BadRequest,
    /// A uniqueness constraint was violated (duplicate version / idempotency key).
    Conflict,
    /// The request lacked valid credentials (401).
    Unauthorized,
    /// Valid credentials but insufficient privileges for this action (403).
    Forbidden,
    /// Too many failed attempts — temporarily locked out (login throttle).
    RateLimited,
    Internal,
}

/// One audit-log entry as returned to the admin panel. Shared so the server and
/// the panel agree on the shape (SSOT) — RFC 3339 `at`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts-codegen", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts-codegen", ts(export, export_to = "fleet.ts"))]
pub struct AuditEntry {
    pub actor: String,
    pub action: String,
    pub target: Option<String>,
    pub outcome: String,
    pub detail: Value,
    pub at: String,
}

/// Latest framework-authoritative Android status exposed to fleet operators.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts-codegen", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts-codegen", ts(export, export_to = "fleet.ts"))]
pub struct AndroidFleetStatus {
    pub framework_key_fingerprint: String,
    pub deadman_ladder_step: i32,
    pub authoritative_last_contact_age_seconds: i64,
    pub audit_ledger_count: i64,
    pub audit_ledger_head_hash: String,
    pub reported_at: String,
}

/// A device as shown in the admin panel's fleet view. `online` is computed by
/// the server from `last_seen` against a freshness window.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts-codegen", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts-codegen", ts(export, export_to = "fleet.ts"))]
pub struct DeviceSummary {
    /// Most recent app-reported Android posture, not an attestation.
    #[serde(default)]
    #[cfg_attr(feature = "ts-codegen", ts(optional = nullable))]
    pub android_posture: Option<String>,
    pub device_id: DeviceId,
    pub device_hash: String,
    /// Enrolled agent class (`wincommander`, `tuxcommander`, or `android`).
    /// Additive/defaulted so older cached API responses still deserialize.
    #[serde(default)]
    pub device_kind: String,
    pub hostname: Option<String>,
    pub os_version: Option<String>,
    pub agent_version: String,
    pub enrolled_at: String,
    pub last_seen_at: Option<String>,
    pub online: bool,
    /// Group this device is assigned to, if any (F4 device groups).
    #[serde(default)]
    pub group_id: Option<String>,
    /// Latest live resource sample (F-metrics), if the device has ever
    /// reported one. `None` for a device on an agent build predating this
    /// field, or one that simply hasn't checked in yet.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resources: Option<DeviceResourceSample>,
    /// Framework-authoritative Android fleet state from the latest check-in.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub android_fleet_status: Option<AndroidFleetStatus>,
}

/// A device group — a named bucket of devices within an org (F4). Membership is
/// 1:1 (a device is in at most one group) and stored separately from `devices`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts-codegen", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts-codegen", ts(export, export_to = "fleet.ts"))]
pub struct DeviceGroup {
    pub group_id: String,
    pub org_id: OrgId,
    pub name: String,
}

/// Create a device group (Admin+).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts-codegen", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts-codegen", ts(export, export_to = "fleet.ts"))]
pub struct CreateGroupRequest {
    pub name: String,
}

/// Assign (or, with `None`, clear) a device's group (Admin+).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts-codegen", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts-codegen", ts(export, export_to = "fleet.ts"))]
pub struct AssignGroupRequest {
    pub group_id: Option<String>,
}

/// Argus security-signal sample sent by an agent. Carries NO filenames, paths,
/// URLs, printer names, document names, or usernames — only kind + class +
/// magnitude + severity + a disclosure-notice version. `consent_version` is a
/// legacy wire field kept for compatibility (always `1`). `disclosure_version`
/// names the version of the on-device privacy notice in force when the signal
/// was collected; a version that differs from the server's is recorded with
/// the signal rather than refused.
/// kind ∈ {"dlp_exfil","tamper","print","removable_media"}.
/// class = sub-type label (e.g. "usb_large_transfer", "log_cleared").
/// magnitude = aggregate scalar (bytes / pages / count).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts-codegen", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts-codegen", ts(export, export_to = "fleet.ts"))]
pub struct ArgusSignal {
    pub window_start: String,
    pub window_end: String,
    /// High-level category: "dlp_exfil" | "dlp_content" | "tamper" | "print" | "removable_media" | "tripwire" | "access" | "session_assurance"
    pub kind: String,
    /// Sub-type label within the kind (no PII — e.g. "usb_large_transfer").
    pub class: String,
    /// Aggregate scalar for this window (bytes transferred, pages printed, count).
    pub magnitude: i64,
    /// "info" | "warn" | "critical"
    pub severity: String,
    pub consent_version: i32,
    pub disclosure_version: i32,
    /// Stable, device-minted idempotency key for a retried signal. Older
    /// agents omit it, in which case the server preserves legacy insertion.
    #[serde(default)]
    pub event_id: Option<String>,
}

/// Per-(kind) breakdown within a device's Argus rollup — a severity-aware,
/// unit-consistent bucket. Every signal in a bucket shares one `kind`, so their
/// `magnitude` is commensurable (bytes with bytes, pages with pages) — unlike
/// the flat `total_magnitude`, which mixes incommensurable units. Aggregate
/// scalars only — no filenames, paths, URLs, printer/document names, or
/// usernames (the Argus privacy invariant).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts-codegen", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts-codegen", ts(export, export_to = "fleet.ts"))]
pub struct ArgusKindBucket {
    /// High-level category: "dlp_exfil" | "dlp_content" | "tamper" | "print" | "removable_media" | "tripwire" | "access" | "session_assurance".
    pub kind: String,
    /// Single sub-type label shared by every signal in the bucket, or `None`
    /// when the kind spans multiple classes (mixed → collapse to kind level).
    pub class: Option<String>,
    /// Number of signal records in this bucket.
    pub count: i64,
    /// Sum of magnitude within this single-kind bucket (commensurable units).
    pub magnitude: i64,
    /// Highest severity seen, ordered info < warn < critical.
    pub max_severity: String,
}

/// Per-device Argus signal rollup for the admin dashboard.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts-codegen", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts-codegen", ts(export, export_to = "fleet.ts"))]
pub struct DeviceArgusSummary {
    pub device_id: DeviceId,
    pub hostname: Option<String>,
    /// Total number of signal records for this device in the window.
    pub signal_count: i64,
    /// Sum of magnitude across all signals. NOTE: mixes incommensurable units
    /// (bytes + pages + counts) — kept for back-compat; prefer `by_kind` and
    /// `risk_score` for a meaningful read.
    pub total_magnitude: i64,
    /// RFC 3339 timestamp of the most recent signal window end.
    pub last_window_end: Option<String>,
    /// Per-kind severity-aware breakdown (additive). Sorted by `kind`. Each
    /// bucket aggregates one commensurable signal family so magnitudes never mix.
    pub by_kind: Vec<ArgusKindBucket>,
    /// Normalised insider-risk score (additive). Severity-weighted signal
    /// volume, unit-independent — see `store::argus_risk_score` for the model.
    pub risk_score: i64,
}

/// Per-device Argus monitoring-coverage view for the admin (Feature B —
/// transparency). Tells the admin whether Argus is actually observing a device,
/// under which disclosure version, whether disclosure is in good standing (no
/// recent disclosure-mismatch ingest denial in the audit log), and which signal
/// kinds have been seen. Aggregate/opaque scalars only — no PII.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts-codegen", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts-codegen", ts(export, export_to = "fleet.ts"))]
pub struct DeviceArgusCoverage {
    pub device_id: DeviceId,
    pub hostname: Option<String>,
    /// True when ≥1 Argus signal was ingested for this device within the window.
    pub monitoring_active: bool,
    /// RFC 3339 window_end of the most recent ingested signal, else `None`.
    pub last_signal_at: Option<String>,
    /// Disclosure version of the most recent ingested signal, else `None`.
    /// (A mismatch is retained as disclosure evidence rather than rejected.)
    pub disclosure_version: Option<i32>,
    /// Distinct signal kinds observed for this device in the window, sorted asc.
    pub kinds_observed: Vec<String>,
    /// Number of signal records ingested for this device in the window.
    pub signal_count: i64,
    /// False when a disclosure-mismatch ingest denial was recorded for this
    /// device in the audit log within the window.
    pub disclosure_in_good_standing: bool,
    /// RFC 3339 timestamp of the most recent disclosure-mismatch denial, else `None`.
    pub last_disclosure_mismatch_at: Option<String>,
}

/// One raw Argus signal record in a device's drill-down window (Feature C). The
/// per-signal row behind the aggregated `DeviceArgusSummary` — still PII-free.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts-codegen", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts-codegen", ts(export, export_to = "fleet.ts"))]
pub struct ArgusSignalDetail {
    pub window_start: String,
    pub window_end: String,
    pub kind: String,
    pub class: String,
    pub magnitude: i64,
    pub severity: String,
    pub consent_version: i32,
    pub disclosure_version: i32,
}

/// Agent → server applied-posture report (F6/F7). The agent reports the config
/// epoch it currently holds + a hash of its applied settings, so the server can
/// compute drift (behind the latest epoch) and compliance. No PII.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts-codegen", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts-codegen", ts(export, export_to = "fleet.ts"))]
pub struct PostureReport {
    pub applied_epoch: i64,
    #[serde(default)]
    pub settings_hash: String,
    /// Optional PII-free map of `settings-dot-path → applied value` (booleans /
    /// scalars only — never names/paths/URLs). When present the server diffs it
    /// against the resolved epoch's desired config to surface PER-TOGGLE drift
    /// (P3). Absent (`null`) → drift is computed at epoch granularity only.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub toggle_states: Option<Value>,
    /// Whether the Privacy Shield is ACTUALLY running on the device right
    /// now, self-reported at posture time. Compared against the resolved
    /// `ShieldDesiredState` (a SEPARATE, non-epoch-versioned channel — see
    /// that type's doc) to raise real shield drift, independent of
    /// `applied_epoch`/`toggle_states`. `None` on any pre-shield-drift agent
    /// build, or when the agent has no shield status to report this cycle.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shield_running: Option<bool>,
}

/// Closed, media-free detector launch options observed from the running
/// process. Notification preferences are local policy, not native detector
/// options, and are intentionally absent from this evidence.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ShieldNativeOptions {
    /// Missing for older detectors; never infer an unreported active delay.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub look_away_delay_seconds: Option<u32>,
    pub check_gaze: bool,
    pub check_faces: bool,
    pub check_phone: bool,
    pub blur_gaze: bool,
    pub blur_faces: bool,
    pub blur_phone: bool,
    pub capture_on_device: bool,
    pub capture_on_multi_face: bool,
    /// Present only when the detector was launched in Fleet video-only mode.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fleet_video_only: Option<bool>,
    pub model_level: String,
    pub confidence: f64,
    pub overlay_opacity: u32,
    pub wake_delay_ms: u32,
    pub device_wake_multiplier: f64,
    pub multi_face_wake_multiplier: f64,
    pub buffer_frames: u32,
    pub capture_speed: u32,
}

impl ShieldNativeOptions {
    pub fn is_bounded(&self) -> bool {
        matches!(
            self.model_level.as_str(),
            "nano" | "small" | "medium" | "large"
        ) && self.confidence.is_finite()
            && (0.0..=1.0).contains(&self.confidence)
            && self.overlay_opacity <= 255
            && (1..=10_000).contains(&self.wake_delay_ms)
            && self.device_wake_multiplier.is_finite()
            && (1.0..=100.0).contains(&self.device_wake_multiplier)
            && self.multi_face_wake_multiplier.is_finite()
            && (1.0..=100.0).contains(&self.multi_face_wake_multiplier)
            && (1..=100).contains(&self.buffer_frames)
            && (1..=4).contains(&self.capture_speed)
            && self.look_away_delay_seconds.is_none_or(|value| value <= 300)
    }
}

/// Local WinCommander settings read during a command-bound Shield inspection.
/// These values may be absent on older devices and are never proof that a
/// running detector adopted them. Only `ShieldNativeOptions` describes the
/// observed process launch options.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ShieldStoredSettings {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub look_away_delay_seconds: Option<u32>,
    pub wake_delay_seconds: Option<u32>,
    pub device_wake_multiplier: Option<f64>,
    pub multi_face_wake_multiplier: Option<f64>,
    pub detection_buffer_frames: Option<u32>,
    pub gaze_detection_enabled: Option<bool>,
    pub anti_peeping_enabled: Option<bool>,
    pub camera_hunter_enabled: Option<bool>,
    pub look_away_notifications_enabled: Option<bool>,
    pub multiple_faces_notifications_enabled: Option<bool>,
    pub phone_notifications_enabled: Option<bool>,
    pub fleet_notification_limit: Option<u32>,
    pub fleet_notification_window_seconds: Option<u32>,
}

impl ShieldStoredSettings {
    pub fn is_bounded(&self) -> bool {
        self.look_away_delay_seconds.is_none_or(|value| value <= 300)
            && self.wake_delay_seconds
            .is_none_or(|value| (50..=1_500).contains(&value))
            && self
                .device_wake_multiplier
                .is_none_or(|value| value.is_finite() && (1.0..=20.0).contains(&value))
            && self
                .multi_face_wake_multiplier
                .is_none_or(|value| value.is_finite() && (1.0..=20.0).contains(&value))
            && self
                .detection_buffer_frames
                .is_none_or(|value| (1..=8).contains(&value))
            && self
                .fleet_notification_limit
                .is_none_or(|value| value <= 1_000)
            && self
                .fleet_notification_window_seconds
                .is_none_or(|value| (1..=86_400).contains(&value))
    }
}

/// One device-observed step in a signed Privacy Shield policy update. The
/// authenticated check-in identifies the device; an unrelated Start/Stop
/// command ID must never be attached to this epoch-bound record.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ShieldPolicyProgress {
    pub event_id: String,
    pub attempt_id: String,
    pub epoch_version: i64,
    pub epoch_signature_hash: String,
    pub resolution_revision: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub enrollment_generation: Option<String>,
    pub shield_revision: i64,
    pub stage: ShieldPolicyProgressStage,
    pub sampled_at: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason_code: Option<ShieldPolicyProgressReason>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ShieldPolicyProgressStage {
    Received,
    Pausing,
    Paused,
    SettingsApplied,
    Restarting,
    Verifying,
    Verified,
    Failed,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ShieldPolicyProgressReason {
    NativeStatusUnavailable,
    StopRejected,
    StopNotObserved,
    PolicyPreflightFailed,
    PolicyApplyFailed,
    IntentSuperseded,
    StartRejected,
    StartNotObserved,
    NativeOptionsUnavailable,
    NativeOptionsMismatch,
    StoredSettingsMismatch,
    TransportUnavailable,
}

// ── Clipboard Guard + Ink Receipt device reports (plan §4.4, §5.6) ───────
// Both types below ride `CheckinRequest` as a new batched `Vec<_>` field —
// `local_alerts: Vec<LocalAlertReport>` above is the batching precedent
// (`duress.rs:676`). `CheckinRequest`/`CheckinResponse` themselves are
// local to fleet-server's `routes/duress.rs`, not this crate: additive
// fields on that envelope are cheap, so the item types are the only piece
// that needs to live in the shared SSOT.
//
// Unlike `CheckinRequest`, EVERY type in this section carries
// `#[serde(deny_unknown_fields)]` — the strictness is deliberately scoped
// to these new report types, not inherited by the envelope. Neither type
// contains a `serde_json::Value` or any other free-text field; the in-tree
// anti-pattern both deliberately avoid is `LocalAlertReport::detail: Value`
// immediately above, which would let content leak through a field nobody
// reviews. `device_id` is deliberately ABSENT from both: it comes from the
// authenticated HMAC check-in identity (`duress.rs::authenticate_device_hmac`),
// never the request body — a body-supplied `device_id` would let a
// compromised agent attribute events to a different device.

/// One clipboard-guard rule match, reported by the agent as part of a
/// `CheckinRequest` batch (`clipboard_events: Vec<ClipboardEventReport>`,
/// plan §4.4).
///
/// `event_id`/`occurred_at` are `String` (RFC3339 for the latter), matching
/// this crate's universal id/timestamp idiom — see `ProductivitySample::
/// window_start` and `LocalAlertReport::occurred_at` above. `fleet-proto`
/// has ZERO `uuid`/`chrono` dependency, deliberately, to keep the
/// AV-scanned Free binary's dependency closure small (see the crate doc
/// comment); parsing/validating `event_id` as a UUID and `occurred_at` as
/// RFC3339 is the fleet-server ROUTE layer's job, not this type's.
///
/// `rule_id` is likewise a `String` — the wire form of a
/// `wincmd_clip_rules::RuleId` (see that type's own doc comment: "hand to a
/// `fleet-proto` `String`-typed wire field"). The route layer re-validates
/// it via `RuleId::new` before use; a malformed value is a `BadRequest`,
/// not a panic.
///
/// `severity`/`actions_attempted`/`actions_succeeded` are the closed enums
/// re-exported from `wincmd_clip_rules` above — never a `String` a caller
/// could set to an unrecognised value. `suppressed_count` is the
/// content-free cooldown metric from `wincmd_clip_rules::CooldownLedger::
/// should_emit`'s `Emit::Suppressed { count }`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
#[cfg_attr(feature = "ts-codegen", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts-codegen", ts(export, export_to = "fleet.ts"))]
pub struct ClipboardEventReport {
    /// Device-minted UUIDv7 — the idempotency key.
    pub event_id: String,
    /// RFC3339, agent clock.
    pub occurred_at: String,
    pub policy_version: i64,
    /// String form of a `wincmd_clip_rules::RuleId` — see the struct doc.
    pub rule_id: String,
    pub rule_revision: u32,
    pub severity: Severity,
    pub actions_attempted: Vec<Action>,
    pub actions_succeeded: Vec<Action>,
    pub suppressed_count: u32,
}

/// Closed set of printer classes an Ink Receipt ticket or receipt can name
/// (plan §5.4/§5.6). Plan §5.4 uses exactly `Pdf`/`SecurePhysical` as its
/// cross-class replay example — a `pdf` ticket must never be presentable
/// for `secure_physical` — which is why `printer_class` binds into
/// [`ticket_preimage`] below as well as appearing here on the receipt.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts-codegen", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts-codegen", ts(export, export_to = "fleet.ts"))]
#[serde(rename_all = "snake_case")]
pub enum PrinterClass {
    Pdf,
    SecurePhysical,
}

impl PrinterClass {
    /// The wire string this class binds into [`ticket_preimage`] under —
    /// `TicketSigningInput::printer_class` is a plain `&str` (see that
    /// type's doc for why), so a caller minting or verifying a ticket needs
    /// a single, non-hand-copied source for the string form of this enum.
    /// Mirrors `ActionClass::as_wire_str`'s KT rationale above: drive the
    /// mapping from serde's own `snake_case` representation so a future
    /// hand-written copy at a call site can't drift from what actually gets
    /// serialised.
    pub fn as_wire_str(self) -> &'static str {
        match self {
            PrinterClass::Pdf => "pdf",
            PrinterClass::SecurePhysical => "secure_physical",
        }
    }
}

/// Closed outcome of one Ink Receipt render/print attempt (plan §5.5/§5.6).
/// Mirrors the exact status set the renderer maps onto: `scrub_warning` /
/// `failed` / `cancelled` come from the metadata-scrubber outcome mapping
/// (§5.5), `failed_after_render` is the "writer failed after the watermark
/// was already applied" case that must never be reported as `completed`,
/// `blocked` is the online-path zero-rows-consumed replay/expiry outcome
/// (§5.4), and `duplicate_or_replay` is the offline-path ex-post duplicate
/// detection outcome (§5.4, D-9) — never silently merged or dropped.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts-codegen", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts-codegen", ts(export, export_to = "fleet.ts"))]
#[serde(rename_all = "snake_case")]
pub enum InkReceiptStatus {
    Completed,
    ScrubWarning,
    Failed,
    FailedAfterRender,
    Cancelled,
    Blocked,
    DuplicateOrReplay,
}

/// One Ink Receipt lifecycle report, batched onto `CheckinRequest` as
/// `ink_receipts: Vec<InkReceiptReport>` (plan §5.6). Same rules as
/// [`ClipboardEventReport`] above: `deny_unknown_fields` scoped to this
/// type only, no `Value`, no free-text field, `device_id` from the
/// authenticated identity rather than the body.
///
/// Fields are deliberately ONLY: `receipt_id`, `ticket_id`,
/// `printer_class`, `pages`, `status`, `policy_version`, `occurred_at`.
/// Specifically **NOT** present, and never to be added: document name,
/// file path, printer queue name, or OS user name — the whole point of the
/// controlled-PDF lane (plan §5) is that Fleet learns a page COUNT and an
/// OUTCOME, never what was printed or by whom on the machine.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
#[cfg_attr(feature = "ts-codegen", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts-codegen", ts(export, export_to = "fleet.ts"))]
pub struct InkReceiptReport {
    /// Device-minted UUID — the idempotency key.
    pub receipt_id: String,
    /// The `IR-<uuid-simple>` ticket id (D-5) this receipt completes.
    /// Treated as pseudonymous and encrypted at rest (D-8) — the route
    /// layer, not this type, owns that encryption and any format check.
    pub ticket_id: String,
    pub printer_class: PrinterClass,
    pub pages: u32,
    pub status: InkReceiptStatus,
    pub policy_version: i64,
    /// RFC3339, agent clock.
    pub occurred_at: String,
}

/// One local drive/volume's capacity, sampled by the agent's existing
/// `sysinfo`-backed local dashboard collector. Reused verbatim for the fleet
/// resource sample below — same shape, no PII (mount point / drive letter
/// only, never file contents or names).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts-codegen", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts-codegen", ts(export, export_to = "fleet.ts"))]
pub struct DiskMetric {
    pub name: String,
    pub total_gb: f64,
    pub free_gb: f64,
}

/// Agent → server live resource telemetry, folded into the SAME check-in
/// round-trip as `posture`/`productivity`/`argus`. Always sent — this is
/// aggregate device-health data, not user-activity data, treated the same as
/// `PostureReport`. Latest-snapshot-only: the server
/// overwrites the prior sample rather than accumulating history. No process
/// list, no filenames — aggregate scalars only.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts-codegen", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts-codegen", ts(export, export_to = "fleet.ts"))]
pub struct DeviceResourceSample {
    /// 0.0–100.0, whole-system CPU utilization.
    pub cpu_usage_pct: f32,
    pub ram_used_gb: f64,
    pub ram_total_gb: f64,
    pub disks: Vec<DiskMetric>,
    pub net_up_bytes_per_sec: f64,
    pub net_down_bytes_per_sec: f64,
    /// RFC3339, set by the agent at sample time (not the server's receipt time).
    pub sampled_at: String,
}

/// Per-device drift view (F7): how the device's applied epoch compares to the
/// org's latest published policy epoch.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts-codegen", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts-codegen", ts(export, export_to = "fleet.ts"))]
pub struct DeviceDrift {
    pub device_id: DeviceId,
    pub hostname: Option<String>,
    pub applied_epoch: i64,
    pub latest_epoch: i64,
    pub drifted: bool,
    pub last_reported: Option<String>,
}

/// Admin authority levels, ascending. The fleet server enforces a minimum role
/// per privileged action; the admin panel uses it to show/hide controls (UI is
/// not a security control — the server re-checks every request).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts-codegen", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts-codegen", ts(export, export_to = "fleet.ts"))]
#[serde(rename_all = "snake_case")]
pub enum AdminRole {
    Viewer,
    Operator,
    Admin,
    SuperAdmin,
}

/// Admin login credentials. Transport security (Tailscale/TLS) protects these.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts-codegen", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts-codegen", ts(export, export_to = "fleet.ts"))]
pub struct LoginRequest {
    pub email: String,
    pub password: String,
}

/// Issued session. `token` is an opaque bearer the panel sends as
/// `Authorization: Bearer <token>`; the server resolves it to the admin + role
/// (re-read from the DB) on every request.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts-codegen", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts-codegen", ts(export, export_to = "fleet.ts"))]
pub struct LoginResponse {
    pub token: String,
    pub role: AdminRole,
    pub expires_at: String,
}

/// Non-secret view of the authenticated admin (the panel's "who am I").
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts-codegen", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts-codegen", ts(export, export_to = "fleet.ts"))]
pub struct AdminView {
    pub email: String,
    pub role: AdminRole,
}

/// One admin account as listed by the admin-management UI. Carries `admin_id`
/// (needed to update/delete), unlike `AdminView` (the "who am I" shape).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts-codegen", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts-codegen", ts(export, export_to = "fleet.ts"))]
pub struct AdminAccount {
    pub admin_id: String,
    pub email: String,
    pub role: AdminRole,
}

/// Create a new admin (super_admin only). The password is hashed server-side
/// (argon2id) and never stored or echoed in plaintext.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts-codegen", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts-codegen", ts(export, export_to = "fleet.ts"))]
pub struct CreateAdminRequest {
    pub email: String,
    pub password: String,
    pub role: AdminRole,
}

/// Change an admin's role (super_admin only).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts-codegen", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts-codegen", ts(export, export_to = "fleet.ts"))]
pub struct UpdateAdminRoleRequest {
    pub role: AdminRole,
}

// ── Canonical signing preimages (SSOT) ──────────────────────────────────
// The fleet server signs with these; the agent (and Free's policy-apply path)
// rebuild the same bytes to verify. Object keys are sorted recursively so
// semantically-equal JSON always produces identical bytes regardless of map
// ordering (serde_json's order is NOT guaranteed across the workspace).

/// Preimage for a remote command. The agent rebuilds this from the
/// `SignedCommand` fields and verifies before executing.
///
/// **`command_id` param — pass `idempotency_key`, not the delivery UUID.**
/// Despite the parameter name (kept for wire/backward compatibility with the
/// existing preimage layout), every caller must pass the STABLE id the
/// signer actually signed over — `SignedCommand.idempotency_key` — never
/// `SignedCommand.command_id` (the server-assigned UUID, unknown at offline
/// signing time). This function's byte layout is otherwise unchanged.
pub fn canonical_command_bytes(
    command_id: &str,
    device_id: &str,
    catalog_id: &str,
    action_class: &str,
    payload: &Value,
    epoch_version: i64,
) -> Vec<u8> {
    let envelope = serde_json::json!({
        "command_id": command_id,
        "device_id": device_id,
        "catalog_id": catalog_id,
        "action_class": action_class,
        "payload": payload,
        "epoch_version": epoch_version,
    });
    let mut out = String::new();
    write_canonical(&envelope, &mut out);
    out.into_bytes()
}

/// All inputs that bind into an Ink Receipt ticket's signature (plan §5.4).
/// A typed struct, exactly like [`EpochSigningInput`] above — every call
/// site must construct this explicitly, so adding a new signed field later
/// is a compile error at every site rather than a silent omission from the
/// preimage. This is the same discipline `crypto.rs:118-121`
/// (fleet-server) records a real bug for under the old positional-argument
/// style; this typed-struct convention is the deliberate fix, applied here
/// too.
#[derive(Debug, Clone, Copy)]
pub struct TicketSigningInput<'a> {
    pub ticket_id: &'a str,
    pub org_id: &'a str,
    pub device_id: &'a str,
    pub printer_class: &'a str,
    pub policy_version: i64,
    pub issued_at_unix: i64,
    pub expires_at_unix: i64,
    pub nonce: &'a str,
}

/// The single function that owns the Ink Receipt ticket signing preimage.
/// The fleet server signs this at mint time (`POST
/// /v1/agents/ink-receipt/ticket`, plan §5.4); the endpoint's
/// `ink_receipt/tickets.rs` verifies before rendering — so this byte layout
/// is the SSOT both sides share, exactly like [`epoch_preimage`] and
/// [`policy_preimage`] above. All signers and verifiers must call this —
/// never assemble the bytes by hand.
///
/// Byte layout (stable): 8-byte big-endian `policy_version`, then
/// canonical JSON (via [`canonical_epoch_bytes`] / `write_canonical` —
/// never hand-rolled) of every field on [`TicketSigningInput`], object
/// keys recursively sorted.
///
/// **Security-critical bindings** (mirrors the rationale on
/// [`policy_preimage`] and `epoch_signing_envelope`):
///   - `policy_version` → a ticket cannot outlive the policy that
///     authorised it: a policy rollback/edit invalidates every ticket
///     minted under the superseded version (also the 8-byte prefix, same
///     anti-rollback shape as every other preimage in this crate).
///   - `org_id` → no cross-org replay: a ticket minted for org A cannot be
///     presented to org B's fleet server as valid.
///   - `device_id` → no cross-device replay: a ticket minted for device D1
///     cannot be redeemed by device D2 — the preimage would not match.
///   - `printer_class` → a `pdf` ticket cannot be presented for
///     `secure_physical`, or vice versa: the two lanes carry different
///     failure-stance policy (D-1), and this binding is what makes
///     cross-class substitution fail signature verification rather than
///     silently succeeding.
///   - `expires_at_unix` → bounded validity: the endpoint checks this
///     field's value against its own clock before accepting a ticket at
///     all (residual risk noted in plan §5.4: for the offline path this is
///     the DEVICE clock, not the server's ±300s check-in window).
///   - `nonce` → distinguishes otherwise-identical tickets (same org,
///     device, class, version, and validity window) so two such tickets
///     never collide on the same preimage/signature.
pub fn ticket_preimage(input: &TicketSigningInput<'_>) -> Vec<u8> {
    let envelope = serde_json::json!({
        "ticket_id": input.ticket_id,
        "org_id": input.org_id,
        "device_id": input.device_id,
        "printer_class": input.printer_class,
        "policy_version": input.policy_version,
        "issued_at_unix": input.issued_at_unix,
        "expires_at_unix": input.expires_at_unix,
        "nonce": input.nonce,
    });
    canonical_epoch_bytes(input.policy_version, &envelope)
}

/// Verify a base64 Ed25519 `signature` over `msg` against a base64 32-byte key.
/// Fail-closed: any decode/parse error returns false.
pub fn verify_signature_b64(public_key_b64: &str, msg: &[u8], signature_b64: &str) -> bool {
    let (Ok(key_bytes), Ok(sig_bytes)) = (B64.decode(public_key_b64), B64.decode(signature_b64))
    else {
        return false;
    };
    let Ok(key_arr): Result<[u8; 32], _> = key_bytes.as_slice().try_into() else {
        return false;
    };
    let Ok(sig_arr): Result<[u8; 64], _> = sig_bytes.as_slice().try_into() else {
        return false;
    };
    let Ok(vk) = VerifyingKey::from_bytes(&key_arr) else {
        return false;
    };
    !vk.is_weak() && vk.verify_strict(msg, &Signature::from_bytes(&sig_arr)).is_ok()
}

// KT: write_canonical is the ONLY place that produces signing bytes. Two
// invariants must hold:
//
//   (1) serde_json::to_string on a Value::String key or any scalar CANNOT fail
//       unless the `arbitrary_precision` feature is enabled (which would allow a
//       Value::Number to hold a non-finite float string). That feature is OFF in
//       this workspace and must stay OFF — see the boundary validations in
//       fleet-server push_config and in Free apply_admin_config_cmd, which reject
//       non-serializable config_json before reaching this function.
//
//   (2) The produced bytes must be deterministic for a given logical value — any
//       change here requires regenerating golden vectors AND a coordinated deploy
//       of all consumers (fleet-server + commander-free + any cached signatures).
//
// The debug_assert below documents (1): it fires in debug/test builds if
// arbitrary_precision is ever switched on and a non-finite Number sneaks through.
// In release builds the assert compiles away; the boundary validations upstream
// are the runtime guard.
pub(crate) fn write_canonical(v: &Value, out: &mut String) {
    match v {
        Value::Object(map) => {
            let mut keys: Vec<&String> = map.keys().collect();
            keys.sort();
            out.push('{');
            for (i, k) in keys.iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                // A String key always serializes; the debug_assert catches the
                // impossible case where arbitrary_precision breaks that guarantee.
                let key_json = serde_json::to_string(k)
                    .expect("string key serializes — arbitrary_precision must be OFF");
                debug_assert!(
                    !key_json.is_empty(),
                    "write_canonical: key serialization produced empty output"
                );
                out.push_str(&key_json);
                out.push(':');
                write_canonical(&map[*k], out);
            }
            out.push('}');
        }
        Value::Array(arr) => {
            out.push('[');
            for (i, e) in arr.iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                write_canonical(e, out);
            }
            out.push(']');
        }
        // Scalars (null / bool / number / string) always serialize unless
        // arbitrary_precision is ON and a non-finite Number was constructed.
        // Boundary validation upstream (push_config, apply_admin_config_cmd)
        // must reject such input before it reaches here. The .expect message
        // names the invariant so a future failure is self-explaining.
        scalar => out.push_str(
            &serde_json::to_string(scalar)
                .expect("scalar serializes — arbitrary_precision must be OFF; boundary validation must reject non-serializable input upstream"),
        ),
    }
}

/// Canonical JSON bytes used by detached signatures over protocol extensions.
/// This exposes the one existing encoder instead of allowing consumers to
/// duplicate a subtly different key-ordering implementation.
pub fn canonical_json_bytes(value: &Value) -> Vec<u8> {
    let mut canonical = String::new();
    write_canonical(value, &mut canonical);
    canonical.into_bytes()
}

#[cfg(test)]
mod tests {
    use super::*;
    use ed25519_dalek::{Signer, SigningKey};

    #[test]
    fn shield_native_options_are_closed_and_bounded() {
        let options = serde_json::json!({
            "checkGaze": true, "checkFaces": true, "checkPhone": true,
            "blurGaze": true, "blurFaces": false, "blurPhone": false,
            "captureOnDevice": false, "captureOnMultiFace": false,
            "modelLevel": "medium", "confidence": 0.5, "overlayOpacity": 200,
            "wakeDelayMs": 150, "deviceWakeMultiplier": 5.0,
            "multiFaceWakeMultiplier": 5.0, "bufferFrames": 2,
            "captureSpeed": 1,
        });
        let parsed: ShieldNativeOptions = serde_json::from_value(options.clone()).unwrap();
        assert!(parsed.is_bounded());
        assert_eq!(parsed.look_away_delay_seconds, None);
        let mut delayed = options.clone();
        delayed["lookAwayDelaySeconds"] = serde_json::json!(300);
        assert!(serde_json::from_value::<ShieldNativeOptions>(delayed.clone()).unwrap().is_bounded());
        delayed["lookAwayDelaySeconds"] = serde_json::json!(301);
        assert!(!serde_json::from_value::<ShieldNativeOptions>(delayed).unwrap().is_bounded());
        let mut with_extra = options.clone();
        with_extra["commandLine"] = Value::String("private path".into());
        assert!(serde_json::from_value::<ShieldNativeOptions>(with_extra).is_err());
        let mut with_missing = options.clone();
        with_missing.as_object_mut().unwrap().remove("blurGaze");
        assert!(serde_json::from_value::<ShieldNativeOptions>(with_missing).is_err());
        let mut with_invalid = options;
        with_invalid["confidence"] = serde_json::json!(9.0);
        assert!(!serde_json::from_value::<ShieldNativeOptions>(with_invalid)
            .unwrap()
            .is_bounded());
    }

    #[test]
    fn shield_inspection_is_safe_and_stored_settings_are_closed() {
        let stored = serde_json::json!({
            "wakeDelaySeconds": 150, "deviceWakeMultiplier": 5.0,
            "multiFaceWakeMultiplier": 5.0, "detectionBufferFrames": 2,
            "gazeDetectionEnabled": false, "antiPeepingEnabled": true,
            "cameraHunterEnabled": true, "lookAwayNotificationsEnabled": false,
            "multipleFacesNotificationsEnabled": true, "phoneNotificationsEnabled": true,
            "fleetNotificationLimit": 0, "fleetNotificationWindowSeconds": 60,
        });
        let parsed: ShieldStoredSettings = serde_json::from_value(stored.clone()).unwrap();
        assert!(parsed.is_bounded());
        assert_eq!(parsed.look_away_delay_seconds, None);
        let mut delayed = stored.clone();
        delayed["lookAwayDelaySeconds"] = serde_json::json!(0);
        assert!(serde_json::from_value::<ShieldStoredSettings>(delayed.clone()).unwrap().is_bounded());
        delayed["lookAwayDelaySeconds"] = serde_json::json!(301);
        assert!(!serde_json::from_value::<ShieldStoredSettings>(delayed).unwrap().is_bounded());
        let mut with_extra = stored.clone();
        with_extra["cameraName"] = Value::String("private device".into());
        assert!(serde_json::from_value::<ShieldStoredSettings>(with_extra).is_err());
        let mut invalid = stored;
        invalid["wakeDelaySeconds"] = serde_json::json!(1);
        assert!(!serde_json::from_value::<ShieldStoredSettings>(invalid)
            .unwrap()
            .is_bounded());
    }

    fn security_snapshot() -> SecuritySnapshotResult {
        SecuritySnapshotResult {
            processes: vec![SecuritySnapshotProcess {
                pid: 42,
                parent_pid: Some(1),
                name: "agent.exe".into(),
                path: Some(r"C:\\Program Files\\Agent\\agent.exe".into()),
            }],
            listening_ports: vec![SecuritySnapshotListeningPort {
                pid: Some(42),
                protocol: SecuritySnapshotProtocol::Tcp,
                local_address: "0.0.0.0".into(),
                local_port: 443,
                process_name: Some("agent.exe".into()),
                process_path: None,
            }],
            services: vec![SecuritySnapshotService {
                name: "AgentSvc".into(),
                start_type: "auto".into(),
                status: "running".into(),
                path: Some(r"C:\\Program Files\\Agent\\agent.exe".into()),
            }],
            truncated: false,
        }
    }

    #[test]
    fn security_snapshot_within_bounds_is_accepted() {
        validate_security_snapshot_result(&security_snapshot()).unwrap();
    }

    #[test]
    fn security_snapshot_rejects_rows_past_the_domain_cap() {
        let mut snapshot = security_snapshot();
        snapshot.processes = (0..=SECURITY_SNAPSHOT_MAX_ROWS_PER_DOMAIN)
            .map(|pid| SecuritySnapshotProcess {
                pid: pid as u32,
                parent_pid: None,
                name: "process.exe".into(),
                path: None,
            })
            .collect();
        assert_eq!(
            validate_security_snapshot_result(&snapshot),
            Err("security snapshot row limit exceeded")
        );
    }

    #[test]
    fn security_snapshot_rejects_unknown_wire_fields() {
        let raw = serde_json::json!({
            "processes": [],
            "listening_ports": [],
            "services": [],
            "truncated": false,
            "scheduled_tasks": []
        });
        assert!(serde_json::from_value::<SecuritySnapshotResult>(raw).is_err());
    }

    #[test]
    fn config_epoch_targeting_fields_default_for_legacy_json() {
        // A pre-targeting epoch (no target/lock fields) must still deserialize,
        // defaulting to an org-wide, unlocked, unmanaged epoch.
        let legacy = serde_json::json!({
            "org_id": "local", "version": 3,
            "config_json": { "a": 1 },
            "signature": "s", "signer_key": "k"
        });
        let back: ConfigEpoch = serde_json::from_value(legacy).unwrap();
        assert_eq!(back.target_kind, "org");
        assert_eq!(back.target_id, None);
        assert!(back.locked_paths.is_empty());
        assert!(!back.managed);
    }

    #[test]
    fn epoch_envelope_binds_target_and_locks_and_is_order_stable() {
        let cfg = serde_json::json!({ "telemetry": false });
        // Lock-path order must not change the signed bytes.
        let a = canonical_epoch_bytes(
            5,
            &epoch_signing_envelope(&cfg, &["b".into(), "a".into()], false, "group", Some("g1")),
        );
        let b = canonical_epoch_bytes(
            5,
            &epoch_signing_envelope(&cfg, &["a".into(), "b".into()], false, "group", Some("g1")),
        );
        assert_eq!(a, b);
        // A different target → different preimage (no cross-scope replay).
        let other = canonical_epoch_bytes(
            5,
            &epoch_signing_envelope(&cfg, &["a".into(), "b".into()], false, "device", Some("g1")),
        );
        assert_ne!(a, other);
        // Stripping a lock → different preimage (no silent downgrade).
        let unlocked = canonical_epoch_bytes(
            5,
            &epoch_signing_envelope(&cfg, &[], false, "group", Some("g1")),
        );
        assert_ne!(a, unlocked);
    }

    #[test]
    fn signature_verification_rejects_identity_key_forgery() {
        // Encoded identity public key and R=identity, S=0 verify arbitrary
        // messages under lax Ed25519 verification without a private key.
        let mut identity = [0u8; 32];
        identity[0] = 1;
        let mut forged = [0u8; 64];
        forged[0] = 1;
        assert!(!verify_signature_b64(
            &B64.encode(identity),
            b"arbitrary command",
            &B64.encode(forged)
        ));
    }

    #[test]
    fn epoch_sign_verify_round_trips_and_rejects_tampering() {
        let signing = SigningKey::from_bytes(&[9u8; 32]);
        let pubkey_b64 = B64.encode(signing.verifying_key().to_bytes());
        let config = serde_json::json!({ "telemetry": false, "a": [1, 2] });

        let msg = canonical_epoch_bytes(4, &config);
        let sig_b64 = B64.encode(signing.sign(&msg).to_bytes());
        assert!(verify_signature_b64(&pubkey_b64, &msg, &sig_b64));

        // Tampered version → different preimage → rejected.
        let wrong = canonical_epoch_bytes(5, &config);
        assert!(!verify_signature_b64(&pubkey_b64, &wrong, &sig_b64));
    }

    #[test]
    fn canonical_epoch_bytes_are_key_order_independent() {
        let a = canonical_epoch_bytes(1, &serde_json::json!({ "a": 1, "b": 2 }));
        let b = canonical_epoch_bytes(1, &serde_json::json!({ "b": 2, "a": 1 }));
        assert_eq!(a, b);
    }

    #[test]
    fn action_class_as_wire_str_matches_serde_snake_case() {
        // as_wire_str MUST stay in sync with the serde representation used in
        // canonical_command_bytes. Verify the mapping is identical.
        assert_eq!(ActionClass::Safe.as_wire_str(), "safe");
        assert_eq!(ActionClass::Destructive.as_wire_str(), "destructive");
        assert_eq!(ActionClass::Irreversible.as_wire_str(), "irreversible");
        // Also confirm serde gives the same strings (double-check the invariant).
        for (v, s) in [
            (ActionClass::Safe, "safe"),
            (ActionClass::Destructive, "destructive"),
            (ActionClass::Irreversible, "irreversible"),
        ] {
            let j = serde_json::to_string(&v).unwrap();
            assert_eq!(j, format!("\"{s}\""));
        }
    }

    // ── FROZEN GOLDEN VECTORS ─────────────────────────────────────────────────
    // These tests pin the EXACT bytes produced by the signing preimage functions.
    // They MUST fail if anyone changes:
    //   - field order in the envelope JSON
    //   - the version prefix (big-endian i64)
    //   - number/boolean formatting
    //   - the action-class wire string mapping
    //   - the sorting/dedup logic for locked_paths
    //
    // To regenerate: comment out the assert_eq!, run the test, read the "left:"
    // value from the failure output, paste it back. Document the change in a commit
    // message explaining WHY the bytes changed (it requires a coordinated deploy of
    // both repos plus re-signing any outstanding epochs).
    //
    // Inputs used:
    //   Epoch: version=7, config={"telemetry":false}, locked_paths=["b","a"],
    //          managed=true, target_kind="device", target_id=Some("dev-1")
    //   Command: command_id="cmd-abc", device_id="dev-xyz", catalog_id="status.read",
    //            action_class=Safe, payload={}, epoch_version=3

    #[test]
    fn golden_epoch_preimage() {
        let cfg = serde_json::json!({ "telemetry": false });
        let input = EpochSigningInput {
            version: 7,
            config: &cfg,
            // Paths supplied out-of-order; epoch_preimage must sort them.
            locked_paths: &["b".to_string(), "a".to_string()],
            managed: true,
            target_kind: "device",
            target_id: Some("dev-1"),
        };
        let bytes = epoch_preimage(&input);
        // FROZEN golden vector — computed on 2026-06-24.
        // Byte layout: [0,0,0,0,0,0,0,7] ++ canonical JSON of the envelope.
        // Envelope (keys sorted alphabetically):
        //   {"config":{"telemetry":false},"locked_paths":["a","b"],
        //    "managed":true,"target_id":"dev-1","target_kind":"device"}
        // To regenerate: remove the assert, run the test with `-- --nocapture`,
        // read the printed hex, and paste it back. Any change requires a
        // coordinated deploy of both repos and re-signing all outstanding epochs.
        let hex: String = bytes.iter().map(|b| format!("{b:02x}")).collect();
        assert_eq!(
            hex,
            "00000000000000077b22636f6e666967223a7b2274656c656d65747279223a66616c73657d2c226c6f636b65645f7061746873223a5b2261222c2262225d2c226d616e61676564223a747275652c227461726765745f6964223a226465762d31222c227461726765745f6b696e64223a22646576696365227d"
        );
    }

    // ── golden_ticket_preimage: the Ink Receipt ticket-signing preimage ────
    // Same discipline as golden_epoch_preimage above — pins the EXACT bytes
    // `ticket_preimage` produces. Any change here requires a coordinated
    // deploy of fleet-server's mint route AND every ticket-verifying
    // endpoint (`ink_receipt/tickets.rs`), plus re-signing/re-minting any
    // outstanding tickets, so it must never drift silently.

    /// Fixed inputs shared by the golden vector and the three
    /// cross-field-binding tests below.
    fn ticket_input() -> TicketSigningInput<'static> {
        TicketSigningInput {
            ticket_id: "IR-0123456789abcdef0123456789abcdef",
            org_id: "org-test",
            device_id: "dev-abc",
            printer_class: "pdf",
            policy_version: 5,
            issued_at_unix: 1_755_000_000,
            expires_at_unix: 1_755_003_600,
            nonce: "nonce-abc123",
        }
    }

    #[test]
    fn golden_ticket_preimage() {
        // Inputs (documented for regeneration): see `ticket_input()` above —
        //   ticket_id="IR-0123456789abcdef0123456789abcdef", org_id="org-test",
        //   device_id="dev-abc", printer_class="pdf", policy_version=5,
        //   issued_at_unix=1755000000, expires_at_unix=1755003600,
        //   nonce="nonce-abc123"
        //
        // Byte layout: [0,0,0,0,0,0,0,5] ++ canonical JSON of the envelope
        // (keys sorted alphabetically):
        //   {"device_id":"dev-abc","expires_at_unix":1755003600,
        //    "issued_at_unix":1755000000,"nonce":"nonce-abc123",
        //    "org_id":"org-test","policy_version":5,"printer_class":"pdf",
        //    "ticket_id":"IR-0123456789abcdef0123456789abcdef"}
        //
        // FROZEN golden vector — computed on 2026-08-17.
        // To regenerate: comment out the assert_eq!, run
        //   cargo test -p fleet-proto golden_ticket_preimage -- --nocapture
        // read the printed hex from the failure, paste it back, and commit
        // with a message explaining WHY the bytes changed (requires a
        // coordinated deploy of both repos plus re-minting outstanding
        // tickets).
        let bytes = ticket_preimage(&ticket_input());
        let hex: String = bytes.iter().map(|b| format!("{b:02x}")).collect();
        assert_eq!(
            hex,
            "00000000000000057b226465766963655f6964223a226465762d616263222c22657870697265735f61745f756e6978223a313735353030333630302c226973737565645f61745f756e6978223a313735353030303030302c226e6f6e6365223a226e6f6e63652d616263313233222c226f72675f6964223a226f72672d74657374222c22706f6c6963795f76657273696f6e223a352c227072696e7465725f636c617373223a22706466222c227469636b65745f6964223a2249522d3031323334353637383961626364656630313233343536373839616263646566227d"
        );
    }

    #[test]
    fn ticket_preimage_changes_with_printer_class() {
        // Proves the cross-class binding is real (plan §5.4's example): a
        // `pdf` ticket's preimage must differ from an otherwise-identical
        // `secure_physical` ticket's, so one can never be substituted for
        // the other at verification time.
        let base = ticket_input();
        let mut other = base;
        other.printer_class = "secure_physical";
        assert_ne!(
            ticket_preimage(&base),
            ticket_preimage(&other),
            "printer_class must bind into the preimage"
        );
    }

    #[test]
    fn golden_canonical_command_bytes() {
        let payload = serde_json::json!({});
        let bytes = canonical_command_bytes(
            "cmd-abc",
            "dev-xyz",
            "status.read",
            ActionClass::Safe.as_wire_str(),
            &payload,
            3,
        );
        // FROZEN golden vector — computed on 2026-06-24.
        // Envelope (keys sorted alphabetically):
        //   {"action_class":"safe","catalog_id":"status.read","command_id":"cmd-abc",
        //    "device_id":"dev-xyz","epoch_version":3,"payload":{}}
        // To regenerate: see golden_epoch_preimage comment above.
        let hex: String = bytes.iter().map(|b| format!("{b:02x}")).collect();
        assert_eq!(
            hex,
            "7b22616374696f6e5f636c617373223a2273616665222c22636174616c6f675f6964223a227374617475732e72656164222c22636f6d6d616e645f6964223a22636d642d616263222c226465766963655f6964223a226465762d78797a222c2265706f63685f76657273696f6e223a332c227061796c6f6164223a7b7d7d"
        );
    }

    #[test]
    fn golden_set_posture_policy_command_bytes() {
        let payload = serde_json::json!({
            "posture_epoch": 3,
            "cut_camera": false,
            "cut_mic": false,
            "cut_gps": true,
            "cut_sim": false,
            "reboot_timeout_ms": 900000,
        });
        let bytes = canonical_command_bytes(
            "posture-policy-3",
            "android-dev-1",
            "set_posture_policy",
            ActionClass::Safe.as_wire_str(),
            &payload,
            12,
        );
        let hex: String = bytes.iter().map(|b| format!("{b:02x}")).collect();
        assert_eq!(
            hex,
            "7b22616374696f6e5f636c617373223a2273616665222c22636174616c6f675f6964223a227365745f706f73747572655f706f6c696379222c22636f6d6d616e645f6964223a22706f73747572652d706f6c6963792d33222c226465766963655f6964223a22616e64726f69642d6465762d31222c2265706f63685f76657273696f6e223a31322c227061796c6f6164223a7b226375745f63616d657261223a66616c73652c226375745f677073223a747275652c226375745f6d6963223a66616c73652c226375745f73696d223a66616c73652c22706f73747572655f65706f6368223a332c227265626f6f745f74696d656f75745f6d73223a3930303030307d7d"
        );
    }

    // ── PKM-1 policy_preimage tests ───────────────────────────────────────────

    /// Helper: build the two intents used by the policy_preimage tests.
    fn test_intents() -> Vec<PolicyIntent> {
        vec![
            PolicyIntent {
                key: "privacy.telemetry".to_string(),
                value: serde_json::json!(false),
                mode: "hard-lock".to_string(),
                ttl_secs: None,
            },
            PolicyIntent {
                key: "fleet.enabled".to_string(),
                value: serde_json::json!(true),
                mode: "heal".to_string(),
                ttl_secs: Some(3600),
            },
        ]
    }

    #[test]
    fn policy_preimage_is_order_independent() {
        // Supplying the same intents in reverse order must produce the same bytes
        // (policy_preimage sorts by key ascending before hashing).
        let mut reversed = test_intents();
        reversed.reverse();
        assert_ne!(
            test_intents()[0].key,
            reversed[0].key,
            "precondition: order must differ"
        );

        let a = policy_preimage(1, "org-a", "dev-1", &test_intents());
        let b = policy_preimage(1, "org-a", "dev-1", &reversed);
        assert_eq!(
            a, b,
            "policy_preimage must be order-independent over intent ordering"
        );
    }

    #[test]
    fn policy_preimage_changes_with_binding_fields() {
        let intents = test_intents();
        let base = policy_preimage(1, "org-a", "dev-1", &intents);

        // Different version → different preimage (anti-rollback).
        let diff_ver = policy_preimage(2, "org-a", "dev-1", &intents);
        assert_ne!(base, diff_ver, "version change must change preimage");

        // Different org_id → different preimage (cross-org replay prevention).
        let diff_org = policy_preimage(1, "org-b", "dev-1", &intents);
        assert_ne!(base, diff_org, "org_id change must change preimage");

        // Different device_id → different preimage (cross-device replay prevention).
        let diff_dev = policy_preimage(1, "org-a", "dev-2", &intents);
        assert_ne!(base, diff_dev, "device_id change must change preimage");
    }

    #[test]
    fn golden_policy_preimage() {
        // Inputs (documented for regeneration):
        //   version=5, org_id="org-test", device_id="dev-abc"
        //   intents (supplied out-of-order; policy_preimage sorts by key):
        //     { key="privacy.telemetry", value=false,  mode="hard-lock", ttl_secs=None  }
        //     { key="fleet.enabled",     value=true,   mode="heal",      ttl_secs=3600  }
        //
        // Sorted key order: "fleet.enabled" < "privacy.telemetry"
        //
        // Byte layout: [0,0,0,0,0,0,0,5] ++ canonical JSON of:
        //   {"device_id":"dev-abc","intents":[
        //     {"key":"fleet.enabled","mode":"heal","ttl_secs":3600,"value":true},
        //     {"key":"privacy.telemetry","mode":"hard-lock","value":false}
        //   ],"org_id":"org-test","version":5}
        //
        // FROZEN golden vector — computed on 2026-06-24.
        // To regenerate: comment out the assert_eq!, run
        //   cargo test -p wincmd-shared golden_policy_preimage -- --nocapture
        // read the printed hex from the failure, paste it back, and commit with
        // a message explaining WHY the bytes changed (requires coordinated deploy).
        let intents = vec![
            // supplied out-of-order intentionally — sort must fix it.
            PolicyIntent {
                key: "privacy.telemetry".to_string(),
                value: serde_json::json!(false),
                mode: "hard-lock".to_string(),
                ttl_secs: None,
            },
            PolicyIntent {
                key: "fleet.enabled".to_string(),
                value: serde_json::json!(true),
                mode: "heal".to_string(),
                ttl_secs: Some(3600),
            },
        ];
        let bytes = policy_preimage(5, "org-test", "dev-abc", &intents);
        let hex: String = bytes.iter().map(|b| format!("{b:02x}")).collect();
        assert_eq!(
            hex,
            "00000000000000057b226465766963655f6964223a226465762d616263222c22696e74656e7473223a5b7b226b6579223a22666c6565742e656e61626c6564222c226d6f6465223a226865616c222c2274746c5f73656373223a333630302c2276616c7565223a747275657d2c7b226b6579223a22707269766163792e74656c656d65747279222c226d6f6465223a22686172642d6c6f636b222c2276616c7565223a66616c73657d5d2c226f72675f6964223a226f72672d74657374222c2276657273696f6e223a357d"
        );
    }

    #[test]
    fn device_summary_device_kind_is_additive_and_defaulted() {
        let legacy = serde_json::json!({
            "device_id": "dev-1",
            "device_hash": "hash-1",
            "hostname": null,
            "os_version": null,
            "agent_version": "1.0.0",
            "enrolled_at": "2026-08-13T00:00:00Z",
            "last_seen_at": null,
            "online": false,
            "group_id": null
        });
        let summary: DeviceSummary = serde_json::from_value(legacy).unwrap();
        assert_eq!(summary.device_kind, "");

        let mut current = serde_json::to_value(summary).unwrap();
        current["device_kind"] = serde_json::json!("android");
        let summary: DeviceSummary = serde_json::from_value(current).unwrap();
        assert_eq!(summary.device_kind, "android");
    }

    // ── Content-free type-layer tests (plan §8 layer 1) ──────────────────
    // `ClipboardEventReport`/`InkReceiptReport` must (a) actually reject an
    // unknown field at deserialize time — `#[serde(deny_unknown_fields)]`
    // written on the struct is a promise, not a guarantee, until a test
    // exercises it — and (b) have a CLOSED, exhaustively-enumerated field
    // set, so a future PR that quietly adds a free-text field (a `note:
    // String`, say) has to edit the enumeration below, making that addition
    // a deliberate, reviewable diff rather than a silent one. This is the
    // practical, runtime-checkable proxy for "no field capable of carrying
    // free text": the type system already rules out `serde_json::Value`
    // (neither type imports it), and this test rules out an undocumented
    // field appearing at all.

    fn clipboard_event_report_sample() -> ClipboardEventReport {
        ClipboardEventReport {
            event_id: "018f2f3a-0000-7000-8000-000000000000".to_string(),
            occurred_at: "2026-08-17T00:00:00Z".to_string(),
            policy_version: 1,
            rule_id: "0e8f1a2b3c4d5e6f7a8b9c0d1e2f3a4b".to_string(),
            rule_revision: 1,
            severity: Severity::Warn,
            actions_attempted: vec![Action::ClearClipboard],
            actions_succeeded: vec![Action::ClearClipboard],
            suppressed_count: 0,
        }
    }

    fn ink_receipt_report_sample() -> InkReceiptReport {
        InkReceiptReport {
            receipt_id: "018f2f3a-0000-7000-8000-000000000001".to_string(),
            ticket_id: "IR-0123456789abcdef0123456789abcdef".to_string(),
            printer_class: PrinterClass::Pdf,
            pages: 3,
            status: InkReceiptStatus::Completed,
            policy_version: 1,
            occurred_at: "2026-08-17T00:00:00Z".to_string(),
        }
    }

    #[test]
    fn clipboard_event_report_rejects_unknown_fields() {
        let mut raw = serde_json::to_value(clipboard_event_report_sample()).unwrap();
        raw.as_object_mut().unwrap().insert(
            "matched_text".to_string(),
            serde_json::json!("whatever was on the clipboard"),
        );
        assert!(
            serde_json::from_value::<ClipboardEventReport>(raw).is_err(),
            "deny_unknown_fields must reject an unrecognised key"
        );
    }

    #[test]
    fn ink_receipt_report_rejects_unknown_fields() {
        let mut raw = serde_json::to_value(ink_receipt_report_sample()).unwrap();
        raw.as_object_mut().unwrap().insert(
            "document_name".to_string(),
            serde_json::json!("Q3-layoffs-draft.docx"),
        );
        assert!(
            serde_json::from_value::<InkReceiptReport>(raw).is_err(),
            "deny_unknown_fields must reject an unrecognised key"
        );
    }

    #[test]
    fn clipboard_event_report_field_set_is_closed() {
        let value = serde_json::to_value(clipboard_event_report_sample()).unwrap();
        let mut keys: Vec<&str> = value
            .as_object()
            .unwrap()
            .keys()
            .map(|k| k.as_str())
            .collect();
        keys.sort_unstable();
        assert_eq!(
            keys,
            vec![
                "actions_attempted",
                "actions_succeeded",
                "event_id",
                "occurred_at",
                "policy_version",
                "rule_id",
                "rule_revision",
                "severity",
                "suppressed_count",
            ],
            "adding a field here (e.g. free-form text) must be a deliberate edit to this test"
        );
    }

    #[test]
    fn ink_receipt_report_field_set_is_closed() {
        let value = serde_json::to_value(ink_receipt_report_sample()).unwrap();
        let mut keys: Vec<&str> = value
            .as_object()
            .unwrap()
            .keys()
            .map(|k| k.as_str())
            .collect();
        keys.sort_unstable();
        assert_eq!(
            keys,
            vec![
                "occurred_at",
                "pages",
                "policy_version",
                "printer_class",
                "receipt_id",
                "status",
                "ticket_id",
            ],
            "adding a field here (e.g. document name / file path) must be a deliberate edit to this test"
        );
    }

    #[test]
    fn action_outcome_signature_binds_canonical_record_and_device() {
        use ed25519_dalek::{Signer, SigningKey};
        let signing_key = SigningKey::from_bytes(&[17; 32]);
        let mut outcome = ActionOutcome {
            version: 1,
            receipt_id: "11111111-1111-1111-1111-111111111111".into(),
            device_id: DeviceId("device-one".into()),
            sequence: 1,
            previous_hash: None,
            command_id: Some("command-one".into()),
            catalog_id: "device.lock".into(),
            action_class: ActionClass::Irreversible,
            outcome: ActionOutcomeState::Pass,
            failure_stage: None,
            observed_at: "2026-08-19T00:00:00Z".into(),
            result_digest: serde_json::json!({"status":"completed"}),
            record_hash: String::new(),
            signature: String::new(),
        };
        outcome.record_hash = action_outcome_hash(&outcome);
        let hash = outcomes::hex_to_32_bytes(&outcome.record_hash).unwrap();
        outcome.signature = B64.encode(signing_key.sign(&hash).to_bytes());
        let public_key = B64.encode(signing_key.verifying_key().to_bytes());
        assert!(verify_action_outcome(&outcome, &public_key));

        let wrong_key = B64.encode(SigningKey::from_bytes(&[18; 32]).verifying_key().to_bytes());
        assert!(!verify_action_outcome(&outcome, &wrong_key));
        outcome.device_id = DeviceId("device-two".into());
        assert!(!verify_action_outcome(&outcome, &public_key));
        outcome.device_id = DeviceId("device-one".into());
        outcome.failure_stage = Some(CommandFailureStage::Execute);
        assert!(
            !verify_action_outcome(&outcome, &public_key),
            "the signed evidence must bind the failure stage as well as the outcome"
        );
    }

    #[test]
    fn recovery_checkpoint_binds_the_exact_continuity_cursor() {
        use ed25519_dalek::{Signer, SigningKey};

        let signing_key = SigningKey::from_bytes(&[19; 32]);
        let public_key = B64.encode(signing_key.verifying_key().to_bytes());
        let mut checkpoint = ActionOutcomeRecoveryCheckpoint {
            checkpoint_id: "22222222-2222-2222-2222-222222222222".into(),
            org_id: OrgId("org-one".into()),
            device_id: DeviceId("device-one".into()),
            next_sequence: 8,
            previous_hash: Some("abc123".into()),
            issued_at: "2026-08-29T00:00:00Z".into(),
            signature: String::new(),
            signer_key: public_key.clone(),
        };
        checkpoint.signature = B64.encode(
            signing_key
                .sign(&action_outcome_recovery_checkpoint_preimage(&checkpoint))
                .to_bytes(),
        );
        assert!(verify_action_outcome_recovery_checkpoint(
            &checkpoint,
            &public_key
        ));

        checkpoint.next_sequence = 9;
        assert!(
            !verify_action_outcome_recovery_checkpoint(&checkpoint, &public_key),
            "a recovery record must not be movable to another chain position"
        );
    }

    #[test]
    fn android_action_class_vectors_are_canonical() {
        let fixture: Value = serde_json::from_str(include_str!(
            "../tests/fixtures/android-action-class-v1.json"
        ))
        .expect("Android action-class fixture must be valid JSON");
        assert_eq!(fixture["version"], 1);
        let fixture_rows: Vec<(String, String)> = fixture["commands"]
            .as_array()
            .expect("commands must be an array")
            .iter()
            .map(|row| {
                (
                    row["catalog_id"]
                        .as_str()
                        .expect("catalog_id must be a string")
                        .to_owned(),
                    row["action_class"]
                        .as_str()
                        .expect("action_class must be a string")
                        .to_owned(),
                )
            })
            .collect();
        let canonical_rows: Vec<(String, String)> = DURESS_ACTION_CLASS_VECTORS
            .iter()
            .map(|(id, class)| ((*id).to_owned(), class.as_wire_str().to_owned()))
            .collect();
        assert_eq!(fixture_rows, canonical_rows);
        assert_eq!(
            DURESS_ACTION_CLASS_VECTORS
                .iter()
                .map(|(id, _)| *id)
                .collect::<Vec<_>>(),
            DURESS_CATALOG_IDS,
            "every Android/operator vector must remain operator-key routed"
        );
    }
}
