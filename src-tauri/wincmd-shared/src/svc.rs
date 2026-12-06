// SPDX-License-Identifier: AGPL-3.0-or-later
//! UI ↔ SYSTEM-service RPC namespace (`svc.*`).
//!
//! This module defines the shared contract between the desktop UI (Tauri /
//! commander-free) and the Windows system service (`commander-svc`).  Both
//! peers communicate over a **separate** named pipe ([`SVC_PIPE_NAME`]) using
//! the same length-prefixed JSON framing and [`crate::Envelope`] types already
//! defined in `lib.rs`; only the pipe name and the feature-id namespace differ.
//!
//! ## Protocol overview
//!
//! 1. The UI dials `SVC_PIPE_NAME` and sends an `Envelope::Hello` containing
//!    [`SVC_PROTOCOL_VERSION`] and a fresh random session token.
//! 2. The service echoes a `Hello` ack and begins accepting `Envelope::Request`
//!    frames; responses come back as `Envelope::Response` / `Envelope::Error`.
//! 3. All frames after the handshake are wrapped in `Envelope::Signed` using
//!    the session token as the HMAC key (same `sign` / `verify_and_unwrap`
//!    helpers from `lib.rs`).
//!
//! ## Feature-id (`svc.*`) namespace
//!
//! Every `Request::feature_id` in this namespace is prefixed `svc.`.  The
//! service enforces a capability-class split on the peer identity.  There are
//! **five** classes, with distinct peer requirements:
//!
//! - **[`CapabilityClass::ReadOnly`]** — queries and status checks that carry
//!   no privilege risk.  The service allows these from any authenticated peer
//!   (interactive user session or restricted helper).
//! - **[`CapabilityClass::UserScoped`]** — state owned by, or actions bound to,
//!   the Windows SID captured from the pipe token (personal preferences, the
//!   caller's own Vault mounts). Both read and write require a captured peer;
//!   administrator status never selects another owner's record. Mutating verbs
//!   must never be `ReadOnly`.
//! - **[`CapabilityClass::SessionHelper`]** — a named action performed by a
//!   specific, pinned per-user helper process that is *not* an admin:
//!   submitting an already-locally-generated event/receipt, or installing a
//!   policy epoch that was signature-verified earlier in the chain.  Strictly
//!   stronger than `ReadOnly` (an arbitrary session peer must not be able to
//!   call these — that would let any process forge receipts or push policy)
//!   and strictly weaker than `Privileged` (no admin/LocalSystem token is
//!   required, and this class must never be treated as implying admin
//!   rights).  This module only *classifies* a verb into this bucket; it is
//!   the service's responsibility — not this crate's — to additionally
//!   confirm the connected peer is (a) a process in the current interactive
//!   session and (b) an approved helper filename directly inside the
//!   administrator/SYSTEM-protected service installation directory, and to
//!   apply service-side rate limiting on top. Authenticode is deliberately
//!   not required, so unsigned and self-signed Free builds remain functional.
//!   Anything the service persists on behalf of a `SessionHelper` caller
//!   should carry a trust-origin marker so a forged-submission investigation
//!   is possible later.
//! - **[`CapabilityClass::InteractiveSession`]** — a user-initiated action
//!   whose work remains in that authenticated user's Windows logon session.
//!   The service may perform a fixed, machine-owned prerequisite, but it must
//!   never use the caller's path or credentials while privileged. This class
//!   is appropriate for creating a personal Vault: the service starts only its
//!   fixed driver, then the signed Pro engine creates the caller-selected file
//!   using the caller's own token.
//! - **[`CapabilityClass::Privileged`]** — mutations, dispatches, and anything
//!   unknown.  The service requires the peer SID to be in the admin or
//!   LocalSystem group before honouring these.  Fail-closed: an unrecognised
//!   verb is treated as `Privileged` so a future verb that forgets to
//!   register itself is never accidentally served as read-only *or* as a
//!   session helper.  Adding the `SessionHelper` variant does not weaken this
//!   guarantee: a verb is only ever `ReadOnly` or `SessionHelper` if it is
//!   named explicitly in one of [`classify_verb`]'s match arms — every other
//!   string, known or not, falls through to the wildcard arm and is
//!   `Privileged`.
//!
//! [`classify_verb`] is the **SSOT** for that split — both the service-side
//! gate and any UI-side pre-checks must call it rather than reimplementing the
//! list.

/// Named-pipe path for the UI ↔ system-service channel.
/// Distinct from any Pro sidecar pipe; the service listens on this name and
/// every UI client dials it.
pub const SVC_PIPE_NAME: &str = r"\\.\pipe\wincmd-svc";

/// Magic string in the `Hello` frame so either side detects a version mismatch
/// before attempting to parse feature-specific payloads.  Bumped on
/// incompatible wire-format changes only (not on every new `svc.*` verb).
pub const SVC_PROTOCOL_VERSION: &str = "wincmd-svc-v1";
pub const SVC_WINDOWS_SERVICE_NAME: &str = "WinCommanderSvc";

/// Privileged RPC for the small, typed machine-setting allow-list.  This is
/// deliberately not a generic "apply tweak" endpoint: callers cannot supply
/// registry paths, shell commands, firewall rules, ACLs, or arbitrary JSON.
pub const APPLY_MACHINE_SETTING_VERB: &str = "svc.apply.machine_setting";

/// Stores a verified, device-wide licence cache record. The service accepts
/// this from an active interactive session so a standard Windows user can
/// activate a legitimate key without receiving write access to ProgramData.
/// The service independently verifies the worker signature before it writes
/// the fixed cache path; this is not a general file-write capability.
pub const STORE_LICENSE_CACHE_VERB: &str = "svc.license.store_cache";
/// Confirms an exact current licence against service-protected signed history.
pub const VERIFY_LICENSE_CACHE_VERB: &str = "svc.license.verify_cache";
/// Renew only the service-owned hybrid licence; caller supplies no identity or keys.
pub const RENEW_HYBRID_LICENSE_VERB: &str = "svc.license.renew_hybrid";
/// Register the service-owned device identity for the current protected licence.
pub const ENROL_HYBRID_LICENSE_VERB: &str = "svc.license.enrol_hybrid";
/// Release only the service-owned hybrid licence; requires an elevated pinned peer.
pub const RELEASE_HYBRID_LICENSE_VERB: &str = "svc.license.release_hybrid";
/// Activate using a service-owned machine identity and protected retry intent.
pub const ACTIVATE_HYBRID_LICENSE_VERB: &str = "svc.license.activate_hybrid";

/// Exact verbs implemented by the current service dispatcher.
///
/// Existence is deliberately independent from [`classify_verb`]. The latter
/// answers how much authority a caller needs; it must never make an unknown
/// string executable merely because the caller is privileged.
pub fn is_known_verb(feature_id: &str) -> bool {
    matches!(
        feature_id,
        "svc.managed_deployment.bind"
            | "svc.managed_deployment.apply"
            | "svc.managed_deployment.status"
            | "svc.status"
            | "svc.get_settings"
            | "svc.ping"
            | "svc.bluetooth.policy.status"
            | "svc.bluetooth.policy.set_blocked"
            | "svc.health"
            | "svc.diagnostics.query"
            | "svc.personal_settings.read"
            | "svc.personal_settings.write"
            | APPLY_MACHINE_SETTING_VERB
            | STORE_LICENSE_CACHE_VERB
            | VERIFY_LICENSE_CACHE_VERB
            | RENEW_HYBRID_LICENSE_VERB
            | ENROL_HYBRID_LICENSE_VERB
            | RELEASE_HYBRID_LICENSE_VERB
            | ACTIVATE_HYBRID_LICENSE_VERB
            | "svc.clipboard.get_policy"
            | "svc.clipboard.report_event"
            | "svc.clipboard.set_enabled"
            | "svc.policy.install_epoch"
            | "svc.fleet.provision_trust"
            | "svc.fleet.begin_enrollment"
            | "svc.fleet.replace_trust"
            | "svc.fleet.bind_origins"
            | "svc.fleet.get_trust"
            | "svc.fleet.provision_hybrid_trust"
            | "svc.fleet.get_hybrid_trust"
            | "svc.fleet.read_hybrid_trust"
            | "svc.fleet.begin_hybrid_enrollment"
            | "svc.fleet.cancel_hybrid_enrollment"
            | "svc.fleet.operator_key.pin"
            | "svc.fleet.recovery.stage"
            | "svc.fleet.recovery.handoff"
            | "svc.fleet.recovery.finish"
            | "svc.fleet.recovery.resolve_unknown"
            | "svc.fleet.recovery.contact"
            | "svc.fleet.recovery.execute_grant"
            | "svc.fleet.recovery.execute_list"
            | "svc.fleet.recovery.execution_status"
            | "svc.fleet.recovery.stop_poll"
            | "svc.fleet.recovery.legacy_work_start"
            | "svc.fleet.recovery.legacy_work_complete"
            | "svc.fleet.recovery.upgrade_challenge"
            | "svc.fleet.recovery.upgrade_confirm"
            | "svc.fleet.recovery.stop_complete"
            | "svc.fleet.recovery.execute_start"
            | "svc.fleet.recovery.leave_request" | "svc.fleet.recovery.leave_status" | "svc.fleet.recovery.execute_result"
            | "svc.fleet.recovery.resume"
            // Hard-off: the handler returns `recovery_unavailable` while
            // `RECOVERY_READMISSION_READY` is false (pipe.rs, with a test).
            | "svc.fleet.recovery.readmission"
            | "svc.fleet.install_policy"
            | "svc.fleet.get_policy"
            | "svc.fleet.contact_observation"
            | "svc.shared_shortcuts.set_claim"
            | "svc.vault.get_policy"
            | "svc.vault.list_principals"
            | "svc.vault.apply_owner_fragment"
            | "svc.vault.get_status"
            | "svc.vault.apply_policy"
            | "svc.vault.forget_entry_policy_only"
            | "svc.vault.authorize_mount"
            | "svc.vault.mount"
            | "svc.vault.create_personal"
            | "svc.vault.change_password_personal"
            | "svc.vault.probe_password"
            | "svc.vault.rename"
            | "svc.vault.display_names"
            | "svc.vault.unmount"
            | "svc.vault.dismount_personal"
            | "svc.vault.enroll_personal_syncthing"
            | "svc.vault.manage_personal_syncthing"
            | "svc.vault.setup_cloud_backup"
            | "svc.vault.manage_cloud_backup"
            | "svc.vault.attest_cloud_backup"
            | "svc.vault.release_orphaned_drive_letters"
            | "svc.vault.list_authorized"
            | "svc.vault.drive_letters"
            | "svc.vault.capabilities"
            | "svc.search.fence_capabilities"
            | "svc.file_index.search"
            | "svc.vault.reconcile_access_groups"
            | "svc.vault.get_access_directory"
            | "svc.vault.save_access_directory"
            | "svc.vault.personal_status"
    )
}

/// A machine-owned Windows setting the service may change.
///
/// This enum is the allow-list. Adding a setting requires an explicit shared
/// contract change plus a service-side implementation and read-back.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MachineSettingId {
    RdpIncoming,
    RdpLock,
}

/// Fixed machine Bluetooth policy request; callers cannot select a policy path.
#[derive(Debug, Clone, Copy, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BluetoothSetBlockedRequest {
    pub blocked: bool,
}

/// Typed desired value for one [`MachineSettingId`].
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum MachineSettingValue {
    /// Enables/disables incoming RDP and sets its idle timeout in seconds.
    RdpIncoming {
        enabled: bool,
        idle_timeout_seconds: u32,
    },
    /// Adds/removes the service-owned inbound TCP/3389 block rule.
    RdpLock { locked: bool },
}

/// The only accepted payload for [`APPLY_MACHINE_SETTING_VERB`].
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ApplyMachineSettingRequest {
    pub setting: MachineSettingId,
    pub value: MachineSettingValue,
}

impl ApplyMachineSettingRequest {
    /// Reject a mismatched setting/value pair and values outside the bounded
    /// RDP policy range before any Windows command is attempted.
    pub fn validate(&self) -> Result<(), &'static str> {
        match (self.setting, &self.value) {
            (
                MachineSettingId::RdpIncoming,
                MachineSettingValue::RdpIncoming {
                    enabled: true,
                    idle_timeout_seconds,
                },
            ) if !(10..=86_400).contains(idle_timeout_seconds) => {
                Err("RDP incoming idle timeout must be between 10 and 86400 seconds")
            }
            (MachineSettingId::RdpIncoming, MachineSettingValue::RdpIncoming { .. })
            | (MachineSettingId::RdpLock, MachineSettingValue::RdpLock { .. }) => Ok(()),
            _ => Err("machine setting identifier and value kind do not match"),
        }
    }
}

/// Read-back result from Windows after a machine-setting request.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum MachineSettingObserved {
    RdpIncoming {
        enabled: bool,
        deny_connections: Option<bool>,
        idle_timeout_seconds: Option<u32>,
        max_idle_time_ms: Option<u32>,
        max_disconnection_time_ms: Option<u32>,
        max_connection_time_ms: Option<u32>,
        reset_broken: Option<bool>,
    },
    RdpLock {
        locked: bool,
    },
}

/// Capability class of a `svc.*` verb — drives the service-side peer gate.
///
/// The service enforces this at the pipe connection layer after establishing
/// the peer's identity (Windows SID via `GetNamedPipeClientProcessId` + token
/// query for `Privileged`; session membership + protected-path pinning for
/// `SessionHelper`).  The UI can call [`classify_verb`] before sending to
/// decide whether to show a UAC/admin prompt, but the service always
/// re-checks regardless.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum CapabilityClass {
    /// Read or write only the authenticated Windows SID's opaque preferences.
    /// The dispatcher must require a captured pipe peer, regardless of admin status.
    UserScoped,
    /// Mutations, dispatches, and any unrecognised verb.  Fail-closed: unknown
    /// verbs default here so they are never accidentally served read-only or
    /// as a session helper.  Requires the peer to be admin or LocalSystem.
    Privileged,
    /// A named, non-admin action performed by a specific pinned per-user
    /// helper process — e.g. submitting a locally-generated event/receipt, or
    /// installing a policy epoch that was already signature-verified
    /// upstream.
    ///
    /// Strictly stronger than [`CapabilityClass::ReadOnly`] (an arbitrary
    /// session peer must not be able to call these) and strictly weaker than
    /// [`CapabilityClass::Privileged`] (no admin/LocalSystem token is
    /// required — and this class must never be treated as implying admin
    /// rights).  This variant only records *which bucket a verb falls into*;
    /// confirming that the connected peer is actually (a) in the current
    /// interactive session and (b) the pinned helper binary, plus rate
    /// limiting submissions, is the service's job, not this module's — see
    /// the module-level docs for the full obligation list.
    SessionHelper,
    /// A user-initiated action that is safe for an authenticated active
    /// desktop session because all caller-controlled file work remains in
    /// that caller's token.  It is neither a general read-only exemption nor
    /// an administrator capability.
    InteractiveSession,
    /// Read-only queries (status, settings reads, ping, health).  No state is
    /// mutated and no privileged Windows API is invoked.
    ReadOnly,
}

impl CapabilityClass {
    /// Ordinal strength of this class, strictly increasing with the trust the
    /// service demands of the peer: `ReadOnly` (0) < `UserScoped` (1)
    /// < `InteractiveSession` (2) < `SessionHelper` (3) < `Privileged` (4).
    ///
    /// A pure ordering helper for the service side — e.g. to assert that a
    /// peer's confirmed identity class dominates a verb's required class
    /// (`peer_class.rank() >= classify_verb(verb).rank()`) without writing a
    /// fresh match arm per comparison.  It does not perform, and is not a
    /// substitute for, the peer-identity checks (session membership, binary
    /// pinning, SID/token checks) that remain the service's responsibility —
    /// this module only classifies verbs, it never authenticates peers.
    pub fn rank(self) -> u8 {
        match self {
            CapabilityClass::ReadOnly => 0,
            CapabilityClass::UserScoped => 1,
            CapabilityClass::InteractiveSession => 2,
            CapabilityClass::SessionHelper => 3,
            CapabilityClass::Privileged => 4,
        }
    }
}

/// Classify a `svc.*` feature_id into its [`CapabilityClass`].
///
/// The classification is **fail-closed**: any verb not in the explicit
/// `ReadOnly` / `SessionHelper` allow-lists is returned as
/// [`CapabilityClass::Privileged`].  This means a newly-added verb that
/// mutates state is safe by default even if the author forgets to add it
/// here — it will be gated until the service explicitly lists it as
/// read-only or session-helper.
///
/// # Examples
///
/// ```
/// use wincmd_shared::svc::{classify_verb, CapabilityClass};
/// assert_eq!(classify_verb("svc.ping"),         CapabilityClass::ReadOnly);
/// assert_eq!(classify_verb("svc.clipboard.report_event"), CapabilityClass::SessionHelper);
/// assert_eq!(classify_verb("svc.dispatch"),     CapabilityClass::Privileged);
/// assert_eq!(classify_verb("svc.unknown_verb"), CapabilityClass::Privileged);
/// ```
pub fn classify_verb(feature_id: &str) -> CapabilityClass {
    match feature_id {
        "svc.managed_deployment.bind" => CapabilityClass::Privileged,
        "svc.managed_deployment.apply" => CapabilityClass::SessionHelper,
        "svc.managed_deployment.status" => CapabilityClass::SessionHelper,
        "svc.personal_settings.read" | "svc.personal_settings.write" => CapabilityClass::UserScoped,
        // A valid key may be entered by a standard interactive Windows user.
        // The service verifies the signed worker envelope and writes only the
        // fixed machine licence cache, so this is deliberately not a broad
        // ProgramData-write or administrator capability.
        STORE_LICENSE_CACHE_VERB | VERIFY_LICENSE_CACHE_VERB => CapabilityClass::InteractiveSession,
        RENEW_HYBRID_LICENSE_VERB | ENROL_HYBRID_LICENSE_VERB | ACTIVATE_HYBRID_LICENSE_VERB => CapabilityClass::SessionHelper,
        RELEASE_HYBRID_LICENSE_VERB => CapabilityClass::Privileged,
        // ── Existing read-only verbs (unchanged) ──────────────────────────
        "svc.status" => CapabilityClass::ReadOnly,
        "svc.get_settings" => CapabilityClass::ReadOnly,
        "svc.ping" => CapabilityClass::ReadOnly,
        "svc.bluetooth.policy.status" => CapabilityClass::ReadOnly,
        "svc.bluetooth.policy.set_blocked" => CapabilityClass::Privileged,
        "svc.health" => CapabilityClass::ReadOnly,
        // The service pipe returns only a bounded, context-free diagnostic
        // projection. `commander-svc` still requires an authenticated pipe
        // peer before serving it.
        "svc.diagnostics.query" => CapabilityClass::ReadOnly,

        // ── Clipboard Guard (D-2 / plan §4.3) ─────────────────────────────
        // The resolved ruleset is already observable by triggering it, so
        // reading it back carries no additional privilege risk.
        "svc.clipboard.get_policy" => CapabilityClass::ReadOnly,
        // Submitted by the per-user clipboard helper, which is never admin.
        // Must not be ReadOnly (any process in the session could forge
        // receipts) and must not be Privileged (the helper can't satisfy
        // that). SessionHelper is the third stance D-2 introduces for
        // exactly this shape of caller.
        "svc.clipboard.report_event" => CapabilityClass::SessionHelper,
        // Toggling enforcement is an admin decision. Listed explicitly
        // (rather than left to the wildcard arm) so it reads alongside the
        // rest of the clipboard-guard verb table.
        "svc.clipboard.set_enabled" => CapabilityClass::Privileged,

        // ── Policy epoch install, svc-side (D-2 / plan §4.3, caller 3) ────
        // Pro/Free hands svc an already signature-verified epoch. Neither
        // Pro nor Free runs as admin/LocalSystem, so this hop hits the same
        // fail-closed wall as `report_event` above and gets the same
        // SessionHelper stance. svc must still independently re-verify the
        // signature and enforce the monotonic-version guard before swapping
        // the active ruleset — SessionHelper only says "a pinned, in-session
        // peer may call this verb", not "trust its payload".
        "svc.policy.install_epoch" => CapabilityClass::SessionHelper,
        "svc.fleet.begin_enrollment" | "svc.fleet.provision_trust" | "svc.fleet.replace_trust" | "svc.fleet.bind_origins" | "svc.fleet.get_trust" | "svc.fleet.provision_hybrid_trust" | "svc.fleet.get_hybrid_trust" | "svc.fleet.begin_hybrid_enrollment" | "svc.fleet.cancel_hybrid_enrollment" | "svc.fleet.operator_key.pin" | "svc.fleet.recovery.stage" | "svc.fleet.recovery.handoff" | "svc.fleet.recovery.finish" | "svc.fleet.recovery.resolve_unknown" | "svc.fleet.recovery.resume" | "svc.fleet.recovery.readmission" => CapabilityClass::Privileged,
        "svc.fleet.install_policy" | "svc.fleet.get_policy" | "svc.fleet.contact_observation" | "svc.fleet.read_hybrid_trust" | "svc.fleet.recovery.contact" | "svc.fleet.recovery.stop_poll" | "svc.fleet.recovery.stop_complete" | "svc.fleet.recovery.legacy_work_start" | "svc.fleet.recovery.legacy_work_complete" | "svc.fleet.recovery.upgrade_challenge" | "svc.fleet.recovery.upgrade_confirm" | "svc.fleet.recovery.execution_status" | "svc.fleet.recovery.execute_list" | "svc.fleet.recovery.execute_grant" | "svc.fleet.recovery.execute_start" | "svc.fleet.recovery.leave_request" | "svc.fleet.recovery.leave_status" | "svc.fleet.recovery.execute_result" => CapabilityClass::SessionHelper,
        "svc.shared_shortcuts.set_claim" => CapabilityClass::SessionHelper,

        // ── Ink Receipt (D-2 / plan §4.3, §5) ─────────────────────────────
        "svc.ink_receipt.get_policy" => CapabilityClass::ReadOnly,
        // Ticket reservation and receipt submission both originate from the
        // Ink Receipt bridge running as the interactive user, not an admin.
        "svc.ink_receipt.reserve_ticket" => CapabilityClass::SessionHelper,
        "svc.ink_receipt.report_receipt" => CapabilityClass::SessionHelper,
        "svc.ink_receipt.status" => CapabilityClass::ReadOnly,

        // Vault mount/unmount is user-initiated rather than administrator-
        // initiated.  It is safe here only because the service derives the
        // connected process token and re-checks policy membership itself; the
        // client cannot provide a path, SID, ACL, or presentation decision.
        // These mutate state, so they are UserScoped (same admission as
        // ReadOnly: any captured peer; the handler binds the work to its SID).
        "svc.vault.mount"
        | "svc.vault.unmount"
        | "svc.vault.dismount_personal"
        | "svc.vault.enroll_personal_syncthing"
        | "svc.vault.manage_personal_syncthing"
        | "svc.vault.release_orphaned_drive_letters" => CapabilityClass::UserScoped,

        "svc.vault.authorize_mount"
        | "svc.vault.list_authorized"
        | "svc.vault.drive_letters"
        // Policy reads remain caller-filtered so authorized users can mount.
        | "svc.vault.get_policy"
        | "svc.vault.get_status"
        // Per-user status read: the handler keys the registration lookup on
        // the authenticated pipe token's SID and accepts no SID selector.
        | "svc.vault.personal_status"
        // Returns only names the token's SID owns or may rename.
        | "svc.vault.display_names"
        | "svc.vault.capabilities"
        | "svc.search.fence_capabilities" => CapabilityClass::ReadOnly,

        // Returns file names from every indexed volume. `ReadOnly` would let
        // any process that can open the pipe (a service account, a remote
        // shell) read them, so the caller must be in the interactive session.
        // The handler still removes other users' profile folders for callers
        // who are not administrators.
        "svc.file_index.search" => CapabilityClass::InteractiveSession,

        // The principal directory contains local account/SID information.
        // It is therefore a local-administrator management read, rather
        // than an interactive-session request whose result may vary with a
        // transient WTS session-state lookup.
        "svc.vault.list_principals" | "svc.vault.apply_policy" | "svc.vault.apply_owner_fragment" => {
            CapabilityClass::Privileged
        }

        // Creation is safe for a normal signed-in user only because the
        // service prepares a fixed driver and the Pro engine performs all
        // caller-controlled file I/O in the authenticated caller's token.
        "svc.vault.create_personal"
        // Safe for a standard user: the header is rewritten under the caller's own token.
        | "svc.vault.change_password_personal"
        // Reads one header in the caller's own token, like the change.
        | "svc.vault.probe_password"
        // Renames the file in the caller's own token after its password opens it.
        | "svc.vault.rename"
        | "svc.vault.setup_cloud_backup"
        | "svc.vault.manage_cloud_backup"
        | "svc.vault.attest_cloud_backup" => CapabilityClass::InteractiveSession,

        // Creates/updates a Windows local group and sets its EXACT
        // membership from admin-supplied SIDs (the Access control UI's
        // group editor). Unlike the vault mount verbs above — which only
        // ever act on facts the service itself derives from the caller's
        // token — this mutates real Windows local-group state from
        // caller-supplied SIDs, so it stays on the same fail-closed
        // Privileged (SYSTEM/Admin only) footing as `svc.vault.apply_policy`
        // rather than being added to the ReadOnly list above. Listed
        // explicitly (the wildcard arm below would already classify it
        // Privileged) so it reads alongside the rest of the vault verb
        // table.
        "svc.vault.reconcile_access_groups"
        | "svc.vault.get_access_directory"
        | "svc.vault.save_access_directory"
        // This is an administrator recovery action. It removes only the
        // service-owned Vault policy record; it deliberately does not alter
        // any Windows ACL, group, container, or mount state.
        | "svc.vault.forget_entry_policy_only" => CapabilityClass::Privileged,

        // All other verbs — including mutations, dispatches, fleet toggles,
        // and any future verb not yet added above — are Privileged.
        _ => CapabilityClass::Privileged,
    }
}

/// Build the `Hello` the UI sends when dialling the service pipe.
/// Mirrors `crate::hello_from_free` but uses [`SVC_PROTOCOL_VERSION`].
pub fn hello_from_ui(session_token: impl Into<String>) -> crate::Hello {
    crate::Hello {
        protocol_version: SVC_PROTOCOL_VERSION.to_string(),
        session_token: session_token.into(),
        binary_hash: None,
        free_version: Some(env!("CARGO_PKG_VERSION").to_string()),
        pro_version: None,
        vault_runtime_version: Some(crate::vault_inventory::VAULT_RUNTIME_VERSION),
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn search_fence_capability_is_known_and_read_only() {
        assert!(super::is_known_verb("svc.search.fence_capabilities"));
        assert_eq!(super::classify_verb("svc.search.fence_capabilities"), super::CapabilityClass::ReadOnly);
    }
    use super::*;

    #[test]
    fn bluetooth_mutation_requires_privilege_and_a_typed_targetless_request() {
        assert!(!is_known_verb("svc.bluetooth.status"));
        assert!(!is_known_verb("svc.bluetooth.set_blocked"));
        assert!(is_known_verb("svc.bluetooth.policy.status"));
        assert!(is_known_verb("svc.bluetooth.policy.set_blocked"));
        assert_eq!(
            classify_verb("svc.bluetooth.policy.status"),
            CapabilityClass::ReadOnly
        );
        assert_eq!(
            classify_verb("svc.bluetooth.policy.set_blocked"),
            CapabilityClass::Privileged
        );
        assert!(serde_json::from_value::<BluetoothSetBlockedRequest>(
            serde_json::json!({"blocked":true,"path":"arbitrary"})
        )
        .is_err());
        assert!(serde_json::from_value::<BluetoothSetBlockedRequest>(
            serde_json::json!({"blocked":"false"})
        )
        .is_err());
    }

    // ── classify_verb: read-only verbs ───────────────────────────────────────

    #[test]
    fn read_only_verbs_are_classified_read_only() {
        for verb in &[
            "svc.status",
            "svc.get_settings",
            "svc.ping",
            "svc.health",
            "svc.diagnostics.query",
            "svc.vault.capabilities",
            "svc.vault.list_authorized",
            "svc.vault.drive_letters",
        ] {
            assert_eq!(
                classify_verb(verb),
                CapabilityClass::ReadOnly,
                "expected ReadOnly for {:?}",
                verb
            );
        }
    }

    #[test]
    fn personal_vault_creation_requires_an_interactive_session_not_admin() {
        assert_eq!(
            classify_verb("svc.vault.create_personal"),
            CapabilityClass::InteractiveSession
        );
    }

    #[test]
    fn personal_vault_password_change_requires_an_interactive_session_not_admin() {
        for verb in ["svc.vault.change_password_personal", "svc.vault.probe_password"] {
            assert!(is_known_verb(verb));
            assert_eq!(classify_verb(verb), CapabilityClass::InteractiveSession);
        }
    }

    #[test]
    fn vault_rename_requires_an_interactive_session_and_name_reads_stay_read_only() {
        assert!(is_known_verb("svc.vault.rename"));
        assert_eq!(classify_verb("svc.vault.rename"), CapabilityClass::InteractiveSession);
        assert!(is_known_verb("svc.vault.display_names"));
        assert_eq!(classify_verb("svc.vault.display_names"), CapabilityClass::ReadOnly);
    }

    #[test]
    fn cloud_backup_requires_authenticated_interactive_session() {
        for verb in ["svc.vault.setup_cloud_backup", "svc.vault.manage_cloud_backup", "svc.vault.attest_cloud_backup"] {
            assert!(is_known_verb(verb));
            assert_eq!(classify_verb(verb), CapabilityClass::InteractiveSession);
        }
    }

    #[test]
    fn signed_license_cache_store_requires_an_interactive_session_not_admin() {
        assert_eq!(
            classify_verb(STORE_LICENSE_CACHE_VERB),
            CapabilityClass::InteractiveSession
        );
        assert!(is_known_verb(STORE_LICENSE_CACHE_VERB));
        assert_eq!(
            classify_verb(VERIFY_LICENSE_CACHE_VERB),
            CapabilityClass::InteractiveSession
        );
        assert!(is_known_verb(VERIFY_LICENSE_CACHE_VERB));
        assert_eq!(
            classify_verb(RENEW_HYBRID_LICENSE_VERB),
            CapabilityClass::SessionHelper
        );
        assert!(is_known_verb(RENEW_HYBRID_LICENSE_VERB));
        assert_eq!(
            classify_verb(ENROL_HYBRID_LICENSE_VERB),
            CapabilityClass::SessionHelper
        );
        assert!(is_known_verb(ENROL_HYBRID_LICENSE_VERB));
        assert_eq!(classify_verb(RELEASE_HYBRID_LICENSE_VERB), CapabilityClass::Privileged);
        assert!(is_known_verb(RELEASE_HYBRID_LICENSE_VERB));
        assert_eq!(classify_verb(ACTIVATE_HYBRID_LICENSE_VERB), CapabilityClass::SessionHelper);
        assert!(is_known_verb(ACTIVATE_HYBRID_LICENSE_VERB));
    }

    #[test]
    fn vault_policy_reads_are_caller_bound_in_handlers_not_wts_state() {
        for verb in [
            "svc.vault.get_policy",
            "svc.vault.get_status",
        ] {
            assert_eq!(
                classify_verb(verb),
                CapabilityClass::ReadOnly,
                "expected caller-bound ReadOnly gate for {verb}",
            );
        }
    }

    #[test]
    fn vault_principal_directory_is_admin_only() {
        for verb in [
            "svc.vault.list_principals",
            "svc.vault.apply_policy",
            "svc.vault.apply_owner_fragment",
        ] {
            assert_eq!(
                classify_verb(verb),
                CapabilityClass::Privileged,
                "expected Privileged for {verb}",
            );
        }
    }

    // ── classify_verb: privileged verbs ─────────────────────────────────────

    #[test]
    fn privileged_verbs_are_classified_privileged() {
        for verb in &[
            "svc.patch_settings",
            "svc.dispatch",
            "svc.set_fleet_enabled",
            "svc.vault.reconcile_access_groups",
            "svc.vault.get_access_directory",
            "svc.vault.save_access_directory",
            APPLY_MACHINE_SETTING_VERB,
        ] {
            assert_eq!(
                classify_verb(verb),
                CapabilityClass::Privileged,
                "expected Privileged for {:?}",
                verb
            );
        }
    }

    // ── classify_verb: unknown verbs — fail-closed ───────────────────────────

    #[test]
    fn unknown_verbs_default_to_privileged_fail_closed() {
        for verb in &[
            "svc.nuke",
            "garbage",
            "",
            "svc.",
            "totally_unknown",
            // Near-misses of the SessionHelper verb names added below (D-2):
            // adding the SessionHelper variant must not make matching looser
            // — anything not spelled exactly right still falls through to
            // the wildcard arm and stays Privileged.
            "svc.clipboard.",
            "svc.clipboard.report_events",
            "svc.policy.install",
            "svc.policy.install_epoch.x",
        ] {
            assert_eq!(
                classify_verb(verb),
                CapabilityClass::Privileged,
                "expected Privileged (fail-closed) for {:?}",
                verb
            );
        }
    }

    #[test]
    fn dispatch_allowlist_is_separate_from_capability_classification() {
        for verb in [
            "svc.status",
            "svc.get_settings",
            "svc.ping",
            "svc.health",
            "svc.diagnostics.query",
            APPLY_MACHINE_SETTING_VERB,
            STORE_LICENSE_CACHE_VERB,
            VERIFY_LICENSE_CACHE_VERB,
            "svc.clipboard.get_policy",
            "svc.clipboard.report_event",
            "svc.clipboard.set_enabled",
            "svc.policy.install_epoch",
            "svc.vault.get_policy",
            "svc.vault.list_principals",
            "svc.vault.get_status",
            "svc.vault.apply_policy",
            "svc.vault.forget_entry_policy_only",
            "svc.vault.authorize_mount",
            "svc.vault.mount",
            "svc.vault.create_personal",
            "svc.vault.unmount",
            "svc.vault.dismount_personal",
            "svc.vault.enroll_personal_syncthing",
            "svc.vault.manage_personal_syncthing",
            "svc.vault.list_authorized",
            "svc.vault.drive_letters",
            "svc.vault.capabilities",
            "svc.vault.reconcile_access_groups",
            "svc.vault.get_access_directory",
            "svc.vault.save_access_directory",
        ] {
            assert!(
                is_known_verb(verb),
                "missing dispatch allowlist entry for {verb}"
            );
        }
        for verb in [
            "svc.totally_unknown_verb",
            "svc.dispatch",
            "svc.patch_settings",
            "svc.set_fleet_enabled",
            "svc.ink_receipt.get_policy",
        ] {
            assert!(
                !is_known_verb(verb),
                "unimplemented verb must fail closed: {verb}"
            );
        }
        assert_eq!(
            classify_verb("svc.totally_unknown_verb"),
            CapabilityClass::Privileged,
            "classification remains fail-closed even though existence is checked separately",
        );
    }

    #[test]
    fn machine_setting_contract_rejects_mismatched_or_unbounded_values() {
        assert!(ApplyMachineSettingRequest {
            setting: MachineSettingId::RdpIncoming,
            value: MachineSettingValue::RdpIncoming {
                enabled: true,
                idle_timeout_seconds: 900,
            },
        }
        .validate()
        .is_ok());
        assert!(ApplyMachineSettingRequest {
            setting: MachineSettingId::RdpIncoming,
            value: MachineSettingValue::RdpIncoming {
                enabled: true,
                idle_timeout_seconds: 9,
            },
        }
        .validate()
        .is_err());
        assert!(ApplyMachineSettingRequest {
            setting: MachineSettingId::RdpLock,
            value: MachineSettingValue::RdpIncoming {
                enabled: true,
                idle_timeout_seconds: 900,
            },
        }
        .validate()
        .is_err());
    }

    #[test]
    fn machine_setting_wire_rejects_raw_execution_fields() {
        let raw = serde_json::json!({
            "setting": "rdp_lock",
            "value": { "kind": "rdp_lock", "locked": true, "command": "netsh ..." },
            "registry_path": "HKLM\\Software"
        });
        assert!(serde_json::from_value::<ApplyMachineSettingRequest>(raw).is_err());
    }

    // ── classify_verb: Clipboard Guard verbs (D-2 / plan §4.3) ───────────────

    #[test]
    fn clipboard_guard_verbs_classify_per_table() {
        let cases = [
            ("svc.clipboard.get_policy", CapabilityClass::ReadOnly),
            ("svc.clipboard.report_event", CapabilityClass::SessionHelper),
            ("svc.clipboard.set_enabled", CapabilityClass::Privileged),
        ];
        for (verb, expected) in cases {
            assert_eq!(classify_verb(verb), expected, "verb {:?}", verb);
        }
    }

    // ── classify_verb: policy epoch install (D-2 / plan §4.3, caller 3) ─────

    #[test]
    fn policy_install_epoch_is_session_helper() {
        assert_eq!(
            classify_verb("svc.policy.install_epoch"),
            CapabilityClass::SessionHelper
        );
    }

    #[test]
    fn shared_shortcut_claim_is_a_known_session_helper_verb() {
        let verb = "svc.shared_shortcuts.set_claim";
        assert!(is_known_verb(verb));
        assert_eq!(classify_verb(verb), CapabilityClass::SessionHelper);
    }

    #[test]
    fn machine_fleet_trust_requires_admin_and_policy_requires_pinned_helper() {
        for verb in ["svc.fleet.begin_enrollment", "svc.fleet.provision_trust", "svc.fleet.replace_trust", "svc.fleet.bind_origins", "svc.fleet.get_trust", "svc.fleet.provision_hybrid_trust", "svc.fleet.get_hybrid_trust", "svc.fleet.begin_hybrid_enrollment", "svc.fleet.cancel_hybrid_enrollment"] {
            assert!(is_known_verb(verb));
            assert_eq!(classify_verb(verb), CapabilityClass::Privileged);
        }
        for verb in ["svc.fleet.install_policy", "svc.fleet.get_policy", "svc.fleet.contact_observation", "svc.fleet.read_hybrid_trust"] {
            assert!(is_known_verb(verb));
            assert_eq!(classify_verb(verb), CapabilityClass::SessionHelper);
        }
    }

    // ── classify_verb: Ink Receipt verbs (D-2 / plan §5) ─────────────────────

    #[test]
    fn ink_receipt_verbs_classify_per_table() {
        let cases = [
            ("svc.ink_receipt.get_policy", CapabilityClass::ReadOnly),
            (
                "svc.ink_receipt.reserve_ticket",
                CapabilityClass::SessionHelper,
            ),
            (
                "svc.ink_receipt.report_receipt",
                CapabilityClass::SessionHelper,
            ),
            ("svc.ink_receipt.status", CapabilityClass::ReadOnly),
        ];
        for (verb, expected) in cases {
            assert_eq!(classify_verb(verb), expected, "verb {:?}", verb);
        }
    }

    // ── CapabilityClass: SessionHelper is distinct from both other classes ──

    // ── CapabilityClass::rank: strictly increasing with required trust ─────

    #[test]
    fn rank_is_strictly_ordered_read_only_lt_session_helper_lt_privileged() {
        assert!(CapabilityClass::ReadOnly.rank() < CapabilityClass::InteractiveSession.rank());
        assert!(CapabilityClass::InteractiveSession.rank() < CapabilityClass::SessionHelper.rank());
        assert!(CapabilityClass::SessionHelper.rank() < CapabilityClass::Privileged.rank());
    }
    /// Every dispatched verb, scanned from `is_known_verb`'s own source so a new
    /// verb cannot be added without being placed in one of the lists below.
    fn all_known_verbs() -> Vec<&'static str> {
        let source = include_str!("svc.rs");
        let start = source.find("pub fn is_known_verb").expect("is_known_verb");
        let end = start + source[start..].find("\n}").expect("is_known_verb end");
        let mut verbs: Vec<&'static str> = source[start..end]
            .match_indices("\"svc.")
            .map(|(index, _)| {
                let rest = &source[start + index + 1..];
                &rest[..rest.find('"').unwrap()]
            })
            .collect();
        verbs.extend([
            APPLY_MACHINE_SETTING_VERB,
            STORE_LICENSE_CACHE_VERB,
            VERIFY_LICENSE_CACHE_VERB,
            RENEW_HYBRID_LICENSE_VERB,
            ENROL_HYBRID_LICENSE_VERB,
            RELEASE_HYBRID_LICENSE_VERB,
            ACTIVATE_HYBRID_LICENSE_VERB,
        ]);
        verbs
    }

    // Verbs whose handlers never change service, machine, or mount state.
    const NON_MUTATING: &[&str] = &[
        "svc.status", "svc.get_settings", "svc.ping", "svc.health",
        "svc.diagnostics.query", "svc.bluetooth.policy.status",
        "svc.managed_deployment.status", "svc.personal_settings.read",
        "svc.clipboard.get_policy", "svc.fleet.get_trust", "svc.fleet.get_hybrid_trust",
        "svc.fleet.read_hybrid_trust", "svc.fleet.get_policy",
        "svc.fleet.recovery.execution_status", "svc.fleet.recovery.execute_list",
        "svc.fleet.recovery.leave_status", "svc.vault.authorize_mount",
        "svc.vault.list_authorized", "svc.vault.drive_letters", "svc.vault.get_policy",
        "svc.vault.get_status", "svc.vault.personal_status", "svc.vault.display_names",
        "svc.vault.capabilities", "svc.vault.list_principals",
        "svc.vault.get_access_directory", "svc.search.fence_capabilities",
        "svc.file_index.search",
    ];

    // Verbs that change state (or may, depending on the handler's branch).
    const MUTATING: &[&str] = &[
        "svc.managed_deployment.bind", "svc.managed_deployment.apply",
        "svc.bluetooth.policy.set_blocked", "svc.personal_settings.write",
        APPLY_MACHINE_SETTING_VERB, STORE_LICENSE_CACHE_VERB, VERIFY_LICENSE_CACHE_VERB,
        RENEW_HYBRID_LICENSE_VERB, ENROL_HYBRID_LICENSE_VERB, RELEASE_HYBRID_LICENSE_VERB,
        ACTIVATE_HYBRID_LICENSE_VERB, "svc.clipboard.report_event", "svc.clipboard.set_enabled",
        "svc.policy.install_epoch", "svc.fleet.provision_trust", "svc.fleet.begin_enrollment",
        "svc.fleet.replace_trust", "svc.fleet.bind_origins", "svc.fleet.provision_hybrid_trust",
        "svc.fleet.begin_hybrid_enrollment", "svc.fleet.cancel_hybrid_enrollment",
        "svc.fleet.operator_key.pin", "svc.fleet.recovery.stage", "svc.fleet.recovery.handoff",
        "svc.fleet.recovery.finish", "svc.fleet.recovery.resolve_unknown",
        "svc.fleet.recovery.contact", "svc.fleet.recovery.execute_grant",
        "svc.fleet.recovery.stop_poll", "svc.fleet.recovery.legacy_work_start",
        "svc.fleet.recovery.legacy_work_complete", "svc.fleet.recovery.upgrade_challenge",
        "svc.fleet.recovery.upgrade_confirm", "svc.fleet.recovery.stop_complete",
        "svc.fleet.recovery.execute_start", "svc.fleet.recovery.leave_request",
        "svc.fleet.recovery.execute_result", "svc.fleet.recovery.resume",
        "svc.fleet.recovery.readmission", "svc.fleet.install_policy",
        "svc.fleet.contact_observation", "svc.shared_shortcuts.set_claim",
        "svc.vault.apply_owner_fragment", "svc.vault.apply_policy",
        "svc.vault.forget_entry_policy_only", "svc.vault.mount", "svc.vault.create_personal",
        "svc.vault.change_password_personal", "svc.vault.probe_password", "svc.vault.rename",
        "svc.vault.unmount", "svc.vault.dismount_personal",
        "svc.vault.enroll_personal_syncthing", "svc.vault.manage_personal_syncthing",
        "svc.vault.setup_cloud_backup", "svc.vault.manage_cloud_backup",
        "svc.vault.attest_cloud_backup", "svc.vault.release_orphaned_drive_letters",
        "svc.vault.reconcile_access_groups", "svc.vault.save_access_directory",
    ];

    #[test]
    fn every_verb_class_matches_whether_it_mutates() {
        let verbs = all_known_verbs();
        assert!(verbs.len() > 60, "verb scan found too few verbs");
        for verb in &verbs {
            assert!(is_known_verb(verb), "scan produced unknown verb {verb}");
            let reads = NON_MUTATING.contains(verb);
            let writes = MUTATING.contains(verb);
            assert!(reads != writes, "{verb} must be listed exactly once as mutating or not");
            if classify_verb(verb) == CapabilityClass::ReadOnly {
                assert!(reads, "{verb} is ReadOnly but mutates state");
            }
        }
        for verb in NON_MUTATING.iter().chain(MUTATING) {
            assert!(verbs.contains(verb), "{verb} is listed but not dispatched");
        }
    }

    #[test]
    fn mutating_vault_verbs_keep_read_only_admission_under_user_scope() {
        for verb in [
            "svc.vault.mount",
            "svc.vault.unmount",
            "svc.vault.dismount_personal",
            "svc.vault.enroll_personal_syncthing",
            "svc.vault.manage_personal_syncthing",
            "svc.vault.release_orphaned_drive_letters",
        ] {
            assert_eq!(classify_verb(verb), CapabilityClass::UserScoped, "{verb}");
        }
    }

    #[test]
    fn recovery_verbs_keep_distinct_administrator_and_helper_gates() {
        for verb in ["svc.fleet.operator_key.pin", "svc.fleet.recovery.stage", "svc.fleet.recovery.handoff", "svc.fleet.recovery.finish", "svc.fleet.recovery.resolve_unknown", "svc.fleet.recovery.resume"] {
            assert!(is_known_verb(verb));
            assert_eq!(classify_verb(verb), CapabilityClass::Privileged);
        }
        for verb in ["svc.fleet.recovery.contact", "svc.fleet.recovery.stop_poll", "svc.fleet.recovery.stop_complete", "svc.fleet.recovery.legacy_work_start", "svc.fleet.recovery.legacy_work_complete", "svc.fleet.recovery.upgrade_challenge", "svc.fleet.recovery.upgrade_confirm", "svc.fleet.recovery.execution_status", "svc.fleet.recovery.execute_list", "svc.fleet.recovery.execute_grant", "svc.fleet.recovery.execute_start", "svc.fleet.recovery.leave_request", "svc.fleet.recovery.leave_status", "svc.fleet.recovery.execute_result"] {
            assert!(is_known_verb(verb));
            assert_eq!(classify_verb(verb), CapabilityClass::SessionHelper);
        }
    }

}
